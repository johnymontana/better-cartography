//! The map-frame kind (#844): a `w` × `h` point box on the page that shows
//! the project's layers at its own centre and scale, without touching the
//! project's map view.
//!
//! A frame's map is in the frame CRS: `view.crs` when the frame has one of
//! its own (#850), the project CRS otherwise. It is placed in the box by ADR
//! 0015's frame view equation: a frame-CRS point (X, Y) is at frame-local
//! `[u, v] = [w/2, h/2] + [(X − Cx)/m, −(Y − Cy)/m]`, where `m` is
//! [`units_per_point`] (`S × 0.0254 / 72` CRS units per point, for a
//! geographic CRS divided by `degrees_per_unit × 111 320`). The scene is
//! built for that box at its physical size (`carto_render::page`), so its
//! strokes, symbols and labels keep their point sizes at any output DPI.
//!
//! The centre C and scale S come from the frame's scale policy (#850,
//! [`FrameView::scale_policy`], resolved by [`resolve`]): a fixed scale is
//! the view's own `center` and `scale_denominator`; a fit to `fit_extent`
//! centres the extent and takes `m = max(extent w / w, extent h / h)`, so
//! the box's aspect wins and the extent widens on one axis, never cropped.
//! A resize therefore refits a fitted frame and keeps a fixed frame's scale.
//!
//! Turning a frame is #895's: a non-zero `view.rotation_deg`, and a frame
//! node whose transform turns, scales or reflects its box (ADR 0015 makes a
//! frame's transform rigid; turning it is a rotation of the map), are
//! refused as unavailable, naming #895.
//!
//! A frame's [`FrameView::overrides`] (#859) hide layers or their labels in
//! that frame only ([`super::frame_overrides`]); a frame without any is
//! written exactly as before.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::frame_grid::FrameGrid;
use super::frame_overrides::FrameLayerOverride;
use super::{Appearance, ArtError, ArtField, MAX_ART_EXTENT_PT};
use crate::display_list::Item;
use crate::geo::{Bbox, Crs};
use crate::project::LayerId;

/// The issue that owns frame rotation, which every refusal of a turned
/// frame names.
pub const FRAME_ROTATION_ISSUE: &str = "#895";
/// The smallest scale denominator of a frame: 1:1.
pub const MIN_FRAME_SCALE: f64 = 1.0;
/// The largest scale denominator of a frame: 1:10 000 000 000, far smaller
/// than a world map on a postage stamp.
pub const MAX_FRAME_SCALE: f64 = 1e10;
/// The largest magnitude of a frame centre coordinate, in CRS units.
pub const MAX_FRAME_CENTER: f64 = 1e12;

/// Metres per point (1/72 in), as `carto_render::Viewport` counts them.
const METRES_PER_POINT: f64 = 0.0254 / 72.0;
/// Metres per degree at the equator, as `carto_render::Viewport` counts
/// them for a geographic CRS.
const METRES_PER_DEGREE: f64 = 111_320.0;

/// What a frame shows: the frame-CRS point at the centre of its box, the
/// nominal scale (ADR 0015: in CRS units, not true ground scale), the map's
/// rotation inside the box, which must be 0 until #895, and optionally the
/// frame's own CRS and an extent to fit (#850).
///
/// While `fit_extent` is set the frame fits it ([`FrameScale::FitExtent`]):
/// the box shows the extent's centre (which an edit through `ArtPatch` also
/// stores in `center`) at the scale that fits it, and `scale_denominator`
/// is kept for when the frame returns to a fixed scale. [`resolve`] gives
/// the centre and scale the frame shows either way.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FrameView {
    /// `[x, y]` in the frame CRS (x easting or longitude), its units.
    pub center: [f64; 2],
    /// The N of 1 : N, [`MIN_FRAME_SCALE`] to [`MAX_FRAME_SCALE`].
    pub scale_denominator: f64,
    /// Degrees clockwise; only 0 until #895.
    #[serde(default)]
    pub rotation_deg: f64,
    /// The frame's own CRS (#850); the project CRS when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crs: Option<Crs>,
    /// `[min_x, min_y, max_x, max_y]` in the frame CRS to fit in the box
    /// (#850): the frame's scale policy is then a fit, not `scale_denominator`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fit_extent: Option<[f64; 4]>,
    /// Per-layer differences from the shared layers in this frame only
    /// (#859): hidden layers and suppressed labels, keyed by layer id.
    /// Not written when empty.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub overrides: BTreeMap<LayerId, FrameLayerOverride>,
    /// Graticules and projected grids over the map (#872,
    /// [`super::frame_grid`]), bottom first. Not written when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub grids: Vec<FrameGrid>,
}

