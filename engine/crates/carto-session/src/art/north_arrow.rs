//! Frame-linked north arrows on pages (#865): add a north arrow that points
//! to true or grid north of a map frame on its page, read it back with the
//! convergence it measures, and change it. Each edit is one undo step
//! through `AddArt` or `SetArt`; the CLI (`carto art add north-arrow`,
//! `carto art get`, `carto art set`), the FFI (`Engine.page_north_arrow_add`,
//! `_get`, `_set`) and the `page.north_arrow.*` rows call these.
//!
//! An arrow stores the frame it points for, its mode (true or grid; never
//! magnetic), its reference (the frame's centre or a geo-anchored point),
//! its style, size and label font; the convergence, the reference's place
//! and the angles it is drawn at are derived from the frame when it is
//! drawn or read (`carto_render::page::north_arrow`), never stored.
//!
//! The link is checked as a scale bar's is (`super::scale_bar`): the frame
//! must be a map frame on the arrow's page, or the value is refused at
//! `/frame` with `range`; removing a frame an arrow is linked to is
//! `remove_art_with`'s `linked` choice, shared with scale bars.

use carto_core::Appearance;
use carto_core::art::north_arrow::{
    DEFAULT_NORTH_ARROW_FONT, DEFAULT_NORTH_ARROW_FONT_SIZE_PT, DEFAULT_NORTH_ARROW_SIZE_PT,
};
use carto_core::art::{
    ArtField, ArtId, ArtKind, ArtNode, FontSpec, GeoPoint, IDENTITY, NorthArrowStyle, NorthMode,
    NorthReference, PageId, Paint, group,
};
use carto_core::color::PaintRef;
use carto_core::command::{AddArt, ArtPatch, FontPatch, SetArt};
use carto_core::geo::Crs;
use carto_render::page::north_arrow::{self as measure, NorthArrowLayout};
use serde::{Deserialize, Serialize};

use super::{ArtRecord, DEFAULT_TEXT_FILL, refused};
use crate::{Session, SessionError, ValidationProblem};

/// Where a new or changed north arrow takes north: `"frame_centre"` (the
/// linked frame's resolved centre), or `{"point": {"x", "y", "crs"?}}`, a
/// place in `crs` (`"EPSG:4326"`, …; the frame's CRS when absent), stored
/// in that CRS and reprojected to the frame's whenever it is read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum NorthReferenceSpec {
    FrameCentre,
    Point {
        x: f64,
        y: f64,
        #[serde(default)]
        crs: Option<String>,
    },
}

/// A new north arrow: the map frame it points for and where its box's
/// top-left corner goes on the page, and optionally its name, mode,
/// reference, style, size, label font, ink and position among the page's
/// items.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NorthArrowSpec {
    /// "North arrow <n>" when absent.
    #[serde(default)]
    pub name: Option<String>,
    /// The id of the map frame it points for, on the same page.
    pub frame: String,
    /// `[x, y]` of the top-left corner of the square the arrow turns in,
    /// from the trim box's top-left, y down, in points.
    pub at_pt: [f64; 2],
    /// `true` (when absent) or `grid`.
    #[serde(default)]
    pub mode: Option<NorthMode>,
    /// The frame's centre when absent.
    #[serde(default)]
    pub reference: Option<NorthReferenceSpec>,
    /// `arrow` (when absent) or `split`.
    #[serde(default)]
    pub style: Option<NorthArrowStyle>,
    /// The side of the square it turns in, in points; 15 mm when absent.
    #[serde(default)]
    pub size_pt: Option<f64>,
    /// The "N"'s font; Helvetica 10 pt when absent, at most half the size.
    #[serde(default)]
    pub font: Option<FontSpec>,
    /// The ink of the arrow and its "N"; black when absent.
    #[serde(default)]
    pub fill: Option<PaintRef>,
    /// Zero-based position among the page's items (bottom first); on top
    /// when absent.
    #[serde(default)]
    pub index: Option<usize>,
}

