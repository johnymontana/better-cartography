//! The point-text kind (#845): one line of text, or several separated by
//! explicit line breaks, set at an anchor in the node's own space (page
//! points, y down, ADR 0015).
//!
//! # Model
//!
//! `content` is the text exactly as given: any UTF-8, combining marks and
//! decomposed forms included, never normalized, trimmed or rewritten, so a
//! save, a reopen and an undo give back the same bytes. A `\n` (or `\r\n`,
//! or another Unicode hard break) starts a new line below the previous one
//! at the font's natural line spacing; point text never wraps. Tab, line
//! feed and carriage return are the only control characters it takes.
//!
//! `anchor` is the point on the first line's baseline where the text sits,
//! in the node's own space; `align` says which end of each line is there
//! (`left`, `center` or `right`, the laid-out line's ends also for
//! right-to-left text). The node's transform then places that space on the
//! page, so a translation-only transform's `e, f` plus the anchor is the
//! anchor's page position. `tracking_pt` is extra advance after each
//! character, in points (negative tightens).
//!
//! `font` names the requested family, size, weight and italic. The family
//! is stored as requested even when it is not installed: drawing then uses
//! the system's fallback face, and the page compiler records that
//! substitution as a warning (`carto_render::page`), never silently.
//! Characters the face lacks are drawn from another installed font.
//!
//! The glyphs are coloured by the node's fill; a text node has no stroke
//! yet (validation refuses one). Shaping is the label engine's
//! (`carto_render::text`): [`to_items`] emits one display-list
//! [`TextItem`](crate::display_list::TextItem) and every backend shapes it
//! the way it shapes a map label, so the canvas, PNG and SVG agree.
//!
//! # Area and path text
//!
//! Area and path text (#851) add a `frame` ([`TextFrame`]) to this kind,
//! `point` when absent, so a file with point text reads and writes
//! unchanged; `content`, `font`, `align` and `tracking_pt` keep their
//! meaning.
//!
//! - **Area** text wraps in a `w` × `h` box whose top-left corner is the
//!   anchor, inside an `inset` on every side; `valign` puts the visible
//!   lines at the top, centre or bottom of the box, and `align` each line
//!   at the inset's left, the box's centre or the inset's right. A line that
//!   does not fit in the box's height is overset: it is not drawn, and it
//!   stays in `content`. Its model bounds are the box.
//! - **Path** text sets its first baseline along the path artwork `path`
//!   (a [`Path`](super::ArtKind::Path) on the same page), the anchor of the
//!   text `offset` points along it. `align` says which end of the text is
//!   there, as SVG's `text-anchor` with `startOffset` does, so no second
//!   alignment is stored; the anchor is not used. A glyph whose middle falls
//!   off the path is overset. The path keeps its own transform; the text
//!   follows it wherever it is drawn. When the path is removed the text is
//!   kept and reported overset, never dropped silently.
//!
//! Overset is a layout result (`carto_render::art_text`); the kind stores
//! no overset state.
//!
//! # JSON
//!
//! ```json
//! {"type": "text", "content": "Larkspur Range",
//!  "font": {"family": "Georgia", "size_pt": 48.0, "weight": 400, "italic": false},
//!  "align": "left", "tracking_pt": 0.0, "anchor": [0.0, 0.0]}
//! ```
//!
//! # Styles (#867)
//!
//! A text may be set in a paragraph style and divided into style runs
//! ([`super::text_style`]): `paragraph_style`, `overrides` and `runs`,
//! with the paragraph values `leading_pt` (baseline to baseline; the
//! font's own spacing when absent), `space_before_pt` and `space_after_pt`
//! (between paragraphs, that is between the lines a hard break ends and
//! starts) and `indent_pt` (the left indent of every line). The text's
//! own fields hold its effective values. All are absent from a file that
//! uses none of them, so unstyled text reads and writes unchanged, and is
//! drawn by [`to_items`] exactly as before; styled text ([`is_styled`])
//! takes the shaper's paragraph layout (`carto_render::art_text_runs`).
//! Path text takes no runs or paragraph spacing yet: refused as
//! unavailable rather than drawn wrong.
//!
//! `align`, `tracking_pt` and `anchor` are `left`, `0` and `[0, 0]` when
//! absent, a font's `weight` and `italic` 400 and `false`. Area and path
//! text add `"frame": {"type": "area", "w": 240.0, "h": 120.0, "inset": 6.0,
//! "valign": "top"}` or `"frame": {"type": "on_path", "path": "<art id>",
//! "offset": 12.0}`; `inset`, `valign` and `offset` are `0`, `top` and `0`
//! when absent.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use super::{Appearance, ArtError, ArtField, ArtId, MAX_ART_EXTENT_PT, MAX_NAME_BYTES};
use crate::display_list::{self, Item, TextItem};
use crate::style::Color;

