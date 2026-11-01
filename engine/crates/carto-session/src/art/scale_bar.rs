//! Frame-linked scale bars on pages (#853): add a scale bar that measures
//! a map frame on its page, read it back with what it measures, and change
//! it. Each edit is one undo step through `AddArt` or `SetArt`; the CLI
//! (`carto art add scale-bar`, `carto art get`, `carto art set`), the FFI
//! (`Engine.page_scale_bar_add`, `_get`, `_set`) and the `page.scale_bar.*`
//! rows call these.
//!
//! A bar stores the frame it measures, its units, segments, length hint,
//! style and label format; its ground length, page length, labels and note
//! are derived from the frame when it is drawn or read
//! (`carto_render::page::scale_bar`), never stored, so changing the frame's
//! scale, centre, CRS or size changes the bar and nothing else does.
//!
//! The link is checked here, where the page is known: the frame must be a
//! map frame on the bar's page, or the value is refused at `/frame` with
//! `range`. Removing a frame that bars are still linked to, without them,
//! is refused with the problem code `linked` naming them and the two
//! choices ([`LinkedArt`]): remove them too, or retarget them to another
//! map frame on their page, either in the one "Remove artwork" step.

use std::collections::HashSet;

use carto_core::Appearance;
use carto_core::art::furniture::{
    DEFAULT_SCALE_BAR_FONT, DEFAULT_SCALE_BAR_FONT_SIZE_PT, DEFAULT_SCALE_BAR_LENGTH_PT,
    DEFAULT_SCALE_BAR_SEGMENTS,
};
use carto_core::art::{
    ArtField, ArtId, ArtKind, ArtNode, FontSpec, IDENTITY, PageId, Paint, ScaleBarStyle,
    ScaleLabelFormat, ScaleUnits, group,
};
use carto_core::color::PaintRef;
use carto_core::command::{AddArt, ArtPatch, FontPatch, RemoveArt, SetArt};
use carto_render::page::scale_bar::{self as measure, ScaleBarLayout};
use serde::{Deserialize, Serialize};

use super::{ArtRecord, DEFAULT_TEXT_FILL, parse_art_id, refused};
use crate::{Session, SessionError, ValidationProblem};

/// A new scale bar: the map frame it measures and where its top-left corner
/// goes on the page, and optionally its name, units, segments, length
/// hint, style, label font, note, ink and position among the page's items.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScaleBarSpec {
    /// "Scale bar <n>" when absent.
    #[serde(default)]
    pub name: Option<String>,
    /// The id of the map frame it measures, on the same page.
    pub frame: String,
    /// `[x, y]` of the bar's top-left corner (its labels' top) from the trim
    /// box's top-left, y down, in points.
    pub at_pt: [f64; 2],
    /// The longest the bar may be, in points; 50 mm when absent. The bar
    /// is the largest 1, 2 or 5 × 10ⁿ ground length that fits.
    #[serde(default)]
    pub length_hint_pt: Option<f64>,
    /// `metric` (m and km, when absent) or `imperial` (ft and mi).
    #[serde(default)]
    pub units: Option<ScaleUnits>,
    /// 1 to 10; 4 when absent.
    #[serde(default)]
    pub segments: Option<u8>,
    /// `alternating` (blocks, when absent) or `ticks`.
    #[serde(default)]
    pub style: Option<ScaleBarStyle>,
    /// The labels' font; Helvetica 8 pt when absent.
    #[serde(default)]
    pub font: Option<FontSpec>,
    /// Draw the note saying where the bar measures; `true` when absent.
    #[serde(default)]
    pub show_note: Option<bool>,
    /// The ink of the bar and its labels; black when absent.
    #[serde(default)]
    pub fill: Option<PaintRef>,
    /// Zero-based position among the page's items (bottom first); on top
    /// when absent.
    #[serde(default)]
    pub index: Option<usize>,
}

