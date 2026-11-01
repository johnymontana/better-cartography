//! Frame-linked map furniture (#853, parent #377): a scale bar that reads
//! its length from the map frame it is linked to.
//!
//! # Model
//!
//! A scale bar stores only what the cartographer chose: the frame it
//! measures (`frame`, an [`ArtId`] on the same page), the units (metric or
//! imperial), how many segments, the longest it may be on the page
//! (`length_hint_pt`), its style (alternating blocks or ticks) and its
//! label font, and whether it states where it measures. Its ground length,
//! its length on the page, its labels and its note are derived from the
//! linked frame each time it is drawn, never stored, so a change to the
//! frame's scale, centre or CRS (#844, #850) changes the bar and nothing
//! else does.
//!
//! The bar is the largest "nice" ground length, 1, 2 or 5 × 10ⁿ in the
//! bar's unit ([`nice_length`]), whose page length is at most
//! `length_hint_pt`: the hint is a maximum. Measuring needs PROJ and a
//! geodesic, which this crate does not have: `carto_render::page::scale_bar`
//! measures at the frame's resolved centre (geodesic for a geographic frame
//! CRS, projected with the scale factor k otherwise) and draws it, and
//! `carto_session` reports what it measured.
//!
//! # Geometry
//!
//! In the node's own space (page points, y down, ADR 0015) the bar starts
//! at `x = 0`: the labels' baseline is at `y = f` (`f` the label font's
//! size), the bar spans `y = 1.3 f` to `1.8 f`, and the note, at 0.8 `f`,
//! sits below it; the outline and ticks are `0.06 f` wide. Everything is
//! drawn in the node's fill (none, nothing drawn, as text); a stroke is
//! refused. [`geometry`] gives these numbers. The node's box, which hit
//! tests, selection and its record's bounds use, is the one this crate
//! knows without measuring: `(0, 0)–(length_hint_pt, height)`
//! ([`ArtKind::local_bounds`](super::ArtKind::local_bounds)), the longest
//! the bar can be. Its measured length is `page.scale_bar.get`'s.
//!
//! A scale bar's transform is rigid: it may be moved and turned, never
//! scaled or reflected, since a scaled bar would no longer measure what its
//! labels say. It is resized by its `length_hint_pt`.
//!
//! # JSON
//!
//! ```json
//! {"type": "scale_bar", "frame": "6f1c…", "units": "metric", "segments": 4,
//!  "length_hint_pt": 113.385826771653, "style": "alternating",
//!  "label_format": {"font": {"family": "Helvetica", "size_pt": 8.0}, "show_note": true}}
//! ```
//!
//! `units`, `segments`, `style` and `show_note` are `metric`, 4,
//! `alternating` and `true` when absent.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use super::{Appearance, ArtError, ArtField, FontSpec, MAX_ART_EXTENT_PT};
use crate::display_list::BlendMode;

/// The most segments a scale bar is divided into.
pub const MAX_SCALE_BAR_SEGMENTS: u8 = 10;
/// A new scale bar's segments when none are given.
pub const DEFAULT_SCALE_BAR_SEGMENTS: u8 = 4;
/// A new scale bar's length hint when none is given: 50 mm.
pub const DEFAULT_SCALE_BAR_LENGTH_PT: f64 = 50.0 * super::PT_PER_MM;
/// A new scale bar's label font family when none is given.
pub const DEFAULT_SCALE_BAR_FONT: &str = "Helvetica";
/// A new scale bar's label size when none is given, in points.
pub const DEFAULT_SCALE_BAR_FONT_SIZE_PT: f64 = 8.0;
/// How far above a nice length a measured maximum may fall short of it and
/// still take it: the rounding error of the measurement, not a tolerance a
/// user sees.
const NICE_EPSILON: f64 = 1e-9;

const fn yes() -> bool {
    true
}

/// The units a scale bar reads in: metres and kilometres, or feet and
/// miles.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ScaleUnits {
    #[default]
    Metric,
    Imperial,
}

