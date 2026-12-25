//! The map-frame kind (#844): a `w` × `h` point box on the page that shows
//! the project's layers at its own centre and scale, without touching the
//! project's map view.
//!
//! A frame's map is in the frame CRS: `view.crs` when the frame has one of
//! its own (#850), the project CRS otherwise. It is placed in the box by ADR
//! 0015's frame view equation ([`to_local`], [`from_local`]): a frame-CRS
//! point (X, Y) is at frame-local
//! `[u, v] = [w/2, h/2] + Rθ · [(X − Cx)/m, −(Y − Cy)/m]`, where `m` is
//! [`units_per_point`] (`S × 0.0254 / 72` CRS units per point, for a
//! geographic CRS divided by `degrees_per_unit × 111 320`) and Rθ turns by
//! the view's rotation θ, clockwise on the page. The scene is built at the
//! box's physical size (`carto_render::page`), so its strokes, symbols and
//! labels keep their point sizes at any output DPI.
//!
//! The centre C and scale S come from the frame's scale policy (#850,
//! [`FrameView::scale_policy`], resolved by [`resolve`]): a fixed scale is
//! the view's own `center` and `scale_denominator`; a fit to `fit_extent`
//! centres the extent and takes `m = max(extent w / w, extent h / h)`, so
//! the box's aspect wins and the extent widens on one axis, never cropped.
//! A resize therefore refits a fitted frame and keeps a fixed frame's scale.
//!
//! A frame turns two ways (#895, ADR 0015 §Rotation): `view.rotation_deg`
//! turns the map inside the box, and the node's transform may turn the box
//! on the page (it is rigid: a scale, reflection or shear is refused, since
//! resizing changes `w` and `h`). The angle is stored as given and used
//! modulo 360 ([`turn_deg`]), so 390 stays 390 and draws as 30. Under a
//! turned view, [`extent`] is the bounding box of the turned box (the query
//! window), and a fit keeps the whole extent inside the turned box, still
//! widening it, never cropping. At θ = 0 every value is what it was before.
//!
//! A frame's [`FrameView::overrides`] (#859) hide layers or their labels in
//! that frame only ([`super::frame_overrides`]); a frame without any is
//! written exactly as before.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::frame_grid::FrameGrid;
use super::frame_overrides::FrameLayerOverride;
use super::transform::rotation;
use super::{Appearance, ArtError, ArtField, MAX_ART_EXTENT_PT};
use crate::display_list::Item;
use crate::geo::{Bbox, Crs};
use crate::project::LayerId;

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
/// rotation inside the box (#895), and optionally the frame's own CRS and
/// an extent to fit (#850).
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
    /// Degrees clockwise on the page that the map turns in the box (#895):
    /// kept as given, used modulo 360.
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
    /// Other frames whose visible boundaries appear on this map.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extent_indicators: Vec<ExtentIndicator>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExtentIndicator {
    pub of: super::ArtId,
    #[serde(default)]
    pub style: IndicatorStyle,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct IndicatorStyle {
    pub color: crate::Color,
    pub width_pt: f64,
}