/// A change to a scale bar; absent fields are unchanged. Its position,
/// name and ink are `art.node.set`'s.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScaleBarPatch {
    /// Another map frame on the bar's page to measure.
    #[serde(default)]
    pub frame: Option<String>,
    #[serde(default)]
    pub units: Option<ScaleUnits>,
    #[serde(default)]
    pub segments: Option<u8>,
    #[serde(default)]
    pub length_hint_pt: Option<f64>,
    #[serde(default)]
    pub style: Option<ScaleBarStyle>,
    /// The fields given replace the label font's own.
    #[serde(default)]
    pub font: Option<FontPatch>,
    #[serde(default)]
    pub show_note: Option<bool>,
}

/// A scale bar as `page.scale_bar.get` reports it: its record and what it
/// measures, derived from its frame now. Without a measurement (its frame
/// is gone, or its centre has no place on the globe) the derived fields
/// are absent and `warning` says why.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct ScaleBarRecord {
    #[serde(flatten)]
    pub record: ArtRecord,
    /// The map frame it measures.
    pub frame_id: ArtId,
    /// `crs`, `center`, `method` (`geodesic` or `projected`),
    /// `ground_m_per_pt`, `scale_factor` (k, under `projected`),
    /// `scale_varies`, `ground_length_m`, `length_pt`, `unit`, `labels` and
    /// `note`.
    #[serde(flatten)]
    pub measured: Option<ScaleBarLayout>,
    /// Why there is no measurement; the bar is not drawn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

/// What a removal does with scale bars (#853) and north arrows (#865)
/// linked to a map frame it removes: `"remove"` removes them too;
/// `{"retarget": "<frame id>"}` links them to another map frame on their
/// page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LinkedArt {
    Remove,
    Retarget(String),
}

fn problem(path: &str, code: &str, message: impl Into<String>) -> SessionError {
    SessionError::Validation(vec![ValidationProblem {
        path: path.into(),
        code: code.into(),
        message: message.into(),
    }])
}

/// "scale bar “Scale” (id), …".
fn named(nodes: &[&ArtNode]) -> String {
    nodes
        .iter()
        .map(|n| format!("{} “{}” ({})", n.kind.noun(), n.name, n.id))
        .collect::<Vec<_>>()
        .join(", ")
}

impl Session {
    /// The map frame `id` names, when it is one on page `page`; otherwise a
    /// `range` refusal at `at` saying that a `noun` (the linked node's kind,
    /// a scale bar or a north arrow, #865) is linked to one.
    pub(crate) fn linked_frame_on(
        &self,
        page: PageId,
        id: &str,
        at: &str,
        noun: &str,
    ) -> Result<ArtId, SessionError> {
        let not_frame = |why: String| {
            problem(
                at,
                "range",
                format!("a {noun} is linked to a map frame on its page; {why}"),
            )
        };
        let frame = parse_art_id(id).map_err(|_| not_frame(format!("{id:?} is not an id")))?;
        // In a group or not (#855).
        match self.project.page(page).and_then(|p| p.art(frame)) {
            Some(n) if matches!(n.kind, ArtKind::Frame { .. }) => Ok(frame),
            Some(n) => Err(not_frame(format!(
                "“{}” ({frame}) is a {}",
                n.name,
                n.kind.noun()
            ))),
            None => Err(not_frame(format!("{frame} is not on its page"))),
        }
    }

    /// Refuse a scale bar or a north arrow (#865) `node` on page `page`
    /// whose frame is not a map frame there, at `/frame`; nothing for a kind
    /// without a link.
    pub(crate) fn check_scale_bar_link(
        &self,
        page: PageId,
        node: &ArtNode,
    ) -> Result<(), SessionError> {
        match node.kind.linked_frame() {
            Some(frame) => self
                .linked_frame_on(page, &frame.to_string(), "/frame", node.kind.noun())
                .map(|_| ()),
            None => Ok(()),
        }
    }