impl ScaleUnits {
    pub const ALL: [ScaleUnits; 2] = [ScaleUnits::Metric, ScaleUnits::Imperial];

    pub const fn name(self) -> &'static str {
        match self {
            ScaleUnits::Metric => "metric",
            ScaleUnits::Imperial => "imperial",
        }
    }

    /// The small and the large unit, each as (label, metres): `m` and `km`,
    /// or `ft` and `mi` (international feet).
    pub const fn units(self) -> [(&'static str, f64); 2] {
        match self {
            ScaleUnits::Metric => [("m", 1.0), ("km", 1000.0)],
            ScaleUnits::Imperial => [("ft", 0.3048), ("mi", 1609.344)],
        }
    }
}

impl fmt::Display for ScaleUnits {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl FromStr for ScaleUnits {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let s = s.trim().to_ascii_lowercase();
        ScaleUnits::ALL
            .into_iter()
            .find(|u| u.name() == s)
            .ok_or_else(|| format!("unknown units {s:?}; one of metric, imperial"))
    }
}

/// How a scale bar is drawn: blocks alternately filled with its ink and
/// white, or a line with a tick at each division.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ScaleBarStyle {
    #[default]
    Alternating,
    Ticks,
}

impl ScaleBarStyle {
    pub const ALL: [ScaleBarStyle; 2] = [ScaleBarStyle::Alternating, ScaleBarStyle::Ticks];

    pub const fn name(self) -> &'static str {
        match self {
            ScaleBarStyle::Alternating => "alternating",
            ScaleBarStyle::Ticks => "ticks",
        }
    }
}

impl fmt::Display for ScaleBarStyle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl FromStr for ScaleBarStyle {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let s = s.trim().to_ascii_lowercase();
        ScaleBarStyle::ALL
            .into_iter()
            .find(|u| u.name() == s)
            .ok_or_else(|| format!("unknown scale bar style {s:?}; one of alternating, ticks"))
    }
}

/// How a scale bar's labels are set: their font, and whether the note
/// saying where the bar measures is drawn under it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScaleLabelFormat {
    pub font: FontSpec,
    /// Draw "measured at frame centre" (or "scale varies; measured at
    /// centre") under the bar; `true` when absent.
    #[serde(default = "yes")]
    pub show_note: bool,
}

/// Where a scale bar's parts are in its own space, from its label font's
/// size `f` (see the module documentation), in points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScaleBarGeometry {
    /// The labels' baseline: `f`.
    pub label_baseline: f64,
    /// The bar's top edge: `1.3 f`.
    pub bar_top: f64,
    /// The bar's height: `0.5 f`.
    pub bar_height: f64,
    /// The width of the bar's outline and ticks: `0.06 f`.
    pub line_width: f64,
    /// The note's size: `0.8 f`.
    pub note_size: f64,
    /// The note's baseline, below the bar.
    pub note_baseline: f64,
    /// The bottom of what is drawn: the note's descent with the note, the
    /// bar's bottom edge without it.
    pub height: f64,
}

/// [`ScaleBarGeometry`] of a bar labelled as `format` says.
pub fn geometry(format: &ScaleLabelFormat) -> ScaleBarGeometry {
    let f = format.font.size_pt;
    let (bar_top, bar_height, note_size) = (1.3 * f, 0.5 * f, 0.8 * f);
    let note_baseline = bar_top + bar_height + 1.2 * note_size;
    let height = if format.show_note {
        note_baseline + 0.3 * note_size
    } else {
        bar_top + bar_height
    };
    ScaleBarGeometry {
        label_baseline: f,
        bar_top,
        bar_height,
        line_width: 0.06 * f,
        note_size,
        note_baseline,
        height,
    }
}

