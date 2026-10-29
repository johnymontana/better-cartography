//! The map-frame kind (#844): a `w` × `h` point box on the page that shows
//! the project's layers at its own centre and scale, without touching the
//! project's map view.
//!
//! A frame's map is in the frame CRS, which is the project CRS until #850
//! adds a CRS of its own, and is placed in the box by ADR 0015's frame view
//! equation: a frame-CRS point (X, Y) is at frame-local
//! `[u, v] = [w/2, h/2] + [(X − Cx)/m, −(Y − Cy)/m]`, where `m` is
//! [`units_per_point`] (`S × 0.0254 / 72` CRS units per point, for a
//! geographic CRS divided by `degrees_per_unit × 111 320`). The scene is
//! built for that box at its physical size (`carto_render::page`), so its
//! strokes, symbols and labels keep their point sizes at any output DPI.
//!
//! Turning a frame is #895's: a non-zero `view.rotation_deg`, and a frame
//! node whose transform turns, scales or reflects its box (ADR 0015 makes a
//! frame's transform rigid; turning it is a rotation of the map), are
//! refused as unavailable, naming #895.

use serde::{Deserialize, Serialize};

use super::{Appearance, ArtError, ArtField, MAX_ART_EXTENT_PT};
use crate::display_list::Item;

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
/// nominal scale (ADR 0015: in CRS units, not true ground scale) and the
/// map's rotation inside the box, which must be 0 until #895.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FrameView {
    /// `[x, y]` in the frame CRS (x easting or longitude), its units.
    pub center: [f64; 2],
    /// The N of 1 : N, [`MIN_FRAME_SCALE`] to [`MAX_FRAME_SCALE`].
    pub scale_denominator: f64,
    /// Degrees clockwise; only 0 until #895.
    #[serde(default)]
    pub rotation_deg: f64,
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

/// `[min_x, min_y, max_x, max_y]` in the frame CRS of what a `w` × `h` point
/// box shows of `view` (unrotated): `w × m` by `h × m` about the centre.
pub fn extent(view: &FrameView, w: f64, h: f64, degrees_per_unit: Option<f64>) -> [f64; 4] {
    let m = units_per_point(view.scale_denominator, degrees_per_unit);
    let [cx, cy] = view.center;
    let (hw, hh) = (w / 2.0 * m, h / 2.0 * m);
    [cx - hw, cy - hh, cx + hw, cy + hh]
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
/// denominator [`MIN_FRAME_SCALE`] to [`MAX_FRAME_SCALE`]; its rotation 0
/// (anything else is unavailable until #895).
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
    Ok(())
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

/// The frame's fill alone: what the map draws over.
pub fn background_items(w: f64, h: f64, appearance: &Appearance) -> Vec<Item> {
    let fill_only = Appearance::none().with_fill(appearance.fill_paint().cloned());
    super::rect::to_items(w, h, 0.0, &fill_only)
}

/// The frame's stroke alone: its neatline, over the map and not clipped
/// with it.
pub fn neatline_items(w: f64, h: f64, appearance: &Appearance) -> Vec<Item> {
    let stroke_only = Appearance::none().with_stroke(appearance.stroke().cloned());
    super::rect::to_items(w, h, 0.0, &stroke_only)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::art::{ArtKind, ArtNode, Paint, Stroke};
    use crate::style::Color;

    fn view(scale: f64) -> FrameView {
        FrameView {
            center: [652_049.037, 5_207_105.327],
            scale_denominator: scale,
            rotation_deg: 0.0,
        }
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
        let mut extra = json.clone();
        extra["view"]["crs"] = "EPSG:3035".into();
        assert!(serde_json::from_value::<ArtKind>(extra).is_err(), "#850's");
        node.validate().unwrap();
        assert_eq!(node.local_bounds(), [0.0, 0.0, 288.0, 216.0]);
        assert_eq!(node.kind.kind_name(), "frame");
        assert_eq!(node.kind.noun(), "map frame");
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
