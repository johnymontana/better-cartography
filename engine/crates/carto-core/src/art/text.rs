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
//! Area and path text (#851) add a `frame` to this kind (`point` when
//! absent, so a file with point text reads unchanged) and keep `content`,
//! `font`, `align`, `tracking_pt` and `anchor` as they are. Overset is a
//! layout result of a box or a path; point text cannot be overset, so the
//! kind stores no overset state.
//!
//! # JSON
//!
//! ```json
//! {"type": "text", "content": "Larkspur Range",
//!  "font": {"family": "Georgia", "size_pt": 48.0, "weight": 400, "italic": false},
//!  "align": "left", "tracking_pt": 0.0, "anchor": [0.0, 0.0]}
//! ```
//!
//! `align`, `tracking_pt` and `anchor` are `left`, `0` and `[0, 0]` when
//! absent, a font's `weight` and `italic` 400 and `false`.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use super::{Appearance, ArtError, ArtField, MAX_ART_EXTENT_PT, MAX_NAME_BYTES};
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

/// The anchor as a box. Where the glyphs go takes the shaper, which lives
/// in `carto_render` (`carto_render::art_text::layout`); a session's
/// `ArtRecord` reports that shaped box.
pub(super) fn bounds(anchor: [f64; 2]) -> [f64; 4] {
    [anchor[0], anchor[1], anchor[0], anchor[1]]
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

/// The text as one [`text_item`] filled with the appearance's fill; nothing
/// when there is no fill.
pub(super) fn to_items(
    content: &str,
    font: &FontSpec,
    align: TextAlign,
    tracking_pt: f64,
    anchor: [f64; 2],
    appearance: &Appearance,
) -> Vec<Item> {
    match appearance.fill_paint() {
        Some(fill) => vec![Item::Text(text_item(
            content,
            font,
            align,
            tracking_pt,
            anchor,
            fill.color(),
        ))],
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
            }
        );
        // A field this build does not know (#851's frame, say) is refused,
        // not dropped.
        let future: Result<ArtKind, _> = serde_json::from_str(
            r#"{"type":"text","content":"A","font":{"family":"G","size_pt":9},"frame":"area"}"#,
        );
        assert!(future.is_err());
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
}
