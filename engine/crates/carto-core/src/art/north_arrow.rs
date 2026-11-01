//! Frame-linked north arrows (#865, parent #377): an arrow that points to
//! true or grid north of the map frame it is linked to.
//!
//! # Model
//!
//! A north arrow stores only what the cartographer chose: the frame it
//! points for (`frame`, an [`ArtId`] on the same page), whether it shows
//! true or grid north ([`NorthMode`]), where on the map north is taken
//! ([`NorthReference`]: the frame's resolved centre, or a geo-anchored
//! point), its style, its size and the font of its "N". The direction it
//! points, the meridian convergence and the reference's place are derived
//! from the linked frame each time it is drawn, never stored, so a change
//! to the frame's centre, CRS or rotation changes the arrow and nothing
//! else does. Magnetic north is not offered.
//!
//! A point reference is an ADR 0015 geo-anchor `{crs, x, y}` in the CRS it
//! was placed in: a change of the frame's CRS reprojects it when the arrow
//! is drawn and never rewrites it.
//!
//! # Rotation
//!
//! All angles are degrees clockwise from page up (ADR 0015 §Rotation, E12).
//! Grid north on the page is the frame node's rotation plus its
//! `view.rotation_deg`; the convergence γ of the frame CRS at the reference
//! is positive when grid north lies east of true north, and true north on
//! the page is grid north − γ. The arrow is drawn turned by the page angle
//! of the north it shows minus the rotation of its own transform on the
//! page, so turning the arrow's box never changes where it points. Measuring
//! γ needs PROJ and a geodesic, which this crate does not have:
//! `carto_render::page::north_arrow` measures and draws it, and
//! `carto_session` reports what it measured.
//!
//! # Geometry
//!
//! The node's box is the square `(0, 0)–(size_pt, size_pt)` in its own
//! space (page points, y down). The arrow turns about the box's centre; in
//! its unturned frame (origin at the centre, y down, `s` the size and `f`
//! the label font's size) the tip is at `y = −s/2 + 0.9 f`, the tail's
//! corners at `(±0.2 s, 0.45 s)` and the notch between them at three
//! quarters of the way from tip to tail, so the needle stays inside the
//! square however it is turned; the "N" is centred on the axis with its
//! baseline `0.15 f` above the tip and turns with it. A label at most half
//! the size keeps the needle at least half the size long. [`geometry`]
//! gives these numbers.
//!
//! A north arrow's transform is rigid, as a scale bar's: it may be moved and
//! turned, never scaled or reflected. Resize it by its `size_pt`.
//!
//! # JSON
//!
//! ```json
//! {"type": "north_arrow", "frame": "6f1c…", "mode": "true",
//!  "reference": "frame_centre", "style": "arrow", "size_pt": 42.519685,
//!  "font": {"family": "Helvetica", "size_pt": 10.0}}
//! ```
//!
//! `mode`, `reference` and `style` are `true`, `frame_centre` and `arrow`
//! when absent. A point reference is
//! `{"point": {"crs": {"kind": "epsg", "code": 4326}, "x": 11.0, "y": 47.0}}`.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use super::frame::MAX_FRAME_CENTER;
use super::{ArtError, ArtField, FontSpec, MAX_ART_EXTENT_PT};
use crate::geo::Crs;

/// A new north arrow's size when none is given: 15 mm.
pub const DEFAULT_NORTH_ARROW_SIZE_PT: f64 = 15.0 * super::PT_PER_MM;
/// A new north arrow's label font family when none is given.
pub const DEFAULT_NORTH_ARROW_FONT: &str = "Helvetica";
/// A new north arrow's label size when none is given, in points.
pub const DEFAULT_NORTH_ARROW_FONT_SIZE_PT: f64 = 10.0;
/// The largest label size as a share of the arrow's size.
pub const MAX_LABEL_SHARE: f64 = 0.5;

/// Which north an arrow shows: true north (the meridian through its
/// reference) or grid north (the frame CRS's y axis). Never magnetic.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum NorthMode {
    #[default]
    True,
    Grid,
}

impl NorthMode {
    pub const ALL: [NorthMode; 2] = [NorthMode::True, NorthMode::Grid];