/// The longest text content, in bytes of UTF-8.
pub const MAX_TEXT_BYTES: usize = 65_536;
/// A font's weight when none is given: regular.
pub const DEFAULT_FONT_WEIGHT: u16 = 400;

const fn default_weight() -> u16 {
    DEFAULT_FONT_WEIGHT
}

/// The requested face and size of a text node.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FontSpec {
    /// The family as the system knows it ("Georgia", "Avenir Next"), as
    /// requested: kept when it is not installed.
    pub family: String,
    /// The em, in points: more than 0 and at most `MAX_ART_EXTENT_PT`.
    pub size_pt: f64,
    /// CSS weight, 1–1000: 400 regular, 700 bold; the nearest installed
    /// face is used.
    #[serde(default = "default_weight")]
    #[schemars(range(min = 1, max = 1000))]
    pub weight: u16,
    #[serde(default)]
    pub italic: bool,
}

impl FontSpec {
    /// `family` at `size_pt`, regular, upright.
    pub fn new(family: impl Into<String>, size_pt: f64) -> FontSpec {
        FontSpec {
            family: family.into(),
            size_pt,
            weight: DEFAULT_FONT_WEIGHT,
            italic: false,
        }
    }
}

/// Which end of each line sits at the anchor.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum TextAlign {
    #[default]
    Left,
    Center,
    Right,
}

impl TextAlign {
    pub const ALL: [TextAlign; 3] = [TextAlign::Left, TextAlign::Center, TextAlign::Right];

    /// `"left"`, `"center"` or `"right"`, as serialized.
    pub const fn name(self) -> &'static str {
        match self {
            TextAlign::Left => "left",
            TextAlign::Center => "center",
            TextAlign::Right => "right",
        }
    }

    /// The display list's alignment: the laid-out line's left end is its
    /// start.
    pub const fn to_display(self) -> display_list::TextAlign {
        match self {
            TextAlign::Left => display_list::TextAlign::Start,
            TextAlign::Center => display_list::TextAlign::Center,
            TextAlign::Right => display_list::TextAlign::End,
        }
    }
}

impl fmt::Display for TextAlign {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl FromStr for TextAlign {
    type Err = String;
    /// A name in any case; `centre` is `center`.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let s = s.trim().to_ascii_lowercase();
        let s = if s == "centre" { "center" } else { s.as_str() };
        TextAlign::ALL
            .into_iter()
            .find(|a| a.name() == s)
            .ok_or_else(|| format!("unknown alignment {s:?}; one of left, center, right"))
    }
}

/// Where the lines of an area text sit in its box.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum VAlign {
    #[default]
    Top,
    Center,
    Bottom,
}

impl VAlign {
    pub const ALL: [VAlign; 3] = [VAlign::Top, VAlign::Center, VAlign::Bottom];

    /// `"top"`, `"center"` or `"bottom"`, as serialized.
    pub const fn name(self) -> &'static str {
        match self {
            VAlign::Top => "top",
            VAlign::Center => "center",
            VAlign::Bottom => "bottom",
        }
    }
}

impl fmt::Display for VAlign {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl FromStr for VAlign {
    type Err = String;
    /// A name in any case; `centre` and `middle` are `center`.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let s = s.trim().to_ascii_lowercase();
        let s = if matches!(s.as_str(), "centre" | "middle") {
            "center"
        } else {
            s.as_str()
        };
        VAlign::ALL
            .into_iter()
            .find(|a| a.name() == s)
            .ok_or_else(|| format!("unknown vertical alignment {s:?}; one of top, center, bottom"))
    }
}