/// A change to a north arrow; absent fields are unchanged. Its position,
/// name and ink are `art.node.set`'s.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NorthArrowPatch {
    /// Another map frame on the arrow's page to point for.
    #[serde(default)]
    pub frame: Option<String>,
    #[serde(default)]
    pub mode: Option<NorthMode>,
    #[serde(default)]
    pub reference: Option<NorthReferenceSpec>,
    #[serde(default)]
    pub style: Option<NorthArrowStyle>,
    #[serde(default)]
    pub size_pt: Option<f64>,
    /// The fields given replace the label font's own.
    #[serde(default)]
    pub font: Option<FontPatch>,
}

/// A north arrow as `page.north_arrow.get` reports it: its record and what
/// it measures on its frame now. Without a measurement (its frame is gone,
/// or its reference has no place on the globe or is at a pole) the derived
/// fields are absent and `warning` says why.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct NorthArrowRecord {
    #[serde(flatten)]
    pub record: ArtRecord,
    /// The map frame it points for.
    pub frame_id: ArtId,
    /// `mode`, `crs` (the frame CRS), `reference_xy` (in it),
    /// `reference_lonlat`, `convergence_deg` (γ, positive when grid north is
    /// east of true north), `grid_north_deg`, `true_north_deg` and
    /// `drawn_deg`, degrees clockwise from page up.
    #[serde(flatten)]
    pub measured: Option<NorthArrowLayout>,
    /// Why there is no measurement; the arrow is not drawn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

fn problem(path: &str, code: &str, message: impl Into<String>) -> SessionError {
    SessionError::Validation(vec![ValidationProblem {
        path: path.into(),
        code: code.into(),
        message: message.into(),
    }])
}

impl Session {
    /// The stored reference `spec` gives for an arrow linked to `frame`:
    /// a point keeps the CRS it is given in (the frame's when absent),
    /// which must be one PROJ can use, refused at `/reference` otherwise.
    fn north_reference(
        &self,
        frame: ArtId,
        spec: NorthReferenceSpec,
    ) -> Result<NorthReference, SessionError> {
        let (x, y, crs) = match spec {
            NorthReferenceSpec::FrameCentre => return Ok(NorthReference::FrameCentre),
            NorthReferenceSpec::Point { x, y, crs } => (x, y, crs),
        };
        let crs = match crs {
            Some(given) => {
                let crs = Crs::parse_auth_string(&given);
                self.check_frame_crs(&crs).map_err(|e| match e {
                    SessionError::Validation(mut problems) => {
                        for p in &mut problems {
                            p.path = "/reference".into();
                        }
                        SessionError::Validation(problems)
                    }
                    other => other,
                })?;
                crs
            }
            None => match self.project.art(frame).map(|n| &n.kind) {
                Some(ArtKind::Frame { view, .. }) => {
                    view.crs.clone().unwrap_or_else(|| self.project.crs.clone())
                }
                _ => self.project.crs.clone(),
            },
        };
        Ok(NorthReference::Point(GeoPoint { crs, x, y }))
    }