    pub const fn name(self) -> &'static str {
        match self {
            NorthMode::True => "true",
            NorthMode::Grid => "grid",
        }
    }
}

impl fmt::Display for NorthMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl FromStr for NorthMode {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let s = s.trim().to_ascii_lowercase();
        NorthMode::ALL
            .into_iter()
            .find(|m| m.name() == s)
            .ok_or_else(|| {
                format!("unknown north {s:?}; one of true, grid (magnetic is not offered)")
            })
    }
}

/// How a north arrow is drawn: a needle filled with its ink, or a needle
/// split down its axis, one half in its ink and the other white, outlined
/// in its ink.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum NorthArrowStyle {
    #[default]
    Arrow,
    Split,
}

impl NorthArrowStyle {
    pub const ALL: [NorthArrowStyle; 2] = [NorthArrowStyle::Arrow, NorthArrowStyle::Split];

    pub const fn name(self) -> &'static str {
        match self {
            NorthArrowStyle::Arrow => "arrow",
            NorthArrowStyle::Split => "split",
        }
    }
}

impl fmt::Display for NorthArrowStyle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl FromStr for NorthArrowStyle {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let s = s.trim().to_ascii_lowercase();
        NorthArrowStyle::ALL
            .into_iter()
            .find(|m| m.name() == s)
            .ok_or_else(|| format!("unknown north arrow style {s:?}; one of arrow, split"))
    }
}

/// A place on the map in the CRS it was given in: an ADR 0015 geo-anchor
/// without an offset. `x` is easting or longitude.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GeoPoint {
    pub crs: Crs,
    pub x: f64,
    pub y: f64,
}

/// Where a north arrow takes north: the linked frame's resolved centre
/// (`carto_core::art::frame::resolve`), or a geo-anchored point.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum NorthReference {
    #[default]
    FrameCentre,
    Point(GeoPoint),
}

/// Where a north arrow's parts are, in its turned frame (origin at the
/// box's centre, y down), from its size `s` and its label size `f` (see the
/// module documentation), in points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NorthArrowGeometry {
    /// The box's centre in the node's own space, `(s/2, s/2)`: what the
    /// arrow turns about.
    pub centre: [f64; 2],
    /// The tip's y: `−s/2 + 0.9 f`.
    pub tip: f64,
    /// The tail corners' y: `0.45 s`.
    pub tail: f64,
    /// The notch's y, between the tail corners.
    pub notch: f64,
    /// Half the width at the tail: `0.2 s`.
    pub half_width: f64,
    /// The "N"'s baseline: `0.15 f` above the tip.
    pub label_baseline: f64,
    /// The width of a split arrow's outline: `0.015 s`.
    pub line_width: f64,
}

/// [`NorthArrowGeometry`] of an arrow `size_pt` big labelled in `font`.
pub fn geometry(size_pt: f64, font: &FontSpec) -> NorthArrowGeometry {
    let (s, f) = (size_pt, font.size_pt);
    let tip = -s / 2.0 + 0.9 * f;
    let tail = 0.45 * s;
    NorthArrowGeometry {
        centre: [s / 2.0, s / 2.0],
        tip,
        tail,
        notch: tip + 0.75 * (tail - tip),
        half_width: 0.2 * s,
        label_baseline: tip - 0.15 * f,
        line_width: 0.015 * s,
    }
}