    /// Put a scale bar on a page, linked to a map frame there, as one undo
    /// step, and return what it measures.
    pub fn add_scale_bar(
        &mut self,
        page_id: &str,
        spec: ScaleBarSpec,
    ) -> Result<ScaleBarRecord, SessionError> {
        let page = self.existing_page(page_id)?;
        let frame = self.linked_frame_on(page, &spec.frame, "/frame", "scale bar")?;
        let name = match spec.name.as_deref().map(str::trim) {
            Some(name) => name.to_string(),
            None => {
                let bars = self
                    .project
                    .pages
                    .iter()
                    .flat_map(|p| group::all_nodes(&p.items))
                    .filter(|n| matches!(n.kind, ArtKind::ScaleBar { .. }))
                    .count();
                format!("Scale bar {}", bars + 1)
            }
        };
        let mut node = ArtNode::new(
            name,
            ArtKind::ScaleBar {
                frame,
                units: spec.units.unwrap_or_default(),
                segments: spec.segments.unwrap_or(DEFAULT_SCALE_BAR_SEGMENTS),
                length_hint_pt: spec.length_hint_pt.unwrap_or(DEFAULT_SCALE_BAR_LENGTH_PT),
                style: spec.style.unwrap_or_default(),
                label_format: ScaleLabelFormat {
                    font: spec.font.unwrap_or_else(|| {
                        FontSpec::new(DEFAULT_SCALE_BAR_FONT, DEFAULT_SCALE_BAR_FONT_SIZE_PT)
                    }),
                    show_note: spec.show_note.unwrap_or(true),
                },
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
        node.validate().map_err(|e| refused("/scale_bar", e))?;
        let id = node.id;
        self.execute_art_command(Box::new(AddArt {
            page,
            node,
            index: spec.index,
        }))?;
        self.scale_bar_get(&id.to_string())
    }

    /// One scale bar with what it measures on its frame now. A node of
    /// another kind is refused at `/art_id`.
    pub fn scale_bar_get(&self, art_id: &str) -> Result<ScaleBarRecord, SessionError> {
        let record = self.art_get(art_id)?;
        let (ArtKind::ScaleBar { .. }, Some(frame_id)) =
            (&record.node.kind, record.node.kind.linked_frame())
        else {
            return Err(problem(
                "/art_id",
                "type",
                format!(
                    "artwork “{}” is a {}, not a scale bar",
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
        Ok(ScaleBarRecord {
            record,
            frame_id,
            measured,
            warning,
        })
    }

    /// Change a scale bar's frame, units, segments, length hint, style,
    /// label font or note as one undo step ([`ScaleBarPatch`]); `false`,
    /// and no step, when nothing changes. Refused for a locked node, a node
    /// that is not a scale bar, and a frame that is not a map frame on its
    /// page, with nothing changed.
    pub fn set_scale_bar(
        &mut self,
        art_id: &str,
        patch: ScaleBarPatch,
    ) -> Result<bool, SessionError> {
        let record = self.scale_bar_get(art_id)?;
        let id = record.record.node.id;
        self.check_art_unlocked(id)?;
        let page = record.record.page_id;
        let linked_frame = patch
            .frame
            .as_deref()
            .map(|f| self.linked_frame_on(page, f, "/frame", "scale bar"))
            .transpose()?;
        let patch = ArtPatch {
            linked_frame,
            units: patch.units,
            segments: patch.segments,
            length_hint_pt: patch.length_hint_pt,
            bar_style: patch.style,
            label_font: patch.font.filter(|f| !f.is_empty()),
            show_note: patch.show_note,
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

    /// [`remove_art`](Self::remove_art) that says what happens to scale
    /// bars (#853) and north arrows (#865) linked to a map frame it removes.
    /// Without `linked`, a frame with a linked node that is not removed with
    /// it is refused with the problem code `linked` at `/art_ids`, naming
    /// them and the choices; [`LinkedArt::Remove`] removes them too and
    /// [`LinkedArt::Retarget`] links them to another map frame on their
    /// page (refused at `/linked/retarget` otherwise), in the same one
    /// "Remove artwork" step. `linked` is not used when nothing is linked.
    pub fn remove_art_with(
        &mut self,
        art_ids: &[&str],
        linked: Option<LinkedArt>,
    ) -> Result<usize, SessionError> {
        let mut ids = Vec::with_capacity(art_ids.len());
        for art_id in art_ids {
            let id = self.existing_art(art_id)?;
            self.check_art_unlocked(id)?;
            // A group goes with what is in it, a locked node included (#855).
            if let Some(node) = self.project.art(id).and_then(group::find_locked) {
                return Err(SessionError::Locked(format!(
                    "artwork “{}” is locked",
                    node.name
                )));
            }
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        if ids.is_empty() {
            return Ok(0);
        }
        // Everything that goes, groups' contents included, and the bars
        // that would be left without their frame.
        let mut removed = HashSet::new();
        for id in &ids {
            if let Some(node) = self.project.art(*id) {
                group::walk(node, &mut |n| {
                    removed.insert(n.id);
                });
            }
        }
        let orphans: Vec<&ArtNode> = self
            .project
            .pages
            .iter()
            .flat_map(|p| group::all_nodes(&p.items))
            .filter(|n| !removed.contains(&n.id))
            .filter(|n| n.kind.linked_frame().is_some_and(|f| removed.contains(&f)))
            .collect();
        let mut retargets = Vec::new();
        if !orphans.is_empty() {
            let Some(linked) = &linked else {
                let frames: Vec<&ArtNode> = orphans
                    .iter()
                    .filter_map(|o| o.kind.linked_frame())
                    .fold(Vec::new(), |mut seen, f| {
                        if !seen.contains(&f) {
                            seen.push(f);
                        }
                        seen
                    })
                    .into_iter()
                    .filter_map(|f| self.project.art(f))
                    .collect();
                return Err(problem(
                    "/art_ids",
                    "linked",
                    format!(
                        "{} has linked artwork that would be left without its frame: {}. \
                         Remove it too (linked: \"remove\") or link it to another map frame \
                         on its page (linked: {{\"retarget\": \"<frame id>\"}})",
                        named(&frames),
                        named(&orphans)
                    ),
                ));
            };
            for o in &orphans {
                self.check_art_unlocked(o.id)?;
                if let LinkedArt::Retarget(target) = linked {
                    let (page, _) = self.project.locate_art(o.id).expect("listed above");
                    let frame =
                        self.linked_frame_on(page, target, "/linked/retarget", o.kind.noun())?;
                    if removed.contains(&frame) {
                        return Err(problem(
                            "/linked/retarget",
                            "range",
                            format!("map frame {frame} is removed too; retarget to another"),
                        ));
                    }
                    retargets.push((o.id, frame));
                }
            }
            if *linked == LinkedArt::Remove {
                ids.extend(orphans.iter().map(|o| o.id));
            }
        }
        // A node inside a group that is removed too goes with it.
        let project = &self.project;
        let ids: Vec<ArtId> = ids
            .iter()
            .copied()
            .filter(|id| {
                project
                    .art_location(*id)
                    .is_none_or(|at| !at.parents.iter().any(|p| ids.contains(p)))
            })
            .collect();
        // A clip child goes with its group, or after a release (#879).
        for id in &ids {
            self.check_not_clipping(*id, "/art_ids")?;
        }
        self.history
            .transaction(&mut self.project, "Remove artwork", |h, p| {
                for (bar, frame) in &retargets {
                    let patch = ArtPatch {
                        linked_frame: Some(*frame),
                        ..ArtPatch::default()
                    };
                    h.execute(p, Box::new(SetArt::new(*bar, patch)))?;
                }
                for id in &ids {
                    h.execute(p, Box::new(RemoveArt::new(*id)))?;
                }
                Ok::<_, SessionError>(())
            })?;
        Ok(ids.len())
    }
}

#[cfg(test)]
mod tests;
