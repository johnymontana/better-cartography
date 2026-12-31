//! Map frames on pages (#844): add a frame that shows the project's layers
//! at its own centre and scale, read it back with the map extent it shows,
//! and change its view. Each edit is one undo step through `AddArt` or
//! `SetArt`; the CLI (`carto art add frame`, `carto art get`), the FFI
//! (`Engine.art_add_frame`, `Engine.art_frame_get`, `Engine.art_frame_set`)
//! and the `art.frame.*` rows call these.
//!
//! A frame's map is in the frame CRS: its own `view.crs` (#850), or the
//! project CRS when it has none. Its scale policy is a fixed scale or an
//! extent fitted to the box (#850, `carto_core::art::frame::resolve`), and
//! it is placed by ADR 0015's frame view equation. A frame never writes the
//! project's map view, and after it is added never reads it: two frames on
//! a page and the map window are independent. A frame turns (#895) by its
//! view's rotation, which turns the map inside the box (kept as given, used
//! modulo 360), or by a rigid transform that turns the box on the page
//! (`art.node.set`, `art.transform`); its record reports the rotation as
//! given and the extent of the turned box.
//!
//! A new frame without a box or a view (#847) takes defaults, once, at
//! creation: the page's margin box, and the project's map view's centre at
//! the smallest round scale (1, 2, 2.5 or 5 × 10ⁿ) at which the whole view
//! extent fits that box. This is the one read of `project.view` by a frame,
//! a deviation from #844's "never reads": the view is read, never written,
//! and the frame keeps its own centre and scale from then on.
//!
//! A new frame CRS is checked as [`Session::set_crs`] checks the project's
//! (GDAL, then DuckDB's `ST_Transform`), and refused at `/crs` with nothing
//! changed. Changing it without a new centre or fit extent keeps the same
//! place in view: the session reprojects the stored centre, or the fit
//! extent (as the bounding box of its densified ring), and puts the results
//! in the one `SetArt` step, so the command stays pure and its undo exact.

use carto_core::art::{
    ArtError, ArtField, ArtKind, ArtNode, FrameScale, FrameView, IDENTITY, Stroke,
    frame as core_frame,
};
use carto_core::color::PaintRef;
use carto_core::command::{AddArt, ArtPatch, DEFAULT_STROKE_WIDTH_PT, SetArt};
use carto_core::{Appearance, Crs};
use carto_data::{DataError, Database};
use serde::{Deserialize, Deserializer, Serialize};

use super::{ArtRecord, invalid, refused};
use crate::{Session, SessionError, ValidationProblem};

/// Segments per side of a fit extent's ring when it is reprojected.
const RING_SEGMENTS: usize = 16;

/// `Some(None)` for an explicit JSON `null`, `None` for an absent field.
fn double_option<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}

/// A new map frame: where its top-left corner goes on the page, its size,
/// the map point at its centre and its scale, each with a default (#847,
/// see the module documentation), and optionally its name, rotation
/// (#895), clip, fill, stroke (its neatline) and position among the page's
/// items.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FrameSpec {
    /// "Map <n>" when absent.
    #[serde(default)]
    pub name: Option<String>,
    /// `[x, y]` of the top-left corner from the trim box's top-left, y
    /// down, in points; the margin box's top-left when absent.
    #[serde(default)]
    pub at_pt: Option<[f64; 2]>,
    /// `[w, h]` of the frame's box, in points; the margin box's size when
    /// absent.
    #[serde(default)]
    pub size_pt: Option<[f64; 2]>,
    /// `[x, y]` in the project CRS of the map point at the box's centre;
    /// the map view's centre when absent.
    #[serde(default)]
    pub center: Option<[f64; 2]>,
    /// The N of 1 : N, nominal (in CRS units, ADR 0015); when absent, the
    /// smallest round scale at which the map view's extent fits the box.
    #[serde(default)]
    pub scale_denominator: Option<f64>,
    /// Degrees clockwise the map turns in the box (#895), kept as given
    /// and used modulo 360; 0 when absent.
    #[serde(default)]
    pub rotation_deg: Option<f64>,
    /// Clip the map to the box; `true` when absent.
    #[serde(default)]
    pub clip: Option<bool>,
    /// Drawn under the map; none when absent.
    #[serde(default)]
    pub fill: Option<PaintRef>,
    /// The neatline, drawn over the map and not clipped; none when absent.
    #[serde(default)]
    pub stroke: Option<PaintRef>,
    /// The neatline's width; 1 pt when a stroke colour is given without it.
    #[serde(default)]
    pub stroke_width_pt: Option<f64>,
    /// Zero-based position among the page's items (bottom first); on top
    /// when absent.
    #[serde(default)]
    pub index: Option<usize>,
}

/// A change to a frame's view; absent fields are unchanged. Its size,
/// position, fill and neatline are `art.node.set`'s.
///
/// `fit_extent` makes the frame fit that extent (#850) and is not given
/// with `center` or `scale_denominator`; a `scale_denominator` makes it a
/// fixed scale again, at the fit's centre unless `center` says, and
/// `"fit_extent": null` does too at the stored scale. A new `crs` without a
/// new `center` or `fit_extent` keeps the same place in view (see the
/// module documentation); `"crs": null` goes back to the project CRS.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FramePatch {
    /// `[x, y]` in the frame CRS (after this patch's `crs`).
    #[serde(default)]
    pub center: Option<[f64; 2]>,
    #[serde(default)]
    pub scale_denominator: Option<f64>,
    /// Degrees clockwise the map turns in the box (#895), kept as given
    /// and used modulo 360.
    #[serde(default)]
    pub rotation_deg: Option<f64>,
    #[serde(default)]
    pub clip: Option<bool>,
    /// The frame's own CRS (`EPSG:3035`, a PROJ string or WKT), or `null`
    /// for the project CRS (#850).
    #[serde(
        default,
        deserialize_with = "double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub crs: Option<Option<String>>,
    /// `[min_x, min_y, max_x, max_y]` in the frame CRS to fit in the box,
    /// or `null` for a fixed scale again (#850).
    #[serde(
        default,
        deserialize_with = "double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub fit_extent: Option<Option<[f64; 4]>>,
}

/// How a frame's scale is set (#850): `fixed` (its `scale_denominator`)
/// or `fit_extent` (the scale that fits its extent in the box).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FrameScalePolicy {
    Fixed,
    FitExtent,
}

/// A map frame as `art.frame.get` reports it: its record (with the page
/// bounds) and what its map shows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FrameRecord {
    #[serde(flatten)]
    pub record: ArtRecord,
    /// The CRS the map is drawn in: the frame's own (#850), or the
    /// project's when it has none.
    pub crs: String,
    /// `[min_x, min_y, max_x, max_y]` in `crs` of the map the box shows:
    /// the bounding box of the box's corners when its view is turned (#895).
    pub extent: [f64; 4],
    /// CRS units one point of the box spans (ADR 0015's `m`).
    pub units_per_point: f64,
    /// The frame's scale policy (#850).
    pub scale_policy: FrameScalePolicy,
    /// `[x, y]` in `crs` at the box's centre, as resolved: the view's own
    /// under a fixed scale, the fit extent's centre under a fit (#850).
    pub center: [f64; 2],
    /// The N of 1 : N the box shows, as resolved (#850).
    pub scale_denominator: f64,
    /// The extent the frame fits, under `fit_extent` (#850).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fit_extent: Option<[f64; 4]>,
    /// Degrees clockwise the map turns in the box (#895), as stored (390
    /// stays 390; it draws as 30).
    #[serde(default)]
    pub rotation_deg: f64,
}