/// A frame's scale policy (#850): a fixed scale denominator, or an extent
/// in the frame CRS fitted to the box (its aspect wins: the extent widens,
/// never crops).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FrameScale {
    Fixed(f64),
    FitExtent(Bbox),
}

impl FrameView {
    /// A fixed-scale view in the project CRS, unrotated: what #844 made.
    pub fn fixed(center: [f64; 2], scale_denominator: f64) -> FrameView {
        FrameView {
            center,
            scale_denominator,
            rotation_deg: 0.0,
            crs: None,
            fit_extent: None,
            overrides: BTreeMap::new(),
            grids: Vec::new(),
        }
    }

    /// [`FrameScale::FitExtent`] while `fit_extent` is set, otherwise
    /// [`FrameScale::Fixed`] at `scale_denominator`.
    pub fn scale_policy(&self) -> FrameScale {
        match self.fit_extent {
            Some([x0, y0, x1, y1]) => FrameScale::FitExtent(Bbox::new(x0, y0, x1, y1)),
            None => FrameScale::Fixed(self.scale_denominator),
        }
    }
}

/// The frame-CRS units one point of the frame's box spans at
/// `scale_denominator`: `S × 0.0254 / 72`, or for a geographic CRS whose
/// unit is `degrees_per_unit` degrees that many metres over
/// `degrees_per_unit × 111 320` (ADR 0015).
pub fn units_per_point(scale_denominator: f64, degrees_per_unit: Option<f64>) -> f64 {
    let metres = scale_denominator * METRES_PER_POINT;
    match degrees_per_unit {
        Some(d) => metres / (d * METRES_PER_DEGREE),
        None => metres,
    }
}

/// The centre and `m` (frame-CRS units per point) a `w` × `h` point box
/// shows `view` at: the view's own under a fixed scale; under a fit the
/// extent's centre and `max(extent w / w, extent h / h)`.
fn centre_and_m(
    view: &FrameView,
    w: f64,
    h: f64,
    degrees_per_unit: Option<f64>,
) -> ([f64; 2], f64) {
    match view.scale_policy() {
        FrameScale::Fixed(s) => (view.center, units_per_point(s, degrees_per_unit)),
        FrameScale::FitExtent(b) => (b.center(), (b.width() / w).max(b.height() / h)),
    }
}

/// The centre `[x, y]` in the frame CRS and the scale denominator S a `w` ×
/// `h` point box shows `view` at, by its [scale policy](FrameView::scale_policy):
/// deterministic, and the one place a fit is resolved ([`extent`] and
/// `carto_render::page::frame::frame_viewport` go through it).
pub fn resolve(view: &FrameView, w: f64, h: f64, degrees_per_unit: Option<f64>) -> ([f64; 2], f64) {
    match view.scale_policy() {
        FrameScale::Fixed(s) => (view.center, s),
        FrameScale::FitExtent(_) => {
            let (centre, m) = centre_and_m(view, w, h, degrees_per_unit);
            (centre, m / units_per_point(1.0, degrees_per_unit))
        }
    }
}

/// `[min_x, min_y, max_x, max_y]` in the frame CRS of what a `w` × `h` point
/// box shows of `view` (unrotated): `w × m` by `h × m` about the
/// [resolved](resolve) centre. A fitted extent lies inside it, touching it
/// on at least one axis.
pub fn extent(view: &FrameView, w: f64, h: f64, degrees_per_unit: Option<f64>) -> [f64; 4] {
    let ([cx, cy], m) = centre_and_m(view, w, h, degrees_per_unit);
    let (hw, hh) = (w / 2.0 * m, h / 2.0 * m);
    [cx - hw, cy - hh, cx + hw, cy + hh]
}