/// The largest 1, 2 or 5 × 10ⁿ at most `max` (a measured maximum within
/// rounding error of a nice length takes it); `None` when `max` is not
/// finite and positive.
pub fn nice_length(max: f64) -> Option<f64> {
    if !(max.is_finite() && max > 0.0) {
        return None;
    }
    let x = max * (1.0 + NICE_EPSILON);
    let mut exponent = x.log10().floor();
    let mut mantissa = x / 10f64.powf(exponent);
    // log10 may round across a power of ten.
    if mantissa >= 10.0 {
        exponent += 1.0;
        mantissa /= 10.0;
    } else if mantissa < 1.0 {
        exponent -= 1.0;
        mantissa *= 10.0;
    }
    let step = if mantissa >= 5.0 {
        5.0
    } else if mantissa >= 2.0 {
        2.0
    } else {
        1.0
    };
    Some(step * 10f64.powf(exponent))
}

/// Segments 1 to [`MAX_SCALE_BAR_SEGMENTS`]; a length hint more than 0
/// and at most [`MAX_ART_EXTENT_PT`]; a valid label font (as a text's,
/// `ArtField::Font*`). The link itself (a map frame on the same page) is
/// checked by `carto_session`, which sees the page.
pub(super) fn validate(
    segments: u8,
    length_hint_pt: f64,
    format: &ScaleLabelFormat,
) -> Result<(), ArtError> {
    if !(1..=MAX_SCALE_BAR_SEGMENTS).contains(&segments) {
        return Err(ArtError::new(
            ArtField::Segments,
            format!("a scale bar has 1 to {MAX_SCALE_BAR_SEGMENTS} segments, not {segments}"),
        ));
    }
    if !(length_hint_pt.is_finite() && length_hint_pt > 0.0 && length_hint_pt <= MAX_ART_EXTENT_PT)
    {
        return Err(ArtError::new(
            ArtField::LengthHintPt,
            format!(
                "a scale bar's length hint must be more than 0 and at most {MAX_ART_EXTENT_PT} \
                 pt, not {length_hint_pt}"
            ),
        ));
    }
    // The font is a text's font: one check, `text::validate`'s, with a
    // content, tracking and anchor that always pass.
    super::text::validate("0", &format.font, 0.0, [0.0, 0.0])
}

/// A scale bar is drawn in its fill (bar, ticks and labels; nothing without
/// one, as text): at most one fill slot, opaque, normal and enabled, and no
/// stroke, which nothing would draw (#866's slots). The error is at the
/// slot that asks for more.
pub(super) fn check_appearance(appearance: &Appearance) -> Result<(), ArtError> {
    check_ink("scale bar", appearance)
}

/// Frame-linked furniture (a scale bar, #853; a north arrow, #865) is
/// drawn in its fill: at most one fill slot, opaque, normal and enabled,
/// and no stroke. `noun` names the kind in the refusal.
pub(super) fn check_ink(noun: &str, appearance: &Appearance) -> Result<(), ArtError> {
    for (i, slot) in appearance.slots().iter().enumerate() {
        let refused = |field, what: &str| {
            Err(ArtError::in_slot(
                i,
                field,
                format!("a {noun} takes one fill colour, its ink, {what}"),
            ))
        };
        if !slot.kind.is_fill() {
            return refused(ArtField::SlotKind, "and no stroke");
        }
        if i > 0 {
            return refused(ArtField::SlotKind, "not several");
        }
        if slot.opacity != 1.0 {
            return refused(ArtField::SlotOpacity, "fully opaque");
        }
        if slot.blend != BlendMode::Normal {
            return refused(ArtField::SlotBlend, "with the normal blend");
        }
        if !slot.enabled {
            return refused(ArtField::SlotEnabled, "enabled");
        }
    }
    Ok(())
}

/// A scale bar's transform is a rotation and a translation: a scale or a
/// reflection would make the bar disagree with its labels. Resize it by
/// its length hint.
pub(super) fn validate_transform(t: &[f64; 6]) -> Result<(), ArtError> {
    check_rigid("scale bar", "length_hint_pt", t)
}