/// How a text is set (#851): at a point, wrapped in a box, or along a path
/// (see the module documentation).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum TextFrame {
    /// Point text: lines break only at explicit line breaks.
    #[default]
    Point,
    /// Area text: wrapped in a `w` × `h` box whose top-left corner is the
    /// anchor, in points of the node's own space.
    Area {
        w: f64,
        h: f64,
        /// The space between the box's edges and its lines, on every side.
        #[serde(default)]
        inset: f64,
        #[serde(default)]
        valign: VAlign,
    },
    /// Path text: along the path artwork `path` on the same page, its
    /// anchor `offset` points from the path's start.
    OnPath {
        path: ArtId,
        #[serde(default)]
        offset: f64,
    },
}

impl TextFrame {
    /// Whether this is point text, the frame a file omits.
    pub fn is_point(&self) -> bool {
        matches!(self, TextFrame::Point)
    }

    /// `"point"`, `"area"` or `"on_path"`, as serialized.
    pub const fn name(&self) -> &'static str {
        match self {
            TextFrame::Point => "point",
            TextFrame::Area { .. } => "area",
            TextFrame::OnPath { .. } => "on_path",
        }
    }
}

/// A box of `w` × `h` more than 0 and at most `MAX_ART_EXTENT_PT`, an inset
/// at least 0 that leaves room inside it, an offset finite and within
/// ±`MAX_ART_EXTENT_PT`.
pub(super) fn validate_frame(frame: &TextFrame) -> Result<(), ArtError> {
    let fail = |field, message: String| Err(ArtError::new(field, message));
    match *frame {
        TextFrame::Point => Ok(()),
        TextFrame::Area { w, h, inset, .. } => {
            for (v, field, what) in [
                (w, ArtField::TextFrameW, "width"),
                (h, ArtField::TextFrameH, "height"),
            ] {
                if !(v.is_finite() && v > 0.0 && v <= MAX_ART_EXTENT_PT) {
                    return fail(
                        field,
                        format!(
                            "a text box's {what} must be more than 0 and at most \
                             {MAX_ART_EXTENT_PT} pt, not {v}"
                        ),
                    );
                }
            }
            if !(inset.is_finite() && inset >= 0.0 && 2.0 * inset < w.min(h)) {
                return fail(
                    ArtField::TextFrameInset,
                    format!(
                        "a text box's inset must be at least 0 and less than half its width \
                         and height ({w} × {h} pt), not {inset}"
                    ),
                );
            }
            Ok(())
        }
        TextFrame::OnPath { offset, .. } => {
            if !(offset.is_finite() && offset.abs() <= MAX_ART_EXTENT_PT) {
                return fail(
                    ArtField::TextFrameOffset,
                    format!(
                        "a path text's offset must be within ±{MAX_ART_EXTENT_PT} pt, not {offset}"
                    ),
                );
            }
            Ok(())
        }
    }
}

/// Whether a stored paragraph value is its default, 0, and is left out of
/// the file (#867).
#[allow(clippy::trivially_copy_pass_by_ref)]
pub(super) fn is_zero(v: &f64) -> bool {
    *v == 0.0
}

/// Whether text `kind` needs the paragraph layout (#867): it has style runs,
/// leading, paragraph spacing or an indent. `false` for another kind.
pub fn is_styled(kind: &super::ArtKind) -> bool {
    match kind {
        super::ArtKind::Text {
            runs,
            leading_pt,
            space_before_pt,
            space_after_pt,
            indent_pt,
            ..
        } => {
            !runs.is_empty()
                || leading_pt.is_some()
                || *space_before_pt != 0.0
                || *space_after_pt != 0.0
                || *indent_pt != 0.0
        }
        _ => false,
    }
}