/// A size more than 0 and at most [`MAX_ART_EXTENT_PT`]; a valid label font
/// (as a text's, `ArtField::Font*`) at most [`MAX_LABEL_SHARE`] of the
/// size; a point reference finite and within ±1e12. The link itself (a map
/// frame on the same page) is checked by `carto_session`, which sees the
/// page; whether the reference has a place on the globe takes PROJ.
pub(super) fn validate(
    size_pt: f64,
    font: &FontSpec,
    reference: &NorthReference,
) -> Result<(), ArtError> {
    if !(size_pt.is_finite() && size_pt > 0.0 && size_pt <= MAX_ART_EXTENT_PT) {
        return Err(ArtError::new(
            ArtField::ArrowSizePt,
            format!(
                "a north arrow's size must be more than 0 and at most {MAX_ART_EXTENT_PT} pt, \
                 not {size_pt}"
            ),
        ));
    }
    super::text::validate("N", font, 0.0, [0.0, 0.0])?;
    if font.size_pt > MAX_LABEL_SHARE * size_pt {
        return Err(ArtError::new(
            ArtField::FontSizePt,
            format!(
                "a north arrow's label is at most half its size ({} pt), not {} pt",
                MAX_LABEL_SHARE * size_pt,
                font.size_pt
            ),
        ));
    }
    if let NorthReference::Point(p) = reference {
        let inside = |v: f64| v.is_finite() && v.abs() <= MAX_FRAME_CENTER;
        if !(inside(p.x) && inside(p.y)) {
            return Err(ArtError::new(
                ArtField::NorthReference,
                format!(
                    "a north arrow's reference point must be finite and within \
                     ±{MAX_FRAME_CENTER}, not {}, {}",
                    p.x, p.y
                ),
            ));
        }
    }
    Ok(())
}