/// The smallest "round" scale denominator, 1, 2, 2.5 or 5 × 10ⁿ, that is
/// at least `s`, within [`core_frame::MIN_FRAME_SCALE`] to
/// [`core_frame::MAX_FRAME_SCALE`].
fn round_scale_up(s: f64) -> f64 {
    let (min, max) = (core_frame::MIN_FRAME_SCALE, core_frame::MAX_FRAME_SCALE);
    if !s.is_finite() || s >= max {
        return max;
    }
    if s <= min {
        return min;
    }
    let mut decade = 10f64.powi(s.log10().floor() as i32);
    loop {
        for step in [1.0, 2.0, 2.5, 5.0] {
            let candidate = step * decade;
            // A hair of tolerance so an exact round scale stays itself.
            if candidate >= s * (1.0 - 1e-12) {
                return candidate.min(max);
            }
        }
        decade *= 10.0;
    }
}

/// The scale at which a `w` × `h` point box shows all of `extent` (`[width,
/// height]` in CRS units), rounded up by [`round_scale_up`]; a geographic
/// CRS counts `degrees_per_unit` as ADR 0015's frame view equation does.
fn fitting_scale(extent: [f64; 2], w: f64, h: f64, degrees_per_unit: Option<f64>) -> f64 {
    // units_per_point is linear in the scale: the units per point at 1:1.
    let per_unit_scale = core_frame::units_per_point(1.0, degrees_per_unit);
    let needed = (extent[0] / w).max(extent[1] / h) / per_unit_scale;
    round_scale_up(needed)
}

fn problem(path: &str, code: &str, message: impl Into<String>) -> SessionError {
    SessionError::Validation(vec![ValidationProblem {
        path: path.into(),
        code: code.into(),
        message: message.into(),
    }])
}

/// The frame CRS of `view` in a project drawn in `project_crs`.
fn frame_crs<'a>(view: &'a FrameView, project_crs: &'a Crs) -> &'a Crs {
    view.crs.as_ref().unwrap_or(project_crs)
}

/// `[min_x, min_y, max_x, max_y]` of the ring of `extent`, densified to
/// [`RING_SEGMENTS`] a side, mapped from `from` to `to`; `None` when a
/// point does not map.
pub(crate) fn reproject_extent(extent: [f64; 4], from: &str, to: &str) -> Option<[f64; 4]> {
    let [x0, y0, x1, y1] = extent;
    let n = RING_SEGMENTS as f64;
    let mut ring = Vec::with_capacity(4 * RING_SEGMENTS);
    for i in 0..RING_SEGMENTS {
        let t = i as f64 / n;
        let (x, y) = (x0 + (x1 - x0) * t, y0 + (y1 - y0) * t);
        ring.extend([[x, y0], [x1, y], [x1 - (x - x0), y1], [x0, y1 - (y - y0)]]);
    }
    let mapped = carto_data::transform_points(&ring, from, to);
    let mut b = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    for p in mapped {
        let [x, y] = p?;
        b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
    }
    Some(b)
}

impl Session {
    /// Put a map frame on a page as one undo step and return its record.
    /// The project's map view is untouched.
    pub fn add_frame(&mut self, page_id: &str, spec: FrameSpec) -> Result<ArtRecord, SessionError> {
        let command = self.prepare_add_frame(page_id, spec)?;
        let id = command.node.id;
        self.execute_art_command(Box::new(command))?;
        self.art_record(id)
    }

    /// [`add_frame`](Self::add_frame)'s checks and command.
    fn prepare_add_frame(&self, page_id: &str, spec: FrameSpec) -> Result<AddArt, SessionError> {
        let page = self.existing_page(page_id)?;
        // The margin box; page validation keeps it non-empty, and the trim
        // box stands in should that ever not hold.
        let (margin_at, margin_size) = {
            let p = self
                .project
                .page(page)
                .ok_or_else(|| SessionError::PageNotFound(page_id.to_string()))?;
            let [top, right, bottom, left] = p.margins_pt;
            let [pw, ph] = p.size_pt;
            let (w, h) = (pw - left - right, ph - top - bottom);
            if w > 0.0 && h > 0.0 {
                ([left, top], [w, h])
            } else {
                ([0.0, 0.0], [pw, ph])
            }
        };
        let at_pt = spec.at_pt.unwrap_or(margin_at);
        let size_pt = spec.size_pt.unwrap_or(margin_size);
        // Read once, at creation (#847); the frame keeps its own view after.
        let view = self.project.view.extent;
        let center = spec.center.unwrap_or_else(|| view.center());
        let scale_denominator = match spec.scale_denominator {
            Some(s) => s,
            None => {
                let crs = self.project.crs.to_auth_string();
                let degrees = carto_data::geographic_degrees_per_unit(&crs);
                let [w, h] = size_pt;
                fitting_scale([view.width(), view.height()], w, h, degrees)
            }
        };
        let name = match spec.name.as_deref().map(str::trim) {
            Some(name) => name.to_string(),
            None => {
                let frames = self
                    .project
                    .pages
                    .iter()
                    .flat_map(|p| carto_core::art::group::all_nodes(&p.items))
                    .filter(|n| matches!(n.kind, ArtKind::Frame { .. }))
                    .count();
                format!("Map {}", frames + 1)
            }
        };
        if spec.stroke.is_none() && spec.stroke_width_pt.is_some() {
            return Err(invalid(
                "/stroke_width_pt",
                "a stroke width needs a stroke colour",
            ));
        }
        let [w, h] = size_pt;
        let mut node = ArtNode::new(
            name,
            ArtKind::Frame {
                w,
                h,
                view: FrameView {
                    rotation_deg: spec.rotation_deg.unwrap_or(0.0),
                    ..FrameView::fixed(center, scale_denominator)
                },
                clip: spec.clip.unwrap_or(true),
            },
        );
        let [x, y] = at_pt;
        let mut transform = IDENTITY;
        (transform[4], transform[5]) = (x, y);
        node.transform = transform;
        node.appearance = Appearance::none()
            .with_fill(self.resolve_paint(spec.fill.as_ref(), ArtField::Fill)?)
            .with_stroke(
                self.resolve_paint(spec.stroke.as_ref(), ArtField::Stroke)?
                    .map(|paint| {
                        Stroke::new(
                            paint,
                            spec.stroke_width_pt.unwrap_or(DEFAULT_STROKE_WIDTH_PT),
                        )
                    }),
            );
        node.validate().map_err(|e| refused("/frame", e))?;
        Ok(AddArt {
            page,
            node,
            index: spec.index,
        })
    }