/// Frame-linked furniture's transform is a rotation and a translation
/// (#853, #865): `noun` names the kind and `resize` the field that resizes
/// it instead.
pub(super) fn check_rigid(noun: &str, resize: &str, t: &[f64; 6]) -> Result<(), ArtError> {
    let [a, b, c, d, _, _] = *t;
    let rigid =
        (a - d).abs() <= 1e-9 && (b + c).abs() <= 1e-9 && (a * a + b * b - 1.0).abs() <= 1e-9;
    if rigid {
        return Ok(());
    }
    Err(ArtError::new(
        ArtField::Transform,
        format!(
            "a {noun} may be moved and turned but not scaled or reflected (its transform's \
             linear part is {a}, {b}, {c}, {d}); change its {resize} to resize it"
        ),
    ))
}

/// `(0, 0)–(length_hint_pt, height)`: the longest the bar can be, without
/// its labels' overhang, which takes the shaper.
pub(super) fn bounds(length_hint_pt: f64, format: &ScaleLabelFormat) -> [f64; 4] {
    [0.0, 0.0, length_hint_pt, geometry(format).height]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::art::{ArtId, ArtKind, ArtNode, PT_PER_MM, Paint};
    use crate::style::Color;

    fn bar(frame: ArtId) -> ArtKind {
        ArtKind::ScaleBar {
            frame,
            units: ScaleUnits::Metric,
            segments: 4,
            length_hint_pt: 40.0 * PT_PER_MM,
            style: ScaleBarStyle::Alternating,
            label_format: ScaleLabelFormat {
                font: FontSpec::new("Helvetica", 8.0),
                show_note: true,
            },
        }
    }

    #[test]
    fn a_scale_bar_round_trips_as_documented_json_and_defaults_its_options() {
        let frame = ArtId::new();
        let json = serde_json::to_value(bar(frame)).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"type": "scale_bar", "frame": frame.to_string(),
                "units": "metric", "segments": 4, "length_hint_pt": 40.0 * PT_PER_MM,
                "style": "alternating",
                "label_format": {"font": {"family": "Helvetica", "size_pt": 8.0, "weight": 400,
                    "italic": false}, "show_note": true}})
        );
        let back: ArtKind = serde_json::from_value(json).unwrap();
        assert_eq!(back, bar(frame));
        let short: ArtKind = serde_json::from_value(serde_json::json!({"type": "scale_bar",
            "frame": frame.to_string(), "length_hint_pt": 40.0 * PT_PER_MM,
            "label_format": {"font": {"family": "Helvetica", "size_pt": 8}}}))
        .unwrap();
        assert_eq!(short, bar(frame));
        assert_eq!(short.linked_frame(), Some(frame));
        assert_eq!(short.kind_name(), "scale_bar");
        assert_eq!(short.noun(), "scale bar");
        // An unknown field is refused, not dropped.
        let future: Result<ArtKind, _> = serde_json::from_value(serde_json::json!({
            "type": "scale_bar", "frame": frame.to_string(), "length_hint_pt": 10,
            "label_format": {"font": {"family": "H", "size_pt": 8}}, "ground_m": 1000}));
        assert!(future.is_err());
        assert_eq!("Imperial".parse::<ScaleUnits>(), Ok(ScaleUnits::Imperial));
        assert_eq!(" ticks".parse::<ScaleBarStyle>(), Ok(ScaleBarStyle::Ticks));
        assert!(
            "nautical"
                .parse::<ScaleUnits>()
                .unwrap_err()
                .contains("metric")
        );
        assert!("checker".parse::<ScaleBarStyle>().is_err());
    }

    #[test]
    fn nice_lengths_are_one_two_or_five_times_a_power_of_ten_at_most_the_maximum() {
        for (max, nice) in [
            (1000.0, 1000.0),
            // Within rounding error of a nice length, it is taken.
            (999.999_999_999_9, 1000.0),
            (999.0, 500.0),
            (1999.0, 1000.0),
            (2000.0, 2000.0),
            (4999.0, 2000.0),
            (5000.0, 5000.0),
            (9999.0, 5000.0),
            (0.0042, 0.002),
            (1.0, 1.0),
            (3e7, 2e7),
        ] {
            let got = nice_length(max).unwrap();
            assert!((got - nice).abs() <= 1e-9 * nice, "{max}: {got}");
            assert!(got <= max * (1.0 + 1e-9), "{max}: {got}");
        }
        for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert_eq!(nice_length(bad), None);
        }
    }

    #[test]
    fn values_are_bounded_the_transform_is_rigid_and_the_bar_needs_a_fill() {
        let mut node = ArtNode::new("Scale", bar(ArtId::new()));
        node.appearance = Appearance::fill(Paint::solid(Color::BLACK));
        node.transform = [1.0, 0.0, 0.0, 1.0, 100.0, 200.0];
        node.validate().unwrap();
        let g = geometry(&ScaleLabelFormat {
            font: FontSpec::new("Helvetica", 8.0),
            show_note: true,
        });
        assert_eq!(node.local_bounds(), [0.0, 0.0, 40.0 * PT_PER_MM, g.height]);
        assert_eq!(
            node.page_bounds(),
            [100.0, 200.0, 100.0 + 40.0 * PT_PER_MM, 200.0 + g.height]
        );
        // Turned is fine; scaled or reflected is not.
        let (c, s) = (30f64.to_radians().cos(), 30f64.to_radians().sin());
        node.transform = [c, s, -s, c, 100.0, 200.0];
        node.validate().unwrap();
        for t in [
            [2.0, 0.0, 0.0, 2.0, 0.0, 0.0],
            [-1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            [1.0, 0.0, 0.5, 1.0, 0.0, 0.0],
        ] {
            node.transform = t;
            assert_eq!(node.validate().unwrap_err().field, ArtField::Transform);
        }
        node.transform = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
        let error = |kind: ArtKind| {
            let mut n = node.clone();
            n.kind = kind;
            n.validate().unwrap_err().field
        };
        let with = |edit: &dyn Fn(&mut u8, &mut f64, &mut ScaleLabelFormat)| {
            let ArtKind::ScaleBar {
                frame,
                units,
                mut segments,
                mut length_hint_pt,
                style,
                mut label_format,
            } = bar(ArtId::new())
            else {
                unreachable!()
            };
            edit(&mut segments, &mut length_hint_pt, &mut label_format);
            ArtKind::ScaleBar {
                frame,
                units,
                segments,
                length_hint_pt,
                style,
                label_format,
            }
        };
        assert_eq!(error(with(&|s, _, _| *s = 0)), ArtField::Segments);
        assert_eq!(error(with(&|s, _, _| *s = 11)), ArtField::Segments);
        assert_eq!(error(with(&|_, l, _| *l = 0.0)), ArtField::LengthHintPt);
        assert_eq!(
            error(with(&|_, l, _| *l = f64::NAN)),
            ArtField::LengthHintPt
        );
        assert_eq!(
            error(with(&|_, l, _| *l = MAX_ART_EXTENT_PT * 2.0)),
            ArtField::LengthHintPt
        );
        assert_eq!(
            error(with(&|_, _, f| f.font.size_pt = 0.0)),
            ArtField::FontSizePt
        );
        assert_eq!(
            error(with(&|_, _, f| f.font.family = " ".into())),
            ArtField::FontFamily
        );
        let mut stroked = node.clone();
        stroked.appearance = node
            .appearance
            .clone()
            .with_stroke(Some(crate::art::Stroke::solid(Color::BLACK, 1.0)));
        assert_eq!(stroked.validate().unwrap_err().field, ArtField::SlotKind);
        // Its items take the measurement, which the page compiler draws.
        assert!(node.kind.to_items(&node.appearance).is_empty());
    }

    #[test]
    fn the_geometry_follows_the_label_font_and_the_note() {
        let mut format = ScaleLabelFormat {
            font: FontSpec::new("Helvetica", 10.0),
            show_note: true,
        };
        let g = geometry(&format);
        assert_eq!(
            (g.label_baseline, g.bar_top, g.bar_height),
            (10.0, 13.0, 5.0)
        );
        assert!(g.note_baseline > g.bar_top + g.bar_height);
        assert!(g.height > g.note_baseline);
        format.show_note = false;
        assert_eq!(geometry(&format).height, 18.0);
    }
}