/// A text's styling (#867): its paragraph values in range, its overrides
/// each once, its runs valid for its content
/// ([`super::text_style::validate_runs`]), and none of it on path text,
/// which the paragraph layout does not set yet.
pub(super) fn validate_styling(kind: &super::ArtKind) -> Result<(), ArtError> {
    use super::text_style::{ParaProps, check_overrides, check_para, validate_runs};
    let super::ArtKind::Text {
        content,
        frame,
        overrides,
        runs,
        leading_pt,
        space_before_pt,
        space_after_pt,
        indent_pt,
        ..
    } = kind
    else {
        return Ok(());
    };
    check_para(&ParaProps {
        leading_pt: *leading_pt,
        align: None,
        space_before_pt: Some(*space_before_pt),
        space_after_pt: Some(*space_after_pt),
        indent_pt: Some(*indent_pt),
    })
    .map_err(|e| {
        let field = match e.prop {
            super::TextProp::LeadingPt => ArtField::LeadingPt,
            super::TextProp::SpaceBeforePt => ArtField::SpaceBeforePt,
            super::TextProp::SpaceAfterPt => ArtField::SpaceAfterPt,
            _ => ArtField::IndentPt,
        };
        ArtError::new(field, e.message)
    })?;
    check_overrides(overrides, false)?;
    validate_runs(content, runs)?;
    if matches!(frame, TextFrame::OnPath { .. }) && is_styled(kind) {
        return Err(ArtError::unavailable(
            ArtField::Runs,
            "#731",
            "path text takes no style runs, leading, paragraph spacing or indent yet: the \
             paragraph layout sets point and area text only (noted on #731)",
        ));
    }
    Ok(())
}

/// Whether `c` may be in text content: anything but a control character
/// other than tab, line feed and carriage return.
fn allowed(c: char) -> bool {
    !c.is_control() || matches!(c, '\t' | '\n' | '\r')
}

/// Content 1 to [`MAX_TEXT_BYTES`] bytes without control characters but
/// tab, line feed and carriage return; a family 1 to `MAX_NAME_BYTES` bytes
/// of printable text; a size more than 0 and at most `MAX_ART_EXTENT_PT`; a
/// weight 1 to 1000; tracking and anchor finite and within
/// ±`MAX_ART_EXTENT_PT`.
pub(super) fn validate(
    content: &str,
    font: &FontSpec,
    tracking_pt: f64,
    anchor: [f64; 2],
) -> Result<(), ArtError> {
    let fail = |field, message: String| Err(ArtError::new(field, message));
    if content.is_empty() {
        return fail(ArtField::Content, "text content must not be empty".into());
    }
    if content.len() > MAX_TEXT_BYTES {
        return fail(
            ArtField::Content,
            format!(
                "text content is {} bytes; it must be at most {MAX_TEXT_BYTES}",
                content.len()
            ),
        );
    }
    if let Some(c) = content.chars().find(|c| !allowed(*c)) {
        return fail(
            ArtField::Content,
            format!(
                "text content must not contain the control character U+{:04X}; tab, line feed \
                 and carriage return are the only ones it takes",
                u32::from(c)
            ),
        );
    }
    let family = &font.family;
    if family.trim().is_empty()
        || family.len() > MAX_NAME_BYTES
        || family.chars().any(char::is_control)
    {
        return fail(
            ArtField::FontFamily,
            format!("font family {family:?} must be 1–{MAX_NAME_BYTES} bytes of printable text"),
        );
    }
    let size = font.size_pt;
    if !(size.is_finite() && size > 0.0 && size <= MAX_ART_EXTENT_PT) {
        return fail(
            ArtField::FontSizePt,
            format!("font size must be more than 0 and at most {MAX_ART_EXTENT_PT} pt, not {size}"),
        );
    }
    if !(1..=1000).contains(&font.weight) {
        return fail(
            ArtField::FontWeight,
            format!("font weight must be 1 to 1000, not {}", font.weight),
        );
    }
    if !(tracking_pt.is_finite() && tracking_pt.abs() <= MAX_ART_EXTENT_PT) {
        return fail(
            ArtField::TrackingPt,
            format!("tracking must be within ±{MAX_ART_EXTENT_PT} pt, not {tracking_pt}"),
        );
    }
    if anchor
        .iter()
        .any(|v| !(v.is_finite() && v.abs() <= MAX_ART_EXTENT_PT))
    {
        return fail(
            ArtField::Anchor,
            format!(
                "text anchor {}, {} pt must be within ±{MAX_ART_EXTENT_PT} pt",
                anchor[0], anchor[1]
            ),
        );
    }
    Ok(())
}