    /// One map frame with the extent of the map it shows, in its frame
    /// CRS, and its resolved centre and scale. A node of another kind is
    /// refused at `/art_id`.
    pub fn frame_get(&self, art_id: &str) -> Result<FrameRecord, SessionError> {
        let record = self.art_get(art_id)?;
        let ArtKind::Frame { w, h, view, .. } = &record.node.kind else {
            return Err(problem(
                "/art_id",
                "type",
                format!(
                    "artwork “{}” is a {}, not a map frame",
                    record.node.name,
                    record.node.kind.noun()
                ),
            ));
        };
        let crs = frame_crs(view, &self.project.crs).to_auth_string();
        let degrees = carto_data::geographic_degrees_per_unit(&crs);
        let (center, scale_denominator) = core_frame::resolve(view, *w, *h, degrees);
        let scale_policy = match view.scale_policy() {
            FrameScale::Fixed(_) => FrameScalePolicy::Fixed,
            FrameScale::FitExtent(_) => FrameScalePolicy::FitExtent,
        };
        Ok(FrameRecord {
            extent: core_frame::extent(view, *w, *h, degrees),
            units_per_point: core_frame::resolved_units_per_point(view, *w, *h, degrees),
            scale_policy,
            center,
            scale_denominator,
            fit_extent: view.fit_extent,
            rotation_deg: view.rotation_deg,
            crs,
            record,
        })
    }

    /// Refuse a frame CRS GDAL cannot read or DuckDB's `ST_Transform`
    /// cannot project into, at `/crs`, as [`set_crs`](Self::set_crs)
    /// checks the project's (in a scratch database when none is open).
    pub(crate) fn check_frame_crs(&self, crs: &Crs) -> Result<(), SessionError> {
        let target = crs.to_auth_string();
        let checked = carto_data::validate_crs(&target).and_then(|()| match &self.db {
            Some(db) => db.check_crs(&target),
            None => Database::open_in_memory()?.check_crs(&target),
        });
        match checked {
            Ok(()) => Ok(()),
            Err(e @ DataError::InvalidCrs { .. }) => Err(invalid("/crs", e.to_string())),
            Err(e) => Err(e.into()),
        }
    }

    /// Change a frame's centre, scale, scale policy, CRS, rotation (#895)
    /// or clip as one undo step ([`FramePatch`]); `false`, and
    /// no step, when nothing changes. Refused for a locked node and for a
    /// node that is not a frame; a refused value (an unknown CRS, one the
    /// view cannot be reprojected into, a degenerate or non-finite extent,
    /// a fit that resolves outside 1:1 to 1:1e10) changes nothing.
    pub fn set_frame(&mut self, art_id: &str, patch: FramePatch) -> Result<bool, SessionError> {
        let record = self.frame_get(art_id)?;
        let id = record.record.node.id;
        self.check_art_unlocked(id)?;
        let node = &record.record.node;
        let ArtKind::Frame { view, .. } = &node.kind else {
            unreachable!("frame_get returned a frame");
        };
        let crs = match &patch.crs {
            None => None,
            Some(None) => Some(None),
            Some(Some(definition)) => {
                let crs = Crs::parse_auth_string(definition);
                self.check_frame_crs(&crs)?;
                Some(Some(crs))
            }
        };
        let mut patch = ArtPatch {
            center: patch.center,
            scale_denominator: patch.scale_denominator,
            rotation_deg: patch.rotation_deg,
            clip: patch.clip,
            crs,
            fit_extent: patch.fit_extent,
            ..ArtPatch::default()
        };
        let reprojected = self.keep_place_across_crs(view, &mut patch)?;
        // A view reprojected out of range is the CRS's refusal: the caller
        // gave neither the centre nor the extent.
        let refuse = |e: ArtError| match e.field {
            ArtField::Center | ArtField::FitExtent if reprojected => invalid(
                "/crs",
                format!(
                    "the frame's view, reprojected into the new CRS, {}",
                    e.message
                ),
            ),
            _ => refused("", e),
        };
        let next = patch
            .apply_to(node, &self.project.swatches)
            .map_err(refuse)?;
        if next == *node {
            return Ok(false);
        }
        self.check_frame_scale(&next).map_err(refuse)?;
        self.execute_art_command(Box::new(SetArt::new(id, patch)))?;
        Ok(true)
    }

    /// Refuse a fitted frame whose fit resolves, in its box and frame CRS,
    /// outside 1:1 to 1:1e10 ([`core_frame::validate_resolved`]), at its
    /// `fit_extent`: what a set, a resize or a CRS change could do to a
    /// valid fit. Nothing for another kind or a fixed scale.
    pub(crate) fn check_frame_scale(&self, node: &ArtNode) -> Result<(), ArtError> {
        let ArtKind::Frame { w, h, view, .. } = &node.kind else {
            return Ok(());
        };
        let crs = frame_crs(view, &self.project.crs).to_auth_string();
        let degrees = carto_data::geographic_degrees_per_unit(&crs);
        core_frame::validate_resolved(view, *w, *h, degrees)
    }