/// The square `(0, 0)–(size_pt, size_pt)` the arrow turns in.
pub(super) fn bounds(size_pt: f64) -> [f64; 4] {
    [0.0, 0.0, size_pt, size_pt]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::art::{Appearance, ArtId, ArtKind, ArtNode, Paint};
    use crate::style::Color;

    fn arrow(frame: ArtId) -> ArtKind {
        ArtKind::NorthArrow {
            frame,
            mode: NorthMode::True,
            reference: NorthReference::FrameCentre,
            style: NorthArrowStyle::Arrow,
            size_pt: 40.0,
            font: FontSpec::new("Helvetica", 10.0),
        }
    }

    #[test]
    fn a_north_arrow_round_trips_as_documented_json_and_defaults_its_options() {
        let frame = ArtId::new();
        let json = serde_json::to_value(arrow(frame)).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"type": "north_arrow", "frame": frame.to_string(),
                "mode": "true", "reference": "frame_centre", "style": "arrow",
                "size_pt": 40.0, "font": {"family": "Helvetica", "size_pt": 10.0,
                    "weight": 400, "italic": false}})
        );
        let back: ArtKind = serde_json::from_value(json).unwrap();
        assert_eq!(back, arrow(frame));
        let short: ArtKind = serde_json::from_value(serde_json::json!({"type": "north_arrow",
            "frame": frame.to_string(), "size_pt": 40,
            "font": {"family": "Helvetica", "size_pt": 10}}))
        .unwrap();
        assert_eq!(short, arrow(frame));
        assert_eq!(short.linked_frame(), Some(frame));
        assert_eq!(short.kind_name(), "north_arrow");
        assert_eq!(short.noun(), "north arrow");
        // A point reference is a geo-anchor in its own CRS.
        let pointed: ArtKind = serde_json::from_value(serde_json::json!({"type": "north_arrow",
            "frame": frame.to_string(), "mode": "grid", "style": "split", "size_pt": 40,
            "reference": {"point": {"crs": {"kind": "epsg", "code": 4326}, "x": 11, "y": 47}},
            "font": {"family": "Helvetica", "size_pt": 10}}))
        .unwrap();
        let ArtKind::NorthArrow {
            mode,
            reference,
            style,
            ..
        } = &pointed
        else {
            panic!()
        };
        assert_eq!((*mode, *style), (NorthMode::Grid, NorthArrowStyle::Split));
        assert_eq!(
            *reference,
            NorthReference::Point(GeoPoint {
                crs: Crs::WGS84,
                x: 11.0,
                y: 47.0
            })
        );
        // An unknown field, or magnetic north, is refused, not dropped.
        for bad in [
            serde_json::json!({"type": "north_arrow", "frame": frame.to_string(),
                "size_pt": 40, "font": {"family": "H", "size_pt": 8}, "declination": 3}),
            serde_json::json!({"type": "north_arrow", "frame": frame.to_string(),
                "mode": "magnetic", "size_pt": 40, "font": {"family": "H", "size_pt": 8}}),
        ] {
            assert!(serde_json::from_value::<ArtKind>(bad).is_err());
        }
        assert_eq!("Grid".parse::<NorthMode>(), Ok(NorthMode::Grid));
        assert!(
            "magnetic"
                .parse::<NorthMode>()
                .unwrap_err()
                .contains("magnetic is not offered")
        );
        assert_eq!(
            " split".parse::<NorthArrowStyle>(),
            Ok(NorthArrowStyle::Split)
        );
        assert!("compass".parse::<NorthArrowStyle>().is_err());
    }

    #[test]
    fn values_are_bounded_the_transform_is_rigid_and_the_arrow_needs_a_fill() {
        let mut node = ArtNode::new("North", arrow(ArtId::new()));
        node.appearance = Appearance::fill(Paint::solid(Color::BLACK));
        node.transform = [1.0, 0.0, 0.0, 1.0, 100.0, 200.0];
        node.validate().unwrap();
        assert_eq!(node.local_bounds(), [0.0, 0.0, 40.0, 40.0]);
        assert_eq!(node.page_bounds(), [100.0, 200.0, 140.0, 240.0]);
        let (c, s) = (30f64.to_radians().cos(), 30f64.to_radians().sin());
        node.transform = [c, s, -s, c, 100.0, 200.0];
        node.validate().unwrap();
        for t in [
            [2.0, 0.0, 0.0, 2.0, 0.0, 0.0],
            [-1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        ] {
            node.transform = t;
            let e = node.validate().unwrap_err();
            assert_eq!(e.field, ArtField::Transform);
            assert!(e.message.contains("north arrow") && e.message.contains("size_pt"));
        }
        node.transform = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
        let error = |edit: &dyn Fn(&mut ArtKind)| {
            let mut n = node.clone();
            edit(&mut n.kind);
            n.validate().unwrap_err().field
        };
        let size = |v: f64| {
            move |k: &mut ArtKind| {
                if let ArtKind::NorthArrow { size_pt, .. } = k {
                    *size_pt = v;
                }
            }
        };
        assert_eq!(error(&size(0.0)), ArtField::ArrowSizePt);
        assert_eq!(error(&size(f64::NAN)), ArtField::ArrowSizePt);
        assert_eq!(error(&size(MAX_ART_EXTENT_PT * 2.0)), ArtField::ArrowSizePt);
        // A label more than half the size leaves no needle.
        assert_eq!(error(&size(15.0)), ArtField::FontSizePt);
        assert_eq!(
            error(&|k| if let ArtKind::NorthArrow { font, .. } = k {
                font.family = " ".into();
            }),
            ArtField::FontFamily
        );
        assert_eq!(
            error(&|k| if let ArtKind::NorthArrow { reference, .. } = k {
                *reference = NorthReference::Point(GeoPoint {
                    crs: Crs::WGS84,
                    x: f64::INFINITY,
                    y: 0.0,
                });
            }),
            ArtField::NorthReference
        );
        let mut stroked = node.clone();
        stroked.appearance = node
            .appearance
            .clone()
            .with_stroke(Some(crate::art::Stroke::solid(Color::BLACK, 1.0)));
        let e = stroked.validate().unwrap_err();
        assert_eq!(e.field, ArtField::SlotKind);
        assert!(e.message.contains("north arrow"), "{}", e.message);
        // Its items take the measurement, which the page compiler draws.
        assert!(node.kind.to_items(&node.appearance).is_empty());
    }

    /// The needle stays inside the square however it is turned: every
    /// corner of it is within the inscribed circle.
    #[test]
    fn the_needle_stays_inside_its_box() {
        let g = geometry(40.0, &FontSpec::new("Helvetica", 20.0));
        assert_eq!(g.centre, [20.0, 20.0]);
        assert!(g.tip > -20.0 && g.label_baseline < g.tip);
        assert!(g.tip < g.notch && g.notch < g.tail);
        for [x, y] in [
            [0.0, g.tip],
            [g.half_width, g.tail],
            [-g.half_width, g.tail],
            [0.0, g.notch],
        ] {
            assert!(x.hypot(y) <= 20.0, "{x}, {y}");
        }
        // At the largest label the needle is still half the size long.
        assert!(g.tail - g.tip >= 0.5 * 40.0);
    }
}