/// The frame-CRS units per point of what `view` shows in a `w` × `h` box:
/// [`units_per_point`] of its [resolved](resolve) scale.
pub fn resolved_units_per_point(
    view: &FrameView,
    w: f64,
    h: f64,
    degrees_per_unit: Option<f64>,
) -> f64 {
    centre_and_m(view, w, h, degrees_per_unit).1
}

/// The structured refusal of a turned frame, at `field`.
fn rotation_unavailable(field: ArtField, what: &str) -> ArtError {
    ArtError::unavailable(
        field,
        FRAME_ROTATION_ISSUE,
        format!(
            "{what}: rotating a map frame is not available yet ({FRAME_ROTATION_ISSUE}); \
             it must be 0"
        ),
    )
}

/// The box `w` × `h` more than 0 and at most [`MAX_ART_EXTENT_PT`]; the
/// view's centre finite and within ±[`MAX_FRAME_CENTER`]; its scale
/// denominator [`MIN_FRAME_SCALE`] to [`MAX_FRAME_SCALE`]; a fit extent
/// finite, within ±[`MAX_FRAME_CENTER`], with min < max on both axes and a
/// finite `m` in the box; a CRS definition not empty; its rotation 0
/// (anything else is unavailable until #895). This is structure only: the
/// CRS itself, and the scale a fit resolves to (which needs the CRS's unit),
/// are checked by `carto_session`, which knows PROJ.
pub(super) fn validate(w: f64, h: f64, view: &FrameView) -> Result<(), ArtError> {
    let side = |v: f64| v.is_finite() && v > 0.0 && v <= MAX_ART_EXTENT_PT;
    if !(side(w) && side(h)) {
        return Err(ArtError::new(
            ArtField::SizePt,
            format!(
                "a map frame's width and height must be more than 0 and at most \
                 {MAX_ART_EXTENT_PT} pt, not {w}×{h}"
            ),
        ));
    }
    // A fit sets the centre, so its own refusal comes first.
    if let Some(e @ [x0, y0, x1, y1]) = view.fit_extent {
        let ok = e
            .iter()
            .all(|v| v.is_finite() && v.abs() <= MAX_FRAME_CENTER)
            && x0 < x1
            && y0 < y1;
        if !ok {
            return Err(ArtError::new(
                ArtField::FitExtent,
                format!(
                    "a map frame's fit extent must be finite, within ±{MAX_FRAME_CENTER} map \
                     units and have min < max on both axes, not {x0}, {y0}, {x1}, {y1}"
                ),
            ));
        }
        let m = (x1 - x0) / w;
        let m = m.max((y1 - y0) / h);
        if !(m.is_finite() && m > 0.0) {
            return Err(ArtError::new(
                ArtField::FitExtent,
                format!("a map frame cannot fit {x0}, {y0}, {x1}, {y1} in a {w}×{h} pt box"),
            ));
        }
    }
    let [cx, cy] = view.center;
    if !(cx.is_finite() && cy.is_finite())
        || cx.abs() > MAX_FRAME_CENTER
        || cy.abs() > MAX_FRAME_CENTER
    {
        return Err(ArtError::new(
            ArtField::Center,
            format!(
                "a map frame's centre must be finite and within ±{MAX_FRAME_CENTER} map units, \
                 not {cx}, {cy}"
            ),
        ));
    }
    let s = view.scale_denominator;
    if !(s.is_finite() && (MIN_FRAME_SCALE..=MAX_FRAME_SCALE).contains(&s)) {
        return Err(ArtError::new(
            ArtField::ScaleDenominator,
            format!(
                "a map frame's scale denominator must be {MIN_FRAME_SCALE} to {MAX_FRAME_SCALE}, \
                 not {s}"
            ),
        ));
    }
    if let Some(Crs::Proj { definition }) = &view.crs
        && definition.trim().is_empty()
    {
        return Err(ArtError::new(
            ArtField::Crs,
            "a map frame's CRS must not be empty",
        ));
    }
    if !view.rotation_deg.is_finite() {
        return Err(ArtError::new(
            ArtField::RotationDeg,
            format!(
                "a map frame's rotation must be finite, not {}",
                view.rotation_deg
            ),
        ));
    }
    if view.rotation_deg != 0.0 {
        return Err(rotation_unavailable(
            ArtField::RotationDeg,
            &format!("the frame's view is turned {}°", view.rotation_deg),
        ));
    }
    super::frame_grid::validate(&view.grids).map_err(super::frame_grid::GridError::into_art_error)
}