impl Default for IndicatorStyle {
    fn default() -> Self {
        Self {
            color: crate::Color::rgb(183, 58, 31),
            width_pt: 1.5,
        }
    }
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
            extent_indicators: vec![],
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

/// The angle `view`'s map turns in its box, degrees clockwise in
/// `[0, 360)`: its `rotation_deg` modulo 360 (ADR 0015 §Rotation), so 390
/// gives exactly what 30 gives.
pub fn turn_deg(view: &FrameView) -> f64 {
    let turned = view.rotation_deg.rem_euclid(360.0);
    // A tiny negative angle rounds up to a whole turn.
    if turned >= 360.0 { 0.0 } else { turned }
}

/// The sides of the bounding box of a `w` × `h` box turned `deg` degrees:
/// `(w |cos| + h |sin|, w |sin| + h |cos|)`, exactly `(w, h)` at 0.
pub fn turned_sides(w: f64, h: f64, deg: f64) -> (f64, f64) {
    let [cos, sin, ..] = rotation(deg);
    let (c, s) = (cos.abs(), sin.abs());
    (w * c + h * s, w * s + h * c)
}

/// The centre and `m` (frame-CRS units per point) a `w` × `h` point box
/// shows `view` at: the view's own under a fixed scale; under a fit the
/// extent's centre and the smallest `m` at which the extent, turned by the
/// view, lies inside the box: `max((ew |cos| + eh |sin|) / w, (ew |sin| +
/// eh |cos|) / h)`, which is `max(ew / w, eh / h)` unturned.
fn centre_and_m(
    view: &FrameView,
    w: f64,
    h: f64,
    degrees_per_unit: Option<f64>,
) -> ([f64; 2], f64) {
    match view.scale_policy() {
        FrameScale::Fixed(s) => (view.center, units_per_point(s, degrees_per_unit)),
        FrameScale::FitExtent(b) => {
            let (ew, eh) = turned_sides(b.width(), b.height(), turn_deg(view));
            (b.center(), (ew / w).max(eh / h))
        }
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
/// box shows of `view`: the bounding box of the box's corners taken to the
/// frame CRS ([`from_local`]), `w × m` by `h × m` about the
/// [resolved](resolve) centre when the view is not turned. It is the query
/// window of the frame's map. A fitted extent lies inside it, touching it
/// on at least one axis.
pub fn extent(view: &FrameView, w: f64, h: f64, degrees_per_unit: Option<f64>) -> [f64; 4] {
    let ([cx, cy], m) = centre_and_m(view, w, h, degrees_per_unit);
    let (sw, sh) = turned_sides(w, h, turn_deg(view));
    let (hw, hh) = (sw / 2.0 * m, sh / 2.0 * m);
    [cx - hw, cy - hh, cx + hw, cy + hh]
}

/// ADR 0015's frame view equation: the frame-local point `[u, v]` (points
/// from the box's top-left corner, y down) at which a `w` × `h` box showing
/// `view` draws the frame-CRS point `xy`:
/// `[w/2, h/2] + Rθ · [(X − Cx)/m, −(Y − Cy)/m]`, C and m
/// [resolved](resolve), θ the view's [`turn_deg`].
pub fn to_local(
    view: &FrameView,
    w: f64,
    h: f64,
    degrees_per_unit: Option<f64>,
    xy: [f64; 2],
) -> [f64; 2] {
    let ([cx, cy], m) = centre_and_m(view, w, h, degrees_per_unit);
    let [a, b, c, d, ..] = rotation(turn_deg(view));
    let (dx, dy) = ((xy[0] - cx) / m, -(xy[1] - cy) / m);
    [w / 2.0 + a * dx + c * dy, h / 2.0 + b * dx + d * dy]
}

/// The frame-CRS point a `w` × `h` box showing `view` draws at frame-local
/// `uv`: the inverse of [`to_local`].
pub fn from_local(
    view: &FrameView,
    w: f64,
    h: f64,
    degrees_per_unit: Option<f64>,
    uv: [f64; 2],
) -> [f64; 2] {
    let ([cx, cy], m) = centre_and_m(view, w, h, degrees_per_unit);
    let [a, b, c, d, ..] = rotation(turn_deg(view));
    let (du, dv) = (uv[0] - w / 2.0, uv[1] - h / 2.0);
    // Rθ is orthogonal: its inverse is its transpose.
    let (dx, dy) = (a * du + b * dv, c * du + d * dv);
    [cx + dx * m, cy - dy * m]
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

/// The box `w` × `h` more than 0 and at most [`MAX_ART_EXTENT_PT`]; the
/// view's centre finite and within ±[`MAX_FRAME_CENTER`]; its scale
/// denominator [`MIN_FRAME_SCALE`] to [`MAX_FRAME_SCALE`]; a fit extent
/// finite, within ±[`MAX_FRAME_CENTER`], with min < max on both axes and a
/// finite `m` in the box; a CRS definition not empty; its rotation finite
/// (any angle, used modulo 360, #895). This is structure only: the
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
    let mut sources = std::collections::HashSet::new();
    if view.extent_indicators.len() > 16
        || view
            .extent_indicators
            .iter()
            .any(|i| !(0.05..=24.0).contains(&i.style.width_pt) || !sources.insert(i.of))
    {
        return Err(ArtError::new(
            ArtField::LinkedFrame,
            "Use up to 16 different source frames, with line widths from 0.05 to 24 pt.",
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

/// A frame's transform is rigid, a rotation and a translation (ADR 0015:
/// a resize changes `w` and `h`, never a scale): `a = d`, `b = −c` and
/// `a² + b² = 1`, each within 1e-9. Turning the box turns its map with it
/// (#895); a scale, a reflection or a shear is refused.
pub(super) fn validate_transform(t: &[f64; 6]) -> Result<(), ArtError> {
    let [a, b, c, d, _, _] = *t;
    let rigid =
        (a - d).abs() <= 1e-9 && (b + c).abs() <= 1e-9 && (a * a + b * b - 1.0).abs() <= 1e-9;
    if rigid {
        return Ok(());
    }
    Err(ArtError::new(
        ArtField::Transform,
        format!(
            "a map frame's transform may move and turn it but must not scale, reflect or shear \
             it (ADR 0015); resize the frame instead (its transform's linear part is {a}, {b}, \
             {c}, {d})"
        ),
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
    fn bad_frames_are_refused_with_their_field_and_turned_frames_are_valid() {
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
        // #895: a turned frame, by its view (any finite angle, kept as
        // given) or by a rigid rotation of its box, is valid.
        for deg in [30.0, -30.0, 90.0, 360.0, 390.0, 1e6] {
            let turned = frame(
                10.0,
                10.0,
                FrameView {
                    rotation_deg: deg,
                    ..view(1e4)
                },
            );
            turned.validate().unwrap();
        }
        let mut boxed = frame(10.0, 10.0, view(1e4));
        boxed.transform = crate::art::transform::rotation(30.0);
        (boxed.transform[4], boxed.transform[5]) = (5.0, 5.0);
        boxed.validate().unwrap();
        // A scale, a reflection or a shear is not a rotation: refused at
        // the transform, out of range, never unavailable.
        for linear in [
            [2.0, 0.0, 0.0, 1.0],
            [-1.0, 0.0, 0.0, 1.0],
            [1.0, 0.0, 0.5, 1.0],
            {
                let [a, b, c, d, ..] = crate::art::transform::rotation(30.0);
                [a * 1.01, b * 1.01, c * 1.01, d * 1.01]
            },
        ] {
            let mut bad = frame(10.0, 10.0, view(1e4));
            bad.transform[..4].copy_from_slice(&linear);
            let error = refused(bad);
            assert_eq!(
                (error.field, error.unavailable_until),
                (ArtField::Transform, None),
                "{error}"
            );
            assert!(error.message.contains("must not scale"), "{error}");
        }
        let mut moved = frame(10.0, 10.0, view(1e4));
        moved.transform = [1.0, 0.0, 0.0, 1.0, 40.0, -3.0];
        moved.validate().unwrap();
        assert_eq!(moved.page_bounds(), [40.0, -3.0, 50.0, 7.0]);
    }

    /// ADR0015-E6: E2's anchor in a frame turned 30° is at frame-local
    /// (249.852, 93.821); the inverse takes it back to the anchor, and an
    /// unturned view gives E2's (228.582, 42.795).
    #[test]
    fn adr0015_e6_the_turned_frame_view_places_the_anchor() {
        let anchor = [652_049.037 + 745.962, 5_207_105.327 + 575.073];
        let turned = FrameView {
            rotation_deg: 30.0,
            ..view(25_000.0)
        };
        let [u, v] = to_local(&turned, 288.0, 216.0, None, anchor);
        assert!(
            (u - 249.852).abs() < 1e-3 && (v - 93.821).abs() < 1e-3,
            "{u}, {v}"
        );
        let [x, y] = from_local(&turned, 288.0, 216.0, None, [u, v]);
        assert!((x - anchor[0]).abs() < 1e-6 && (y - anchor[1]).abs() < 1e-6);
        let [u, v] = to_local(&view(25_000.0), 288.0, 216.0, None, anchor);
        assert!(
            (u - 228.582).abs() < 1e-3 && (v - 42.795).abs() < 1e-3,
            "{u}, {v}"
        );
        // 390° is 30°, exactly.
        let again = FrameView {
            rotation_deg: 390.0,
            ..turned.clone()
        };
        assert_eq!(turn_deg(&again), 30.0);
        assert_eq!(
            to_local(&again, 288.0, 216.0, None, anchor),
            to_local(&turned, 288.0, 216.0, None, anchor)
        );
        assert_eq!(
            turn_deg(&FrameView {
                rotation_deg: -30.0,
                ..turned.clone()
            }),
            330.0
        );
        assert_eq!(
            turn_deg(&FrameView {
                rotation_deg: -1e-300,
                ..turned
            }),
            0.0
        );
        // The box's centre is the view's centre whatever the angle.
        for deg in [0.0, 30.0, 90.0, 217.5] {
            let v = FrameView {
                rotation_deg: deg,
                ..view(25_000.0)
            };
            let c = from_local(&v, 288.0, 216.0, None, [144.0, 108.0]);
            assert!((c[0] - 652_049.037).abs() < 1e-6 && (c[1] - 5_207_105.327).abs() < 1e-6);
        }
    }

    /// #895: unturned, the extent is bit for bit what it was (`w/2 × m`
    /// about the centre); turned, it is the bounding box of the box's four
    /// corners in the frame CRS, the turned map's query window.
    #[test]
    fn a_turned_extent_bounds_the_turned_box_and_zero_is_unchanged() {
        let ([cx, cy], m) = centre_and_m(&view(25_000.0), 288.4, 216.3, None);
        let (hw, hh) = (288.4 / 2.0 * m, 216.3 / 2.0 * m);
        assert_eq!(
            extent(&view(25_000.0), 288.4, 216.3, None),
            [cx - hw, cy - hh, cx + hw, cy + hh]
        );
        for deg in [30.0, 90.0, 390.0, -45.0] {
            let v = FrameView {
                rotation_deg: deg,
                ..view(25_000.0)
            };
            let [x0, y0, x1, y1] = extent(&v, 288.0, 216.0, None);
            let corners = [[0.0, 0.0], [288.0, 0.0], [288.0, 216.0], [0.0, 216.0]]
                .map(|uv| from_local(&v, 288.0, 216.0, None, uv));
            let lo = |i: usize| corners.iter().map(|p| p[i]).fold(f64::INFINITY, f64::min);
            let hi = |i: usize| {
                corners
                    .iter()
                    .map(|p| p[i])
                    .fold(f64::NEG_INFINITY, f64::max)
            };
            for (got, want) in [(x0, lo(0)), (y0, lo(1)), (x1, hi(0)), (y1, hi(1))] {
                assert!((got - want).abs() < 1e-6, "{deg}°: {got} vs {want}");
            }
        }
        // A quarter turn swaps the sides exactly.
        let quarter = FrameView {
            rotation_deg: 90.0,
            ..view(25_000.0)
        };
        let [x0, y0, x1, y1] = extent(&quarter, 288.0, 216.0, None);
        assert!(((x1 - x0) / m - 216.0).abs() < 1e-9 && ((y1 - y0) / m - 288.0).abs() < 1e-9);
    }

    /// #895: a turned fit keeps #850's rule, widen, never crop: every
    /// corner of the fitted extent lies inside the box, one of them on its
    /// edge.
    #[test]
    fn a_turned_fit_keeps_the_whole_extent_in_the_box() {
        let fit = [1000.0, 2000.0, 5000.0, 4000.0];
        for deg in [0.0, 30.0, 90.0, 135.0] {
            let v = FrameView {
                fit_extent: Some(fit),
                rotation_deg: deg,
                ..view(25_000.0)
            };
            let (w, h) = (200.0, 150.0);
            let local: Vec<[f64; 2]> = [
                [fit[0], fit[1]],
                [fit[2], fit[1]],
                [fit[2], fit[3]],
                [fit[0], fit[3]],
            ]
            .into_iter()
            .map(|p| to_local(&v, w, h, None, p))
            .collect();
            let eps = 1e-9;
            assert!(
                local
                    .iter()
                    .all(|[u, v]| (-eps..=w + eps).contains(u) && (-eps..=h + eps).contains(v)),
                "{deg}°: {local:?}"
            );
            let touches = local.iter().any(|[u, v]| {
                u.abs() < 1e-6 || (u - w).abs() < 1e-6 || v.abs() < 1e-6 || (v - h).abs() < 1e-6
            });
            assert!(touches, "{deg}°: {local:?}");
        }
        // Unturned, the fit's m is the old max(ew / w, eh / h), bit for bit.
        let v = FrameView {
            fit_extent: Some(fit),
            ..view(1.0)
        };
        assert_eq!(
            resolved_units_per_point(&v, 200.0, 150.0, None),
            (4000.0 / 200.0f64).max(2000.0 / 150.0)
        );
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