    /// When `patch` changes the frame CRS of `view` without a new centre or
    /// fit extent, put the stored ones, reprojected into the new CRS, in
    /// it: the fit extent while the frame keeps fitting, otherwise the
    /// centre (the fit's centre when the patch ends the fit). `true` when
    /// it did. A point that does not map is a `range` refusal at `/crs`.
    fn keep_place_across_crs(
        &self,
        view: &FrameView,
        patch: &mut ArtPatch,
    ) -> Result<bool, SessionError> {
        let Some(new) = &patch.crs else {
            return Ok(false);
        };
        let from = frame_crs(view, &self.project.crs).to_auth_string();
        let to = new.as_ref().unwrap_or(&self.project.crs).to_auth_string();
        if from == to || patch.center.is_some() || matches!(patch.fit_extent, Some(Some(_))) {
            return Ok(false);
        }
        let unmapped = || {
            invalid(
                "/crs",
                format!(
                    "the frame's view in {from} has no place in {to}; give a centre or a fit \
                     extent in {to} with the CRS"
                ),
            )
        };
        let ends_fit = patch.scale_denominator.is_some() || patch.fit_extent == Some(None);
        match view.fit_extent {
            Some(fit) if !ends_fit => {
                let mapped = reproject_extent(fit, &from, &to).ok_or_else(unmapped)?;
                patch.fit_extent = Some(Some(mapped));
            }
            fit => {
                let centre = match fit {
                    Some([x0, y0, x1, y1]) => [(x0 + x1) / 2.0, (y0 + y1) / 2.0],
                    None => view.center,
                };
                let mapped = carto_data::transform_points(&[centre], &from, &to)[0];
                patch.center = Some(mapped.ok_or_else(unmapped)?);
            }
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PageSize, PageSpec};
    use carto_core::Color;
    use carto_core::art::PT_PER_MM;
    use carto_core::command::ChangeFacet;

    /// ADR 0015's worked-example frame: 101.6 × 76.2 mm at (20 mm, 20 mm),
    /// centred on 11° E 47° N in EPSG:32632.
    pub(crate) fn adr_frame(scale: f64) -> FrameSpec {
        FrameSpec {
            name: None,
            at_pt: Some([20.0 * PT_PER_MM, 20.0 * PT_PER_MM]),
            size_pt: Some([288.0, 216.0]),
            center: Some([652_049.037, 5_207_105.327]),
            scale_denominator: Some(scale),
            rotation_deg: None,
            clip: None,
            fill: None,
            stroke: Some(Color::BLACK.into()),
            stroke_width_pt: Some(0.5),
            index: None,
        }
    }

    fn session() -> (Session, String) {
        let mut s = Session::new("Frames");
        s.set_crs("EPSG:32632").unwrap();
        let page = s
            .add_page(PageSpec {
                name: None,
                size_pt: PageSize::A4.size_pt(false),
                margins_pt: None,
                bleed_pt: None,
                index: None,
            })
            .unwrap()
            .id
            .to_string();
        s.take_change_events();
        (s, page)
    }

    fn content(s: &Session) -> serde_json::Value {
        crate::revision::content_json(&s.project_json().unwrap())
    }

    fn refusal(result: Result<impl std::fmt::Debug, SessionError>) -> ValidationProblem {
        match result {
            Err(SessionError::Validation(problems)) => problems[0].clone(),
            other => panic!("{other:?}"),
        }
    }

    /// ADR0015-E2: the frame's record carries its view, the extent it shows
    /// in the project CRS and m; adding it is one undo step that leaves the
    /// project's map view alone.
    #[test]
    fn adr0015_e2_a_frame_is_added_with_its_view_and_extent() {
        let (mut s, page) = session();
        let view = s.view_extent();
        let before = content(&s);
        let record = s.add_frame(&page, adr_frame(25_000.0)).unwrap();
        assert_eq!(s.undo_label(), Some("Add map frame “Map 1”"));
        let events = s.take_change_events();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].document, [ChangeFacet::Page]);
        assert_eq!(s.view_extent(), view, "the map view is not the frame's");
        let ArtKind::Frame {
            w,
            h,
            view: v,
            clip,
        } = &record.node.kind
        else {
            panic!("{:?}", record.node.kind)
        };
        assert_eq!((*w, *h, *clip, v.rotation_deg), (288.0, 216.0, true, 0.0));
        let e = 20.0 * PT_PER_MM;
        assert_eq!(record.bounds_pt, [e, e, e + 288.0, e + 216.0]);
        let id = record.node.id.to_string();
        let got = s.frame_get(&id).unwrap();
        assert_eq!(got.record, record);
        assert_eq!(got.crs, "EPSG:32632");
        assert!((got.units_per_point - 8.819_444).abs() < 1e-6);
        // E10's top-left corner is the extent's, to the 0.001 the ADR's
        // table rounds the centre to.
        assert!(
            (got.extent[0] - 650_779.036_943).abs() < 1e-3,
            "{:?}",
            got.extent
        );
        assert!(
            (got.extent[3] - 5_208_057.827_141).abs() < 1e-3,
            "{:?}",
            got.extent
        );
        assert_eq!(s.art_list(None).unwrap(), std::slice::from_ref(&record));
        let json = serde_json::to_value(&got).unwrap();
        assert_eq!(json["node"]["kind"]["type"], "frame");
        assert_eq!(json["node"]["kind"]["view"]["scale_denominator"], 25_000.0);
        assert!(json["extent"].is_array() && json["page_id"].is_string());
        s.undo().unwrap();
        assert_eq!(content(&s), before);
    }

    /// Two frames at 1:25 000 and 1:250 000 are independent: editing one
    /// leaves the other and the map view as they were, and undo restores
    /// the edited one exactly.
    #[test]
    fn two_frames_are_independent_and_each_edit_is_one_undo_step() {
        let (mut s, page) = session();
        let view = s.view_extent();
        let near = s.add_frame(&page, adr_frame(25_000.0)).unwrap();
        let mut far_spec = adr_frame(250_000.0);
        far_spec.at_pt = Some([20.0 * PT_PER_MM, 120.0 * PT_PER_MM]);
        let far = s.add_frame(&page, far_spec).unwrap();
        assert_eq!(far.node.name, "Map 2");
        let (near_id, far_id) = (near.node.id.to_string(), far.node.id.to_string());
        let before = content(&s);
        let patch = FramePatch {
            center: Some([652_000.0, 5_207_000.0]),
            scale_denominator: Some(10_000.0),
            clip: Some(false),
            rotation_deg: Some(0.0),
            ..FramePatch::default()
        };
        assert!(s.set_frame(&near_id, patch.clone()).unwrap());
        assert_eq!(s.undo_label(), Some("Edit “Map 1”"));
        assert!(!s.set_frame(&near_id, patch).unwrap(), "unchanged");
        assert_eq!(s.art_get(&far_id).unwrap(), far, "the other frame");
        assert_eq!(s.view_extent(), view);
        let ArtKind::Frame { view: v, clip, .. } = s.art_get(&near_id).unwrap().node.kind else {
            panic!()
        };
        assert_eq!((v.scale_denominator, clip), (10_000.0, false));
        s.undo().unwrap();
        assert_eq!(content(&s), before);
        // A frame's size goes through art.node.set's ArtPatch.
        assert!(
            s.set_art(
                &far_id,
                ArtPatch {
                    size_pt: Some([200.0, 100.0]),
                    ..ArtPatch::default()
                }
            )
            .unwrap()
        );
        assert_eq!(s.art_get(&near_id).unwrap(), near);
    }

    /// #895: a frame turns by its view (set or added, kept as given, one
    /// undo step that restores 0 exactly, and kept through save and
    /// reopen) or by a rigid transform of its box; its record reports the
    /// rotation and the turned box's extent. A scaled box, a non-finite
    /// angle and other out-of-range values are `range` at their field and
    /// change nothing; a rectangle is not a frame.
    #[test]
    fn a_frame_turns_by_its_view_or_its_box_and_undo_and_reopen_keep_it() {
        let (mut s, page) = session();
        let frame = s.add_frame(&page, adr_frame(25_000.0)).unwrap();
        let id = frame.node.id.to_string();
        let flat = s.frame_get(&id).unwrap();
        assert_eq!(flat.rotation_deg, 0.0);
        let before = content(&s);
        let turned = FramePatch {
            rotation_deg: Some(390.0),
            ..FramePatch::default()
        };
        assert!(s.set_frame(&id, turned.clone()).unwrap());
        assert_eq!(s.undo_label(), Some("Edit “Map 1”"));
        let got = s.frame_get(&id).unwrap();
        assert_eq!(got.rotation_deg, 390.0, "kept as given");
        assert_eq!(
            (got.center, got.scale_denominator),
            (flat.center, flat.scale_denominator)
        );
        // The extent bounds the box turned 30°: wider and taller than the
        // unturned one, about the same centre.
        let side = |e: [f64; 4]| [e[2] - e[0], e[3] - e[1]];
        let m = got.units_per_point;
        let (c, sn) = (30f64.to_radians().cos(), 30f64.to_radians().sin());
        let [ew, eh] = side(got.extent);
        assert!((ew / m - (288.0 * c + 216.0 * sn)).abs() < 1e-6, "{ew}");
        assert!((eh / m - (288.0 * sn + 216.0 * c)).abs() < 1e-6, "{eh}");
        assert!(!s.set_frame(&id, turned).unwrap(), "unchanged");
        s.undo().unwrap();
        assert_eq!(content(&s), before, "undo restores 0 exactly");
        assert_eq!(s.frame_get(&id).unwrap(), flat);
        s.redo().unwrap();
        // Save and reopen keep 390 as given.
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("turned.bcarto");
        s.save_package(&package).unwrap();
        let reopened = Session::open_package(&package).unwrap();
        assert_eq!(reopened.frame_get(&id).unwrap().rotation_deg, 390.0);

        // The box turned on the page by a rigid transform.
        let (c, sn) = (30f64.to_radians().cos(), 30f64.to_radians().sin());
        assert!(
            s.set_art(
                &id,
                ArtPatch {
                    transform: Some([c, sn, -sn, c, 50.0, 50.0]),
                    ..ArtPatch::default()
                },
            )
            .unwrap()
        );
        // A frame added turned.
        let added = s
            .add_frame(
                &page,
                FrameSpec {
                    rotation_deg: Some(30.0),
                    ..adr_frame(25_000.0)
                },
            )
            .unwrap();
        let ArtKind::Frame { view, .. } = &added.node.kind else {
            panic!()
        };
        assert_eq!(view.rotation_deg, 30.0);

        let before = content(&s);
        let revision = s.revision();
        let p = refusal(s.set_art(
            &id,
            ArtPatch {
                transform: Some([2.0 * c, 2.0 * sn, -2.0 * sn, 2.0 * c, 50.0, 50.0]),
                ..ArtPatch::default()
            },
        ));
        assert_eq!((p.path.as_str(), p.code.as_str()), ("/transform", "range"));
        let p = refusal(s.set_frame(
            &id,
            FramePatch {
                rotation_deg: Some(f64::INFINITY),
                ..FramePatch::default()
            },
        ));
        assert_eq!(
            (p.path.as_str(), p.code.as_str()),
            ("/rotation_deg", "range")
        );
        for (spec, path) in [
            (
                FrameSpec {
                    scale_denominator: Some(0.0),
                    ..adr_frame(1.0)
                },
                "/scale_denominator",
            ),
            (
                FrameSpec {
                    size_pt: Some([0.0, 10.0]),
                    ..adr_frame(1e4)
                },
                "/size_pt",
            ),
            (
                FrameSpec {
                    center: Some([f64::NAN, 0.0]),
                    ..adr_frame(1e4)
                },
                "/center",
            ),
            (
                FrameSpec {
                    at_pt: Some([1e9, 0.0]),
                    ..adr_frame(1e4)
                },
                "/at_pt",
            ),
            (
                FrameSpec {
                    stroke: None,
                    ..adr_frame(1e4)
                },
                "/stroke_width_pt",
            ),
        ] {
            let p = refusal(s.add_frame(&page, spec));
            assert_eq!(
                (p.path.as_str(), p.code.as_str()),
                (path, "range"),
                "{}",
                p.message
            );
        }
        let p = refusal(s.set_frame(
            &id,
            FramePatch {
                scale_denominator: Some(-1.0),
                ..FramePatch::default()
            },
        ));
        assert_eq!(
            (p.path.as_str(), p.code.as_str()),
            ("/scale_denominator", "range")
        );
        assert_eq!(content(&s), before, "nothing changed");
        assert_eq!(s.revision(), revision);
        let rect = s
            .add_rect(
                &page,
                crate::RectSpec {
                    name: None,
                    at_pt: [0.0, 0.0],
                    size_pt: [10.0, 10.0],
                    corner_pt: None,
                    fill: None,
                    stroke: None,
                    stroke_width_pt: None,
                    index: None,
                },
            )
            .unwrap()
            .node
            .id
            .to_string();
        let p = refusal(s.frame_get(&rect));
        assert_eq!((p.path.as_str(), p.code.as_str()), ("/art_id", "type"));
        let p = refusal(s.set_frame(&rect, FramePatch::default()));
        assert_eq!(p.code, "type");
        // A locked frame takes no view edit.
        s.set_art_locked(&id, true).unwrap();
        assert!(matches!(
            s.set_frame(
                &id,
                FramePatch {
                    clip: Some(false),
                    ..FramePatch::default()
                }
            ),
            Err(SessionError::Locked(_))
        ));
    }

    /// The Natural Earth countries in EPSG:3857 with two frames over the
    /// Alps on an A4 page, or `None` (the test passes) when the fixture or
    /// DuckDB's spatial extension is absent.
    fn natural_earth_session(test: &str) -> Option<(Session, String)> {
        let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../testdata/natural-earth/ne_110m_admin_0_countries.geojson");
        if !file.exists() || carto_data::Database::open_in_memory().is_err() {
            eprintln!("skipped {test}: run `make fixtures`");
            return None;
        }
        let mut s = Session::new("Frames");
        s.set_crs("EPSG:3857").unwrap();
        s.import_vector(&file, Some("countries")).unwrap();
        let page = s
            .add_page(PageSpec {
                name: None,
                size_pt: PageSize::A4.size_pt(false),
                margins_pt: None,
                bleed_pt: None,
                index: None,
            })
            .unwrap()
            .id
            .to_string();
        for (at_mm, scale) in [([20.0, 20.0], 10_000_000.0), ([20.0, 120.0], 40_000_000.0)] {
            let spec = FrameSpec {
                at_pt: Some(at_mm.map(|v| v * PT_PER_MM)),
                center: Some([1_224_514.399, 5_942_074.072]),
                fill: Some(Color::WHITE.into()),
                ..adr_frame(scale)
            };
            s.add_frame(&page, spec).unwrap();
        }
        Some((s, page))
    }

    fn png(dpi: f64) -> crate::PageExportOptions {
        crate::PageExportOptions {
            dpi,
            ..crate::PageExportOptions::default()
        }
    }

    /// #844's acceptance on the session, on the Natural Earth fixture: the
    /// page's display list is the same at 150 and 300 dpi (labels and
    /// strokes in points), its frames' maps are drawn, and an export leaves
    /// `project.view` and `view.extent.get` byte-identical; the Layout
    /// canvas draws the frames' maps as the export does.
    #[test]
    fn frames_export_the_same_list_at_any_dpi_and_never_move_the_map_view() {
        let test = "frames_export_the_same_list_at_any_dpi_and_never_move_the_map_view";
        let Some((mut s, page)) = natural_earth_session(test) else {
            return;
        };
        let view_json = |s: &Session| -> String {
            let project: serde_json::Value =
                serde_json::from_str(&s.project_json().unwrap()).unwrap();
            project["view"].to_string()
        };
        let extent_get = |s: &mut Session| -> String {
            let outcome = s.invoke(crate::InvokeRequest::new(
                "view.extent.get",
                serde_json::json!({}),
            ));
            match outcome {
                crate::Outcome::Success { result, .. } => result.to_string(),
                other => panic!("{}", other.to_json()),
            }
        };
        let (view, extent) = (view_json(&s), extent_get(&mut s));
        let at150 = s.prepare_page_export(&page, &png(150.0)).unwrap();
        let at300 = s.prepare_page_export(&page, &png(300.0)).unwrap();
        assert_eq!(at150.display_list(), at300.display_list());
        assert_eq!(at150.pixel_size(), Some((1240, 1754)));
        assert_eq!(at300.pixel_size(), Some((2480, 3508)));
        let dl = at150.display_list();
        assert!(dl.warnings.is_empty(), "{:?}", dl.warnings);
        for item in &dl.root.items {
            let carto_core::display_list::Item::Group(frame) = item else {
                panic!("{item:?}")
            };
            let carto_core::display_list::Item::Group(map) = &frame.items[1] else {
                panic!("{:?}", frame.items)
            };
            assert!(!map.items.is_empty(), "the countries are drawn");
        }
        // The Layout canvas (#843) compiles the page with the export's
        // scene options, so it draws the frames' maps too: more paths than
        // the two frames' fills and neatlines.
        let scene = s.page_scene(&page).unwrap();
        assert_eq!(scene.item_count, 2);
        assert!(scene.path_count > 4, "{scene:?}");
        let dir = tempfile::tempdir().unwrap();
        for dpi in [150.0, 300.0] {
            let out = dir.path().join(format!("p{dpi}.png"));
            s.export_page(
                &page,
                &out,
                &png(dpi),
                crate::JobRequest::default(),
                &mut |_| true,
            )
            .unwrap();
            assert!(out.exists());
        }
        assert_eq!(view_json(&s), view, "project.view");
        assert_eq!(extent_get(&mut s), extent, "view.extent.get");
    }

    /// A frame in a project without layers exports its box alone and with
    /// no warning; in a project whose layers have no database open it
    /// warns, and the page's warnings become the session's render warnings
    /// (`carto_render::page::frame` covers the frame's items without data).
    #[test]
    fn a_frame_without_layers_exports_its_box_and_records_the_warnings() {
        let (mut s, page) = session();
        s.add_frame(&page, adr_frame(25_000.0)).unwrap();
        let job = s.prepare_page_export(&page, &png(150.0)).unwrap();
        assert!(job.display_list().warnings.is_empty());
        let carto_core::display_list::Item::Group(frame) = &job.display_list().root.items[0] else {
            panic!()
        };
        assert_eq!(frame.items.len(), 1, "the neatline; no fill was given");
        assert!(s.last_render_warnings().is_empty());
        // A layer, but no database: the frame draws its box and warns.
        s.project.layers.push(carto_core::Layer::vector(
            "Countries",
            carto_core::VectorSource::Table {
                table: "countries".into(),
                geometry_column: "geom".into(),
                crs: carto_core::Crs::parse_auth_string("EPSG:4326"),
                derived: None,
            },
            carto_core::VectorStyle::default_polygon(),
        ));
        let job = s.prepare_page_export(&page, &png(150.0)).unwrap();
        let warnings = &job.display_list().warnings;
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("no map data open"), "{warnings:?}");
        assert_eq!(&s.last_render_warnings(), warnings);
        // A clean export clears them again.
        s.project.layers.clear();
        s.prepare_page_export(&page, &png(150.0)).unwrap();
        assert!(s.last_render_warnings().is_empty());
    }

    fn frame_view(s: &Session, id: &str) -> (f64, f64, FrameView) {
        match s.art_get(id).unwrap().node.kind {
            ArtKind::Frame { w, h, view, .. } => (w, h, view),
            other => panic!("{other:?}"),
        }
    }

    /// #850: a frame CRS and a fit extent are one undo step each; undo
    /// restores the previous policy exactly; the record reports the policy,
    /// the resolved centre and scale and the frame CRS; a scale goes back
    /// to Fixed at the fit's centre.
    #[test]
    fn a_frame_takes_its_own_crs_and_a_fit_and_undo_restores_the_policy() {
        let (mut s, page) = session();
        let id = s
            .add_frame(&page, adr_frame(25_000.0))
            .unwrap()
            .node
            .id
            .to_string();
        let fixed = content(&s);
        let fit = [646_000.0, 5_204_000.0, 658_000.0, 5_210_000.0];
        let changed = s
            .set_frame(
                &id,
                FramePatch {
                    fit_extent: Some(Some(fit)),
                    ..FramePatch::default()
                },
            )
            .unwrap();
        assert!(changed);
        assert_eq!(s.undo_label(), Some("Edit “Map 1”"));
        let got = s.frame_get(&id).unwrap();
        assert_eq!(got.scale_policy, FrameScalePolicy::FitExtent);
        assert_eq!(got.fit_extent, Some(fit));
        assert_eq!(got.center, [652_000.0, 5_207_000.0]);
        // 12 km in 288 pt and 6 km in 216 pt: x is the tighter axis.
        let m = 12_000.0 / 288.0;
        assert!((got.units_per_point - m).abs() < 1e-9);
        assert!((got.scale_denominator - m * 72.0 / 0.0254).abs() < 1e-6);
        assert_eq!(got.extent[0], fit[0]);
        assert!(
            got.extent[1] < fit[1] && got.extent[3] > fit[3],
            "widened in y"
        );
        let fitted = content(&s);
        // A CRS of its own, the fit reprojected into it as a ring's bounds.
        assert!(
            s.set_frame(
                &id,
                FramePatch {
                    crs: Some(Some("EPSG:3035".into())),
                    ..FramePatch::default()
                },
            )
            .unwrap()
        );
        let got = s.frame_get(&id).unwrap();
        assert_eq!(got.crs, "EPSG:3035");
        let mapped = got.fit_extent.unwrap();
        let ll =
            |p: [f64; 2]| carto_data::transform_points(&[p], "EPSG:32632", "EPSG:3035")[0].unwrap();
        for corner in [[fit[0], fit[1]], [fit[2], fit[3]]] {
            let [x, y] = ll(corner);
            assert!(
                x >= mapped[0] - 1e-6 && x <= mapped[2] + 1e-6,
                "{x} in {mapped:?}"
            );
            assert!(y >= mapped[1] - 1e-6 && y <= mapped[3] + 1e-6, "{y}");
        }
        assert_eq!(s.crs(), "EPSG:32632", "the project CRS is unchanged");
        // Back to a fixed scale, at the fit's centre.
        assert!(
            s.set_frame(
                &id,
                FramePatch {
                    scale_denominator: Some(50_000.0),
                    ..FramePatch::default()
                },
            )
            .unwrap()
        );
        let got = s.frame_get(&id).unwrap();
        assert_eq!(got.scale_policy, FrameScalePolicy::Fixed);
        assert_eq!(got.scale_denominator, 50_000.0);
        assert_eq!(
            got.center,
            [(mapped[0] + mapped[2]) / 2.0, (mapped[1] + mapped[3]) / 2.0]
        );
        // Undo walks back through each policy exactly.
        s.undo().unwrap();
        assert_eq!(
            s.frame_get(&id).unwrap().scale_policy,
            FrameScalePolicy::FitExtent
        );
        s.undo().unwrap();
        assert_eq!(content(&s), fitted);
        s.undo().unwrap();
        assert_eq!(content(&s), fixed);
        assert_eq!(
            s.frame_get(&id).unwrap().scale_policy,
            FrameScalePolicy::Fixed
        );
    }

    /// #850: an unknown CRS, one DuckDB cannot project into, a degenerate,
    /// non-finite or mixed fit, a fit outside 1:1 to 1:1e10 and a view that
    /// cannot be reprojected are refused at their argument with no history
    /// step and a byte-identical project; undo then still restores the
    /// previous policy.
    #[test]
    fn an_invalid_crs_or_extent_fails_atomically() {
        let (mut s, page) = session();
        let id = s
            .add_frame(&page, adr_frame(25_000.0))
            .unwrap()
            .node
            .id
            .to_string();
        let fit = [646_000.0, 5_204_000.0, 658_000.0, 5_210_000.0];
        s.set_frame(
            &id,
            FramePatch {
                fit_extent: Some(Some(fit)),
                ..FramePatch::default()
            },
        )
        .unwrap();
        let before = s.project_json().unwrap();
        let revision = s.revision();
        let label = s.undo_label().map(str::to_string);
        let crs = |c: &str| FramePatch {
            crs: Some(Some(c.into())),
            ..FramePatch::default()
        };
        let extent = |e: [f64; 4]| FramePatch {
            fit_extent: Some(Some(e)),
            ..FramePatch::default()
        };
        for (patch, path) in [
            (crs("EPSG:999999"), "/crs"),
            (crs("not a crs"), "/crs"),
            (crs(""), "/crs"),
            (crs("/etc/passwd"), "/crs"),
            (extent([1.0, 0.0, 1.0, 5.0]), "/fit_extent"),
            (extent([0.0, 5.0, 1.0, 5.0]), "/fit_extent"),
            (extent([0.0, f64::NAN, 1.0, 5.0]), "/fit_extent"),
            (extent([0.0, 0.0, f64::INFINITY, 5.0]), "/fit_extent"),
            (extent([-1e12, -1e12, 1e12, 1e12]), "/fit_extent"),
            (
                FramePatch {
                    fit_extent: Some(Some(fit)),
                    center: Some([0.0, 0.0]),
                    ..FramePatch::default()
                },
                "/fit_extent",
            ),
            (
                FramePatch {
                    center: Some([0.0, 0.0]),
                    ..FramePatch::default()
                },
                "/center",
            ),
        ] {
            let p = refusal(s.set_frame(&id, patch.clone()));
            assert_eq!(
                (p.path.as_str(), p.code.as_str()),
                (path, "range"),
                "{patch:?}: {}",
                p.message
            );
            assert_eq!(s.project_json().unwrap(), before, "{patch:?}");
            assert_eq!(s.revision(), revision);
            assert_eq!(s.undo_label().map(str::to_string), label);
        }
        // A view that has no place in the new CRS: a centre far outside the
        // UTM zone's valid area does not map into the polar stereographic
        // one (PROJ answers infinity).
        let (mut s2, page2) = session();
        let far = s2
            .add_frame(
                &page2,
                FrameSpec {
                    center: Some([1e9, 1e9]),
                    ..adr_frame(25_000.0)
                },
            )
            .unwrap()
            .node
            .id
            .to_string();
        let before2 = s2.project_json().unwrap();
        let p = refusal(s2.set_frame(&far, crs("EPSG:3413")));
        assert_eq!(
            (p.path.as_str(), p.code.as_str()),
            ("/crs", "range"),
            "{}",
            p.message
        );
        assert_eq!(s2.project_json().unwrap(), before2);
        // Undo restores the previous policy (a fixed scale) exactly.
        s.undo().unwrap();
        assert_eq!(
            s.frame_get(&id).unwrap().scale_policy,
            FrameScalePolicy::Fixed
        );
        assert_eq!(
            frame_view(&s, &id).2,
            FrameView::fixed(adr_frame(1.0).center.unwrap(), 25_000.0)
        );
    }

    /// #850: `set_art` (the FFI's `Engine.art_set` takes a raw `ArtPatch`)
    /// checks a frame CRS as `set_frame` does, and stores it as given
    /// without reprojecting the view.
    #[test]
    fn set_art_checks_a_frame_crs_too() {
        let (mut s, page) = session();
        let id = s
            .add_frame(&page, adr_frame(25_000.0))
            .unwrap()
            .node
            .id
            .to_string();
        let before = s.project_json().unwrap();
        let p = refusal(s.set_art(
            &id,
            ArtPatch {
                crs: Some(Some(Crs::Epsg { code: 999_999 })),
                ..ArtPatch::default()
            },
        ));
        assert_eq!((p.path.as_str(), p.code.as_str()), ("/crs", "range"));
        assert_eq!(s.project_json().unwrap(), before);
        assert!(
            s.set_art(
                &id,
                ArtPatch {
                    crs: Some(Some(Crs::Epsg { code: 3035 })),
                    ..ArtPatch::default()
                },
            )
            .unwrap()
        );
        let (_, _, view) = frame_view(&s, &id);
        assert_eq!(view.crs, Some(Crs::Epsg { code: 3035 }));
        assert_eq!(
            view.center,
            adr_frame(1.0).center.unwrap(),
            "not reprojected"
        );
    }

    /// #850 with #846: a resize refits a fitted frame (its scale follows
    /// the box, the extent stays inside) and keeps a fixed frame's scale; a
    /// resize that would take a fit past 1:1 is refused at the op.
    #[test]
    fn a_resize_refits_a_fit_and_keeps_a_fixed_scale() {
        let (mut s, page) = session();
        let fixed = s
            .add_frame(&page, adr_frame(25_000.0))
            .unwrap()
            .node
            .id
            .to_string();
        let mut spec = adr_frame(25_000.0);
        spec.at_pt = Some([56.0, 400.0]);
        let fitted = s.add_frame(&page, spec).unwrap().node.id.to_string();
        let fit = [646_000.0, 5_204_000.0, 658_000.0, 5_210_000.0];
        s.set_frame(
            &fitted,
            FramePatch {
                fit_extent: Some(Some(fit)),
                ..FramePatch::default()
            },
        )
        .unwrap();
        let scale_of = |s: &Session, id: &str| s.frame_get(id).unwrap().scale_denominator;
        let (fixed_s, fit_s) = (scale_of(&s, &fixed), scale_of(&s, &fitted));
        s.art_transform(crate::TransformRequest {
            art_ids: vec![fixed.clone(), fitted.clone()],
            op: crate::TransformOp::Scale {
                sx: 2.0,
                sy: 2.0,
                keep_stroke_width: false,
            },
            origin_pt: None,
        })
        .unwrap();
        assert_eq!(scale_of(&s, &fixed), fixed_s, "Fixed keeps S");
        let refit = scale_of(&s, &fitted);
        assert!((fit_s / refit - 2.0).abs() < 1e-9, "{fit_s} → {refit}");
        let got = s.frame_get(&fitted).unwrap();
        assert!(got.extent[0] <= fit[0] && got.extent[2] >= fit[2]);
        assert!(got.extent[1] <= fit[1] && got.extent[3] >= fit[3]);
        // A 1 m fit is 1:4.9 in the 576 pt box; in a 10 000 pt one it would
        // need a scale under 1:1.
        let tiny = [652_000.0, 5_207_000.0, 652_001.0, 5_207_001.0];
        s.set_frame(
            &fitted,
            FramePatch {
                fit_extent: Some(Some(tiny)),
                ..FramePatch::default()
            },
        )
        .map(|_| ())
        .unwrap_or_else(|e| panic!("{e}"));
        let before = s.project_json().unwrap();
        let p = refusal(s.set_art(
            &fitted,
            ArtPatch {
                size_pt: Some([10_000.0, 10_000.0]),
                ..ArtPatch::default()
            },
        ));
        assert_eq!((p.path.as_str(), p.code.as_str()), ("/fit_extent", "range"));
        assert_eq!(s.project_json().unwrap(), before);
    }

    /// A spec with no box and no view (#847's Layout ▸ Add Map Frame).
    fn defaults_only() -> FrameSpec {
        FrameSpec {
            name: None,
            at_pt: None,
            size_pt: None,
            center: None,
            scale_denominator: None,
            rotation_deg: None,
            clip: None,
            fill: None,
            stroke: None,
            stroke_width_pt: None,
            index: None,
        }
    }

    fn project_view(s: &Session) -> String {
        let project: serde_json::Value = serde_json::from_str(&s.project_json().unwrap()).unwrap();
        project["view"].to_string()
    }

    fn new_frame_view(s: &Session, id: &str) -> (FrameView, f64, f64) {
        let ArtKind::Frame { view, w, h, .. } = s.art_get(id).unwrap().node.kind else {
            panic!()
        };
        (view, w, h)
    }

    #[test]
    fn round_scales_are_one_two_two_and_a_half_or_five_times_a_power_of_ten() {
        for (s, round) in [
            (0.3, 1.0),
            (1.0, 1.0),
            (1.1, 2.0),
            (2.1, 2.5),
            (3.0, 5.0),
            (6.0, 10.0),
            (24_000.0, 25_000.0),
            (25_000.0, 25_000.0),
            (25_000.1, 50_000.0),
            (180_000.0, 200_000.0),
            (7.3e8, 1e9),
            (1e11, 1e10),
            (f64::INFINITY, 1e10),
        ] {
            assert_eq!(round_scale_up(s), round, "{s}");
        }
    }

    /// #847: a frame without a box fills the page's margin box; without a
    /// centre or scale it shows the map view's centre at the smallest round
    /// scale that fits the whole view extent in the box. `project.view` is
    /// read, never written: it is byte-identical after the add and its
    /// undo, and a later frame edit does not follow or move it.
    #[test]
    fn a_frame_without_a_view_takes_the_map_view_once_in_a_projected_crs() {
        let (mut s, _) = session();
        let page = s
            .add_page(PageSpec {
                name: None,
                size_pt: PageSize::A4.size_pt(false),
                margins_pt: Some([36.0, 30.0, 40.0, 20.0]),
                bleed_pt: None,
                index: None,
            })
            .unwrap()
            .id
            .to_string();
        // 20 × 12 km around the ADR's centre.
        let [cx, cy] = [652_049.037, 5_207_105.327];
        s.set_view_extent(carto_core::Bbox::new(
            cx - 10_000.0,
            cy - 6_000.0,
            cx + 10_000.0,
            cy + 6_000.0,
        ))
        .unwrap();
        let view = project_view(&s);
        let record = s.add_frame(&page, defaults_only()).unwrap();
        assert_eq!(project_view(&s), view, "project.view, byte for byte");
        let id = record.node.id.to_string();
        let (v, w, h) = new_frame_view(&s, &id);
        let [pw, ph] = PageSize::A4.size_pt(false);
        assert_eq!((w, h), (pw - 50.0, ph - 76.0), "the margin box");
        assert_eq!(record.bounds_pt, [20.0, 36.0, pw - 30.0, ph - 40.0]);
        assert_eq!(v.center, [cx, cy]);
        // 20 km over 545.28 pt is 36.68 m/pt, 1 : 104 000 nominal: the
        // next round scale is 1 : 200 000.
        assert_eq!(v.scale_denominator, 200_000.0);
        let shown = s.frame_get(&id).unwrap().extent;
        assert!(shown[0] <= cx - 10_000.0 && shown[2] >= cx + 10_000.0);
        assert!(shown[1] <= cy - 6_000.0 && shown[3] >= cy + 6_000.0);
        // The next round scale down (1 : 100 000) would not fit it.
        let tighter = core_frame::units_per_point(100_000.0, None) * w;
        assert!(tighter < 20_000.0);
        // Later edits are the frame's own: the map view is not followed.
        assert!(
            s.set_frame(
                &id,
                FramePatch {
                    scale_denominator: Some(25_000.0),
                    ..FramePatch::default()
                }
            )
            .unwrap()
        );
        s.set_view_extent(carto_core::Bbox::new(0.0, 0.0, 1000.0, 1000.0))
            .unwrap();
        assert_eq!(new_frame_view(&s, &id).0.center, [cx, cy]);
        s.undo().unwrap();
        s.undo().unwrap();
        s.undo().unwrap();
        assert!(s.art_list(None).unwrap().is_empty());
        assert_eq!(project_view(&s), view);
    }

    /// The same in EPSG:4326, whose units are degrees: the fit counts the
    /// degrees per point of ADR 0015's equation; and an explicit centre or
    /// scale is still honoured on its own.
    #[test]
    fn a_frame_without_a_view_fits_a_geographic_view_and_explicit_values_win() {
        let mut s = Session::new("Frames");
        s.set_crs("EPSG:4326").unwrap();
        let page = s
            .add_page(PageSpec {
                name: None,
                size_pt: PageSize::A4.size_pt(true),
                margins_pt: Some([28.0; 4]),
                bleed_pt: None,
                index: None,
            })
            .unwrap()
            .id
            .to_string();
        s.set_view_extent(carto_core::Bbox::new(5.0, 45.0, 17.0, 49.0))
            .unwrap();
        let view = project_view(&s);
        let id = s
            .add_frame(&page, defaults_only())
            .unwrap()
            .node
            .id
            .to_string();
        let (v, w, h) = new_frame_view(&s, &id);
        assert_eq!(v.center, [11.0, 47.0]);
        let degrees = carto_data::geographic_degrees_per_unit("EPSG:4326");
        assert_eq!(degrees, Some(1.0));
        let fits = |scale: f64| {
            let m = core_frame::units_per_point(scale, degrees);
            w * m >= 12.0 - 1e-9 && h * m >= 4.0 - 1e-9
        };
        // 12° over 785.89 pt: 1 : 4.8 M nominal, so 1 : 5 M.
        assert_eq!(v.scale_denominator, 5_000_000.0);
        assert!(fits(5_000_000.0) && !fits(2_500_000.0));
        let got = s.frame_get(&id).unwrap();
        assert_eq!(got.crs, "EPSG:4326");
        assert!(got.extent[0] <= 5.0 && got.extent[2] >= 17.0, "{got:?}");
        assert_eq!(project_view(&s), view);

        // An explicit centre keeps the fitted scale; an explicit scale the
        // view's centre; both, the spec's.
        let at = |spec: FrameSpec, s: &mut Session| {
            let id = s.add_frame(&page, spec).unwrap().node.id.to_string();
            new_frame_view(s, &id).0
        };
        let v = at(
            FrameSpec {
                center: Some([10.0, 46.0]),
                ..defaults_only()
            },
            &mut s,
        );
        assert_eq!((v.center, v.scale_denominator), ([10.0, 46.0], 5_000_000.0));
        let v = at(
            FrameSpec {
                scale_denominator: Some(25_000.0),
                ..defaults_only()
            },
            &mut s,
        );
        assert_eq!((v.center, v.scale_denominator), ([11.0, 47.0], 25_000.0));
        let v = at(adr_frame(25_000.0), &mut s);
        assert_eq!(
            (v.center, v.scale_denominator),
            ([652_049.037, 5_207_105.327], 25_000.0)
        );
        assert_eq!(project_view(&s), view);
    }

    #[test]
    fn a_frame_survives_saving_and_reopening_the_package() {
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("p.bcarto");
        let (mut s, page) = session();
        let added = s.add_frame(&page, adr_frame(25_000.0)).unwrap();
        s.save_package(&package).unwrap();
        let reopened = Session::open_package(&package).unwrap();
        assert_eq!(reopened.art_list(None).unwrap(), [added]);
    }
}