/// The scale `view` [resolves](resolve) to in a `w` × `h` box, given its
/// frame CRS's `degrees_per_unit`, [`MIN_FRAME_SCALE`] to
/// [`MAX_FRAME_SCALE`]: what a fit needs beyond [`validate`]'s structure,
/// since its scale depends on the CRS's unit. A fixed scale passes here
/// exactly when it passes `validate`.
pub fn validate_resolved(
    view: &FrameView,
    w: f64,
    h: f64,
    degrees_per_unit: Option<f64>,
) -> Result<(), ArtError> {
    let FrameScale::FitExtent(_) = view.scale_policy() else {
        return Ok(());
    };
    let (_, s) = resolve(view, w, h, degrees_per_unit);
    if s.is_finite() && (MIN_FRAME_SCALE..=MAX_FRAME_SCALE).contains(&s) {
        return Ok(());
    }
    Err(ArtError::new(
        ArtField::FitExtent,
        format!(
            "fitting this extent in a {w}×{h} pt box needs a scale of 1:{s}; a map frame's \
             scale denominator must be {MIN_FRAME_SCALE} to {MAX_FRAME_SCALE}"
        ),
    ))
}

/// A frame's transform is a translation only: ADR 0015 makes it rigid (a
/// resize changes `w` and `h`, never a scale), and a turned box is a
/// rotated map, which is #895's.
pub(super) fn validate_transform(t: &[f64; 6]) -> Result<(), ArtError> {
    let [a, b, c, d, _, _] = *t;
    if [a, b, c, d] == [1.0, 0.0, 0.0, 1.0] {
        return Ok(());
    }
    if b == 0.0 && c == 0.0 {
        return Err(ArtError::new(
            ArtField::Transform,
            format!(
                "a map frame's transform must not scale or reflect it (ADR 0015); resize the \
                 frame instead (its a and d are {a} and {d}, not 1)"
            ),
        ));
    }
    Err(rotation_unavailable(
        ArtField::Transform,
        "the frame's box is turned on the page",
    ))
}

/// What a frame draws without its map: the fill under where the map goes
/// and the stroke (its neatline) over it, as a rectangle draws them.
/// `carto_render::page` puts the map between the two.
pub(super) fn to_items(w: f64, h: f64, appearance: &Appearance) -> Vec<Item> {
    let mut items = background_items(w, h, appearance);
    items.extend(neatline_items(w, h, appearance));
    items
}

/// The frame's fill slots alone (#866): what the map draws over.
pub fn background_items(w: f64, h: f64, appearance: &Appearance) -> Vec<Item> {
    super::rect::to_items(w, h, 0.0, &appearance.fills_only())
}