    /// Put a north arrow on a page, linked to a map frame there, as one
    /// undo step, and return what it measures.
    pub fn add_north_arrow(
        &mut self,
        page_id: &str,
        spec: NorthArrowSpec,
    ) -> Result<NorthArrowRecord, SessionError> {
        let page = self.existing_page(page_id)?;
        let frame = self.linked_frame_on(page, &spec.frame, "/frame", "north arrow")?;
        let reference = match spec.reference {
            Some(r) => self.north_reference(frame, r)?,
            None => NorthReference::FrameCentre,
        };
        let name = match spec.name.as_deref().map(str::trim) {
            Some(name) => name.to_string(),
            None => {
                let arrows = self
                    .project
                    .pages
                    .iter()
                    .flat_map(|p| group::all_nodes(&p.items))
                    .filter(|n| matches!(n.kind, ArtKind::NorthArrow { .. }))
                    .count();
                format!("North arrow {}", arrows + 1)
            }
        };
        let mut node = ArtNode::new(
            name,
            ArtKind::NorthArrow {
                frame,
                mode: spec.mode.unwrap_or_default(),
                reference,
                style: spec.style.unwrap_or_default(),
                size_pt: spec.size_pt.unwrap_or(DEFAULT_NORTH_ARROW_SIZE_PT),
                font: spec.font.unwrap_or_else(|| {
                    FontSpec::new(DEFAULT_NORTH_ARROW_FONT, DEFAULT_NORTH_ARROW_FONT_SIZE_PT)
                }),
            },
        );
        let [x, y] = spec.at_pt;
        let mut transform = IDENTITY;
        (transform[4], transform[5]) = (x, y);
        node.transform = transform;
        node.appearance = Appearance::fill(
            self.resolve_paint(spec.fill.as_ref(), ArtField::Fill)?
                .unwrap_or_else(|| Paint::solid(DEFAULT_TEXT_FILL)),
        );
        node.validate().map_err(|e| refused("/north_arrow", e))?;
        let id = node.id;
        self.execute_art_command(Box::new(AddArt {
            page,
            node,
            index: spec.index,
        }))?;
        self.north_arrow_get(&id.to_string())
    }

    /// One north arrow with what it measures on its frame now. A node of
    /// another kind is refused at `/art_id`.
    pub fn north_arrow_get(&self, art_id: &str) -> Result<NorthArrowRecord, SessionError> {
        let record = self.art_get(art_id)?;
        let ArtKind::NorthArrow {
            frame: frame_id, ..
        } = record.node.kind
        else {
            return Err(problem(
                "/art_id",
                "type",
                format!(
                    "artwork “{}” is a {}, not a north arrow",
                    record.node.name,
                    record.node.kind.noun()
                ),
            ));
        };
        let items = self.page_items_of(record.node.id);
        let (measured, warning) = match measure::layout(&self.project, &record.node, items) {
            Some(Ok(laid)) => (Some(laid), None),
            Some(Err(e)) => (None, Some(e.0)),
            None => (None, None),
        };
        Ok(NorthArrowRecord {
            record,
            frame_id,
            measured,
            warning,
        })
    }

    /// Change a north arrow's frame, mode, reference, style, size or label
    /// font as one undo step ([`NorthArrowPatch`]); `false`, and no step,
    /// when nothing changes. Refused for a locked node, a node that is not
    /// a north arrow, and a frame that is not a map frame on its page, with
    /// nothing changed.
    pub fn set_north_arrow(
        &mut self,
        art_id: &str,
        patch: NorthArrowPatch,
    ) -> Result<bool, SessionError> {
        let record = self.north_arrow_get(art_id)?;
        let id = record.record.node.id;
        self.check_art_unlocked(id)?;
        let page: PageId = record.record.page_id;
        let linked_frame = patch
            .frame
            .as_deref()
            .map(|f| self.linked_frame_on(page, f, "/frame", "north arrow"))
            .transpose()?;
        // A point without a CRS is in the frame it will be linked to.
        let frame = linked_frame.unwrap_or(record.frame_id);
        let north_reference = patch
            .reference
            .map(|r| self.north_reference(frame, r))
            .transpose()?;
        let patch = ArtPatch {
            linked_frame,
            north_mode: patch.mode,
            north_reference,
            arrow_style: patch.style,
            arrow_size_pt: patch.size_pt,
            label_font: patch.font.filter(|f| !f.is_empty()),
            ..ArtPatch::default()
        };
        let node = &record.record.node;
        let next = patch
            .apply_to(node, &self.project.swatches)
            .map_err(|e| refused("", e))?;
        if next == *node {
            return Ok(false);
        }
        self.execute_art_command(Box::new(SetArt::new(id, patch)))?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests;