/// An area text's box from its anchor; otherwise the anchor as a box.
/// Where the glyphs go takes the shaper, which lives in `carto_render`
/// (`carto_render::art_text::layout`); a session's `ArtRecord` reports that
/// shaped box.
pub(super) fn bounds(anchor: [f64; 2], frame: &TextFrame) -> [f64; 4] {
    match *frame {
        TextFrame::Area { w, h, .. } => [anchor[0], anchor[1], anchor[0] + w, anchor[1] + h],
        TextFrame::Point | TextFrame::OnPath { .. } => [anchor[0], anchor[1], anchor[0], anchor[1]],
    }
}

/// A text node's appearance: a fill colours the glyphs; a stroke is refused
/// rather than dropped, since nothing would draw it yet.
pub(super) fn check_appearance(appearance: &Appearance) -> Result<(), ArtError> {
    match appearance.stroke() {
        Some(_) => Err(ArtError::new(
            ArtField::Stroke,
            "text takes a fill colour and no stroke",
        )),
        None => Ok(()),
    }
}

/// The text as a display-list [`TextItem`] at its anchor, in the node's own
/// space, in the requested font and `color`: what every backend shapes and
/// draws as it does a label, and what `carto_render::art_text` lays out.
pub fn text_item(
    content: &str,
    font: &FontSpec,
    align: TextAlign,
    tracking_pt: f64,
    anchor: [f64; 2],
    color: Color,
) -> TextItem {
    TextItem {
        text: content.to_string(),
        origin: anchor.map(|v| v as f32),
        size: font.size_pt as f32,
        paint: color.into(),
        font: display_list::FontSpec {
            family: Some(font.family.clone()),
            weight: font.weight,
            italic: font.italic,
            ..display_list::FontSpec::default()
        },
        tracking: tracking_pt as f32,
        align: align.to_display(),
        ..TextItem::default()
    }
}