/// The frame's stroke slots alone (#866): its neatline, over the map and
/// not clipped with it.
pub fn neatline_items(w: f64, h: f64, appearance: &Appearance) -> Vec<Item> {
    super::rect::to_items(w, h, 0.0, &appearance.strokes_only())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::art::{ArtKind, ArtNode, Paint, Stroke};
    use crate::style::Color;

    fn view(scale: f64) -> FrameView {
        FrameView::fixed([652_049.037, 5_207_105.327], scale)
    }

    fn frame(w: f64, h: f64, view: FrameView) -> ArtNode {
        ArtNode::new(
            "Map",
            ArtKind::Frame {
                w,
                h,
                view,
                clip: true,
            },
        )
    }

    /// ADR 0015's E2 and E3: the anchor 745.962 m east and 575.073 m north
    /// of the centre is at frame-local (228.582, 42.795) at 1:25 000 and
    /// (152.458, 101.479) at 1:250 000 in a 288 × 216 pt frame.
    #[test]
    fn adr0015_e2_e3_the_frame_view_places_a_point_as_the_adr_says() {
        for (scale, u, v) in [(25_000.0, 228.582, 42.795), (250_000.0, 152.458, 101.479)] {
            let m = units_per_point(scale, None);
            let [x0, _, _, y1] = extent(&view(scale), 288.0, 216.0, None);
            // The extent's top-left corner is frame-local (0, 0).
            let (x, y) = (652_049.037 + 745.962, 5_207_105.327 + 575.073);
            let (fu, fv) = ((x - x0) / m, (y1 - y) / m);
            assert!((fu - u).abs() < 1e-3 && (fv - v).abs() < 1e-3, "{fu}, {fv}");
        }
        assert!((units_per_point(25_000.0, None) - 8.819_444).abs() < 1e-6);
        // Geographic: the same scale in degrees at the equator.
        let deg = units_per_point(25_000.0, Some(1.0));
        assert!((deg * 111_320.0 - 8.819_444).abs() < 1e-6, "{deg}");
    }

    #[test]
    fn a_frame_round_trips_as_documented_json_and_clips_by_default() {
        let node = frame(288.0, 216.0, view(25_000.0));
        let json = serde_json::to_value(&node.kind).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"type": "frame", "w": 288.0, "h": 216.0, "clip": true,
                "view": {"center": [652_049.037, 5_207_105.327],
                         "scale_denominator": 25_000.0, "rotation_deg": 0.0}})
        );
        let plain: ArtKind = serde_json::from_value(serde_json::json!({"type": "frame",
            "w": 10, "h": 20, "view": {"center": [1, 2], "scale_denominator": 5000}}))
        .unwrap();
        let ArtKind::Frame { clip, view, .. } = plain else {
            panic!("{plain:?}")
        };
        assert!(clip);
        assert_eq!(view.rotation_deg, 0.0);
        // #850: a frame CRS and a fit extent are additive fields, absent
        // (and so byte-identical JSON) when unset; an unknown field is
        // still refused.
        let mut extra = json.clone();
        extra["view"]["crs"] = serde_json::json!({"kind": "epsg", "code": 3035});
        extra["view"]["fit_extent"] = serde_json::json!([0, 0, 10, 20]);
        let ArtKind::Frame { view: own, .. } = serde_json::from_value::<ArtKind>(extra).unwrap()
        else {
            panic!()
        };
        assert_eq!(own.crs, Some(Crs::Epsg { code: 3035 }));
        assert_eq!(
            own.scale_policy(),
            FrameScale::FitExtent(Bbox::new(0.0, 0.0, 10.0, 20.0))
        );
        let mut unknown = json.clone();
        unknown["view"]["scale"] = 1.into();
        assert!(serde_json::from_value::<ArtKind>(unknown).is_err());
        node.validate().unwrap();
        assert_eq!(node.local_bounds(), [0.0, 0.0, 288.0, 216.0]);
        assert_eq!(node.kind.kind_name(), "frame");
        assert_eq!(node.kind.noun(), "map frame");
    }

    /// #850: a fit centres the extent and takes the larger of its two
    /// units-per-point, so the box's aspect wins and the extent widens on
    /// one axis, never cropped; a fixed scale is the view's own. A resize
    /// refits a fitted frame and keeps a fixed frame's scale.
    #[test]
    fn a_fit_centres_the_extent_and_widens_it_to_the_box_aspect() {
        let fit = FrameView {
            fit_extent: Some([1000.0, 2000.0, 5000.0, 4000.0]),
            ..view(25_000.0)
        };
        assert_eq!(
            fit.scale_policy(),
            FrameScale::FitExtent(Bbox::new(1000.0, 2000.0, 5000.0, 4000.0))
        );
        assert_eq!(view(25_000.0).scale_policy(), FrameScale::Fixed(25_000.0));
        // 4000 × 2000 units in a 200 × 200 pt box: x is the tighter axis,
        // m = 20, and y widens to 4000 about the centre.
        let (centre, s) = resolve(&fit, 200.0, 200.0, None);
        assert_eq!(centre, [3000.0, 3000.0]);
        assert!((s - 20.0 / units_per_point(1.0, None)).abs() < 1e-6, "{s}");
        assert_eq!(
            extent(&fit, 200.0, 200.0, None),
            [1000.0, 1000.0, 5000.0, 5000.0]
        );
        assert!((resolved_units_per_point(&fit, 200.0, 200.0, None) - 20.0).abs() < 1e-12);
        // A wide box: y is the tighter axis, m = 2000 / 50 = 40, x widens.
        let [x0, y0, x1, y1] = extent(&fit, 400.0, 50.0, None);
        assert_eq!([y0, y1], [2000.0, 4000.0]);
        assert_eq!([x0, x1], [3000.0 - 8000.0, 3000.0 + 8000.0]);
        // The extent always lies inside what the box shows.
        for (w, h) in [(10.0, 500.0), (500.0, 10.0), (288.0, 216.0)] {
            let [a, b, c, d] = extent(&fit, w, h, None);
            assert!(a <= 1000.0 && b <= 2000.0 && c >= 5000.0 && d >= 4000.0);
            assert!((a - 1000.0).abs() < 1e-9 || (b - 2000.0).abs() < 1e-9);
        }
        // A resize under Fixed keeps S and m; under a fit S follows the box.
        let fixed = view(25_000.0);
        assert_eq!(resolve(&fixed, 100.0, 100.0, None).1, 25_000.0);
        assert_eq!(resolve(&fixed, 400.0, 100.0, None).1, 25_000.0);
        let (_, small) = resolve(&fit, 100.0, 100.0, None);
        let (_, large) = resolve(&fit, 400.0, 400.0, None);
        assert!((small / large - 4.0).abs() < 1e-9, "{small} {large}");
        // Geographic: S counts the degree at the equator, as for Fixed.
        let deg = FrameView {
            fit_extent: Some([10.0, 46.0, 12.0, 48.0]),
            ..view(1.0)
        };
        let (_, s) = resolve(&deg, 288.0, 288.0, Some(1.0));
        let m = 2.0 / 288.0;
        assert!((units_per_point(s, Some(1.0)) - m).abs() < 1e-12);
        validate_resolved(&deg, 288.0, 288.0, Some(1.0)).unwrap();
        // A fit that resolves past 1:1e10 is refused at fit_extent.
        let huge = FrameView {
            fit_extent: Some([-1e12, -1e12, 1e12, 1e12]),
            ..view(1.0)
        };
        let e = validate_resolved(&huge, 1.0, 1.0, None).unwrap_err();
        assert_eq!(e.field, ArtField::FitExtent);
        validate_resolved(&view(25_000.0), 1.0, 1.0, None).unwrap();
    }

    #[test]
    fn bad_frames_are_refused_with_their_field_and_rotation_names_895() {
        let refused = |node: ArtNode| node.validate().unwrap_err();
        for (node, field, words) in [
            (frame(0.0, 10.0, view(1e4)), ArtField::SizePt, "width"),
            (frame(f64::NAN, 10.0, view(1e4)), ArtField::SizePt, "width"),
            (
                frame(10.0, MAX_ART_EXTENT_PT * 2.0, view(1e4)),
                ArtField::SizePt,
                "width",
            ),
            (
                frame(
                    10.0,
                    10.0,
                    FrameView {
                        center: [f64::INFINITY, 0.0],
                        ..view(1e4)
                    },
                ),
                ArtField::Center,
                "centre",
            ),
            (
                frame(
                    10.0,
                    10.0,
                    FrameView {
                        center: [0.0, 1e13],
                        ..view(1e4)
                    },
                ),
                ArtField::Center,
                "centre",
            ),
            (
                frame(10.0, 10.0, view(0.5)),
                ArtField::ScaleDenominator,
                "scale",
            ),
            (
                frame(10.0, 10.0, view(f64::NAN)),
                ArtField::ScaleDenominator,
                "scale",
            ),
            (
                frame(10.0, 10.0, view(1e11)),
                ArtField::ScaleDenominator,
                "scale",
            ),
            (
                frame(
                    10.0,
                    10.0,
                    FrameView {
                        rotation_deg: f64::NAN,
                        ..view(1e4)
                    },
                ),
                ArtField::RotationDeg,
                "finite",
            ),
            (
                frame(
                    10.0,
                    10.0,
                    FrameView {
                        fit_extent: Some([0.0, 0.0, 0.0, 10.0]),
                        ..view(1e4)
                    },
                ),
                ArtField::FitExtent,
                "min < max",
            ),
            (
                frame(
                    10.0,
                    10.0,
                    FrameView {
                        fit_extent: Some([5.0, 0.0, 1.0, 10.0]),
                        ..view(1e4)
                    },
                ),
                ArtField::FitExtent,
                "min < max",
            ),
            (
                frame(
                    10.0,
                    10.0,
                    FrameView {
                        fit_extent: Some([0.0, f64::NAN, 1.0, 10.0]),
                        ..view(1e4)
                    },
                ),
                ArtField::FitExtent,
                "finite",
            ),
            (
                frame(
                    10.0,
                    10.0,
                    FrameView {
                        fit_extent: Some([0.0, 0.0, 1e13, 10.0]),
                        ..view(1e4)
                    },
                ),
                ArtField::FitExtent,
                "finite",
            ),
            (
                frame(
                    10.0,
                    10.0,
                    FrameView {
                        crs: Some(Crs::Proj {
                            definition: " ".into(),
                        }),
                        ..view(1e4)
                    },
                ),
                ArtField::Crs,
                "empty",
            ),
        ] {
            let error = refused(node);
            assert_eq!(error.field, field, "{error}");
            assert!(error.message.contains(words), "{error}");
            assert_eq!(error.unavailable_until, None, "{error}");
        }
        // Rotation, of the view or of the box, is #895's.
        for turned in [
            frame(
                10.0,
                10.0,
                FrameView {
                    rotation_deg: 30.0,
                    ..view(1e4)
                },
            ),
            frame(
                10.0,
                10.0,
                FrameView {
                    rotation_deg: 360.0,
                    ..view(1e4)
                },
            ),
            {
                let mut n = frame(10.0, 10.0, view(1e4));
                let (c, s) = (30f64.to_radians().cos(), 30f64.to_radians().sin());
                n.transform = [c, s, -s, c, 5.0, 5.0];
                n
            },
        ] {
            let error = refused(turned);
            assert_eq!(error.unavailable_until, Some("#895"), "{error}");
            assert!(error.message.contains("#895"), "{error}");
        }
        // A scale or reflection is not a rotation: refused, not unavailable.
        let mut scaled = frame(10.0, 10.0, view(1e4));
        scaled.transform = [2.0, 0.0, 0.0, 1.0, 0.0, 0.0];
        let error = refused(scaled);
        assert_eq!(
            (error.field, error.unavailable_until),
            (ArtField::Transform, None)
        );
        let mut moved = frame(10.0, 10.0, view(1e4));
        moved.transform = [1.0, 0.0, 0.0, 1.0, 40.0, -3.0];
        moved.validate().unwrap();
        assert_eq!(moved.page_bounds(), [40.0, -3.0, 50.0, 7.0]);
    }

    #[test]
    fn a_frame_draws_its_fill_under_and_its_neatline_over_the_map() {
        let look = Appearance::fill(Paint::solid(Color::WHITE))
            .with_stroke(Some(Stroke::solid(Color::BLACK, 0.5)));
        let under = background_items(100.0, 50.0, &look);
        let over = neatline_items(100.0, 50.0, &look);
        let [Item::Path(fill)] = under.as_slice() else {
            panic!("{under:?}")
        };
        let [Item::Path(line)] = over.as_slice() else {
            panic!("{over:?}")
        };
        assert!(fill.fill.is_some() && fill.stroke.is_none());
        assert!(line.fill.is_none() && line.stroke.is_some());
        assert_eq!(to_items(100.0, 50.0, &look), [under, over].concat());
        assert!(to_items(100.0, 50.0, &Appearance::none()).is_empty());
    }
}