/// Point text as one [`text_item`] filled with the appearance's fill;
/// nothing when there is no fill. Area and path text need the shaper to
/// break their lines and the page to find their path, so the page compiler
/// draws them through `carto_render::art_text` and this gives nothing.
pub(super) fn to_items(
    content: &str,
    font: &FontSpec,
    align: TextAlign,
    tracking_pt: f64,
    anchor: [f64; 2],
    frame: &TextFrame,
    appearance: &Appearance,
) -> Vec<Item> {
    if !frame.is_point() {
        return Vec::new();
    }
    match appearance.fill_ir_paint() {
        // Tagged with a CMYK or spot value for PDF (#868).
        Some(paint) => vec![Item::Text(TextItem {
            paint,
            ..text_item(content, font, align, tracking_pt, anchor, Color::BLACK)
        })],
        None => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::art::{ArtKind, ArtNode, Paint, Stroke};

    fn title() -> ArtKind {
        with_content("Larkspur Range")
    }

    fn with_content(content: &str) -> ArtKind {
        ArtKind::Text {
            content: content.into(),
            font: FontSpec::new("Georgia", 48.0),
            align: TextAlign::Left,
            tracking_pt: 0.0,
            anchor: [0.0, 0.0],
            frame: TextFrame::Point,
            paragraph_style: None,
            overrides: Vec::new(),
            runs: Vec::new(),
            leading_pt: None,
            space_before_pt: 0.0,
            space_after_pt: 0.0,
            indent_pt: 0.0,
        }
    }

    #[test]
    fn point_text_round_trips_as_documented_json_and_defaults_its_options() {
        let json = serde_json::to_value(title()).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"type": "text", "content": "Larkspur Range",
                "font": {"family": "Georgia", "size_pt": 48.0, "weight": 400, "italic": false},
                "align": "left", "tracking_pt": 0.0, "anchor": [0.0, 0.0]})
        );
        let back: ArtKind = serde_json::from_value(json).unwrap();
        assert_eq!(back, title());
        let short: ArtKind = serde_json::from_str(
            r#"{"type":"text","content":"A","font":{"family":"Georgia","size_pt":9}}"#,
        )
        .unwrap();
        assert_eq!(
            short,
            ArtKind::Text {
                content: "A".into(),
                font: FontSpec::new("Georgia", 9.0),
                align: TextAlign::Left,
                tracking_pt: 0.0,
                anchor: [0.0, 0.0],
                frame: TextFrame::Point,
                paragraph_style: None,
                overrides: Vec::new(),
                runs: Vec::new(),
                leading_pt: None,
                space_before_pt: 0.0,
                space_after_pt: 0.0,
                indent_pt: 0.0,
            }
        );
        // A field this build does not know is refused, not dropped; a frame
        // is an object (#851), so a bare string is refused too.
        for refused in [
            r#"{"type":"text","content":"A","font":{"family":"G","size_pt":9},"frame":"area"}"#,
            r#"{"type":"text","content":"A","font":{"family":"G","size_pt":9},"wrap":true}"#,
            r#"{"type":"text","content":"A","font":{"family":"G","size_pt":9},
                "frame":{"type":"area","w":9,"h":9,"leading":2}}"#,
        ] {
            assert!(
                serde_json::from_str::<ArtKind>(refused).is_err(),
                "{refused}"
            );
        }
        assert_eq!("Centre".parse::<TextAlign>(), Ok(TextAlign::Center));
        assert!("justify".parse::<TextAlign>().unwrap_err().contains("left"));
    }

    #[test]
    fn content_is_kept_byte_for_byte_and_validated_for_size_and_controls() {
        // Decomposed Å, Greek with a combining psili and oxia, Japanese, an
        // explicit line break and a tab: all valid, none rewritten.
        let content = "A\u{30A}lesund\tΟ\u{313}\u{301}λυμπος\n槍ヶ岳";
        let kind = with_content(content);
        kind.validate().unwrap();
        let back: ArtKind = serde_json::from_str(&serde_json::to_string(&kind).unwrap()).unwrap();
        let ArtKind::Text { content: got, .. } = back else {
            unreachable!()
        };
        assert_eq!(got.as_bytes(), content.as_bytes());
        let error = |content: String| with_content(&content).validate().unwrap_err();
        for (content, words) in [
            (String::new(), "empty"),
            ("a\u{0}b".into(), "U+0000"),
            ("bell\u{7}".into(), "U+0007"),
            ("\u{85}".into(), "U+0085"),
            ("x".repeat(MAX_TEXT_BYTES + 1), "bytes"),
        ] {
            let e = error(content);
            assert_eq!(e.field, ArtField::Content, "{e}");
            assert!(e.message.contains(words), "{e}");
        }
        with_content(&"é".repeat(MAX_TEXT_BYTES / 2))
            .validate()
            .unwrap();
    }

    #[test]
    fn fonts_tracking_and_anchors_are_bounded_and_name_their_field() {
        let with = |edit: &dyn Fn(&mut FontSpec, &mut f64, &mut [f64; 2])| {
            let (mut font, mut tracking, mut anchor) =
                (FontSpec::new("Georgia", 48.0), 0.0, [0.0, 0.0]);
            edit(&mut font, &mut tracking, &mut anchor);
            validate("T", &font, tracking, anchor)
        };
        with(&|f, t, a| {
            f.size_pt = MAX_ART_EXTENT_PT;
            *t = -MAX_ART_EXTENT_PT;
            *a = [MAX_ART_EXTENT_PT, -MAX_ART_EXTENT_PT];
        })
        .unwrap();
        for (edit, field) in [
            (
                &(|f: &mut FontSpec, _: &mut f64, _: &mut [f64; 2]| f.family = "  ".into())
                    as &dyn Fn(&mut FontSpec, &mut f64, &mut [f64; 2]),
                ArtField::FontFamily,
            ),
            (&|f, _, _| f.family = "a\nb".into(), ArtField::FontFamily),
            (&|f, _, _| f.family = "x".repeat(257), ArtField::FontFamily),
            (&|f, _, _| f.size_pt = 0.0, ArtField::FontSizePt),
            (&|f, _, _| f.size_pt = -1.0, ArtField::FontSizePt),
            (&|f, _, _| f.size_pt = f64::NAN, ArtField::FontSizePt),
            (
                &|f, _, _| f.size_pt = MAX_ART_EXTENT_PT * 1.01,
                ArtField::FontSizePt,
            ),
            (&|f, _, _| f.weight = 0, ArtField::FontWeight),
            (&|f, _, _| f.weight = 1001, ArtField::FontWeight),
            (&|_, t, _| *t = f64::INFINITY, ArtField::TrackingPt),
            (&|_, t, _| *t = 1e300, ArtField::TrackingPt),
            (&|_, _, a| a[1] = f64::NAN, ArtField::Anchor),
            (&|_, _, a| a[0] = -1e300, ArtField::Anchor),
        ] {
            assert_eq!(with(edit).unwrap_err().field, field);
        }
        assert_eq!(ArtField::FontSizePt.name(), "font/size_pt");
    }

    #[test]
    fn text_is_one_text_item_at_its_anchor_filled_and_never_stroked() {
        let look = Appearance::fill(Paint::solid(Color::rgb(0x1a, 0x2b, 0x3c)));
        let items = to_items(
            "Larkspur\nRange",
            &FontSpec {
                weight: 700,
                italic: true,
                ..FontSpec::new("Georgia", 48.0)
            },
            TextAlign::Right,
            1.5,
            [4.0, 50.0],
            &TextFrame::Point,
            &look,
        );
        let [Item::Text(t)] = items.as_slice() else {
            panic!("{items:?}");
        };
        assert_eq!(t.text, "Larkspur\nRange");
        assert_eq!((t.origin, t.size, t.tracking), ([4.0, 50.0], 48.0, 1.5));
        assert_eq!(t.paint.color, Color::rgb(0x1a, 0x2b, 0x3c));
        assert_eq!(t.font.family.as_deref(), Some("Georgia"));
        assert_eq!((t.font.weight, t.font.italic), (700, true));
        assert_eq!(t.align, display_list::TextAlign::End);
        assert!(t.path.is_none() && t.halo.is_none() && t.feature.is_none());
        // Without a fill nothing is drawn.
        let none = to_items(
            "T",
            &FontSpec::new("Georgia", 9.0),
            TextAlign::Left,
            0.0,
            [0.0; 2],
            &TextFrame::Point,
            &Appearance::none(),
        );
        assert!(none.is_empty());
        // A stroke is refused on the node, with its field.
        let mut node = ArtNode::new("Title", title());
        node.appearance = look.with_stroke(Some(Stroke::solid(Color::BLACK, 1.0)));
        let error = node.validate().unwrap_err();
        assert_eq!(error.field, ArtField::Stroke, "{error}");
        // The node's own bounds are its anchor, through the transform.
        let mut node = ArtNode::new("Title", title());
        node.transform = [1.0, 0.0, 0.0, 1.0, 85.0, 71.0];
        assert_eq!(node.local_bounds(), [0.0, 0.0, 0.0, 0.0]);
        assert_eq!(node.page_bounds(), [85.0, 71.0, 85.0, 71.0]);
        assert_eq!(node.kind.noun(), "text");
    }

    fn framed(frame: TextFrame) -> ArtKind {
        let ArtKind::Text {
            content,
            font,
            align,
            tracking_pt,
            anchor,
            ..
        } = title()
        else {
            unreachable!()
        };
        ArtKind::Text {
            content,
            font,
            align,
            tracking_pt,
            anchor,
            frame,
            paragraph_style: None,
            overrides: Vec::new(),
            runs: Vec::new(),
            leading_pt: None,
            space_before_pt: 0.0,
            space_after_pt: 0.0,
            indent_pt: 0.0,
        }
    }

    #[test]
    fn frames_round_trip_as_tagged_objects_and_point_text_omits_its_frame() {
        // Point text writes no frame, so #845's files are byte-identical.
        let point = serde_json::to_string(&title()).unwrap();
        assert!(!point.contains("frame"), "{point}");
        let area = framed(TextFrame::Area {
            w: 240.0,
            h: 120.0,
            inset: 6.0,
            valign: VAlign::Bottom,
        });
        let json = serde_json::to_value(&area).unwrap();
        assert_eq!(
            json["frame"],
            serde_json::json!({"type": "area", "w": 240.0, "h": 120.0, "inset": 6.0,
                "valign": "bottom"})
        );
        assert_eq!(serde_json::from_value::<ArtKind>(json).unwrap(), area);
        let path = ArtId::new();
        let on_path = framed(TextFrame::OnPath { path, offset: 12.0 });
        let json = serde_json::to_value(&on_path).unwrap();
        assert_eq!(
            json["frame"],
            serde_json::json!({"type": "on_path", "path": path.to_string(), "offset": 12.0})
        );
        assert_eq!(serde_json::from_value::<ArtKind>(json).unwrap(), on_path);
        // Inset, valign and offset default; an explicit point frame reads as
        // point text and is written without it.
        let short: TextFrame = serde_json::from_str(r#"{"type":"area","w":9,"h":8}"#).unwrap();
        assert_eq!(
            short,
            TextFrame::Area {
                w: 9.0,
                h: 8.0,
                inset: 0.0,
                valign: VAlign::Top
            }
        );
        let explicit: ArtKind = serde_json::from_str(
            r#"{"type":"text","content":"A","font":{"family":"G","size_pt":9},
                "frame":{"type":"point"}}"#,
        )
        .unwrap();
        assert!(!serde_json::to_string(&explicit).unwrap().contains("frame"));
        assert_eq!("Middle".parse::<VAlign>(), Ok(VAlign::Center));
        assert!("baseline".parse::<VAlign>().unwrap_err().contains("bottom"));
    }

    #[test]
    fn a_box_is_bounded_and_its_inset_leaves_room_and_offsets_are_finite() {
        let area = |w: f64, h: f64, inset: f64| {
            framed(TextFrame::Area {
                w,
                h,
                inset,
                valign: VAlign::Top,
            })
            .validate()
        };
        area(240.0, 120.0, 6.0).unwrap();
        area(MAX_ART_EXTENT_PT, 1.0, 0.0).unwrap();
        for (kind, field) in [
            (area(0.0, 120.0, 0.0), ArtField::TextFrameW),
            (area(f64::NAN, 120.0, 0.0), ArtField::TextFrameW),
            (area(240.0, -1.0, 0.0), ArtField::TextFrameH),
            (
                area(240.0, MAX_ART_EXTENT_PT * 2.0, 0.0),
                ArtField::TextFrameH,
            ),
            (area(240.0, 120.0, -1.0), ArtField::TextFrameInset),
            (area(240.0, 120.0, 60.0), ArtField::TextFrameInset),
            (
                framed(TextFrame::OnPath {
                    path: ArtId::new(),
                    offset: f64::INFINITY,
                })
                .validate(),
                ArtField::TextFrameOffset,
            ),
        ] {
            assert_eq!(kind.unwrap_err().field, field);
        }
        assert_eq!(ArtField::TextFrameInset.name(), "frame/inset");
        // The box is the area text's model bounds, from its anchor.
        let mut node = ArtNode::new(
            "Box",
            framed(TextFrame::Area {
                w: 240.0,
                h: 120.0,
                inset: 6.0,
                valign: VAlign::Top,
            }),
        );
        node.transform = [1.0, 0.0, 0.0, 1.0, 85.0, 71.0];
        assert_eq!(node.local_bounds(), [0.0, 0.0, 240.0, 120.0]);
        assert_eq!(node.page_bounds(), [85.0, 71.0, 325.0, 191.0]);
        // Area and path text take the shaper and the page to draw: the
        // page compiler draws them, not `to_items`.
        node.appearance = Appearance::fill(Paint::solid(Color::BLACK));
        assert!(node.kind.to_items(&node.appearance).is_empty());
    }
}
