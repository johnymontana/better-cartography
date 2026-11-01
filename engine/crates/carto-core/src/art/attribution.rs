//! The attribution block (#884): a text item whose content is the credits
//! of the sources the page shows, regenerated on request, with a manual
//! prefix and suffix around them.
//!
//! # Model
//!
//! `credits` is the text the block last regenerated, one entry per
//! distinct credit, stored in the node so that a save, a reopen and an
//! export draw exactly what was regenerated; nothing here rewrites it.
//! Which sources are "on the page" takes the project's layers and their
//! source records (`carto_catalog`, which depends on this crate), so the
//! regeneration lives in `carto_session::art::attribution`; this module only
//! draws `prefix + credits.join(separator) + suffix` as point text: the
//! block *is* the [`ArtKind::Text`] that [`as_point_text`] gives, so layout,
//! hit tests, SVG and PDF text all go through the one text pipeline. An
//! empty composition draws nothing.
//!
//! Frozen artwork (#905) is not a source yet: a frozen copy of a frame's map
//! keeps no lineage to the layers it came from until #905 records one, so
//! the regeneration credits only live map frames' layers today.
//!
//! `scope` says whose sources count: [`AttributionScope::Page`] the layers
//! of every visible map frame on the page, [`AttributionScope::Frame`] one
//! frame's. The frame is named by id; whether it still exists is the
//! session's to report (a frame that is gone is a diagnostic, never an
//! error that stops the page drawing).
//!
//! `text_style` is the block's typography (font, alignment, tracking), and
//! `anchor` the first line's baseline as for point text
//! ([`text`](super::text)); regeneration keeps both, the transform, the
//! prefix and the suffix. Like text, the glyphs take the node's fill and
//! the node takes no stroke.
//!
//! # JSON
//!
//! ```json
//! {"type": "attribution", "scope": {"type": "page"},
//!  "text_style": {"font": {"family": "Helvetica", "size_pt": 7.0}, "align": "left",
//!                 "tracking_pt": 0.0},
//!  "anchor": [0.0, 0.0], "separator": "\n", "prefix": "Sources: ", "suffix": "",
//!  "credits": ["© OpenStreetMap contributors, Overture Maps Foundation",
//!              "Made with Natural Earth"]}
//! ```
//!
//! `anchor`, `prefix`, `suffix` and `credits` are `[0, 0]`, empty and none
//! when absent; `separator` a line break; `text_style`'s `align` and
//! `tracking_pt` `left` and `0`.

use serde::{Deserialize, Serialize};

use super::text::{self, FontSpec, MAX_TEXT_BYTES, TextAlign, TextFrame};
use super::{Appearance, ArtError, ArtField, ArtId, ArtKind, ArtNode};

/// The longest separator, in bytes.
pub const MAX_SEPARATOR_BYTES: usize = 64;
/// The longest prefix or suffix, in bytes.
pub const MAX_AFFIX_BYTES: usize = 1024;
/// The most credit lines one block holds.
pub const MAX_CREDITS: usize = 1000;

/// A block's separator when none is given: one credit a line.
pub const DEFAULT_SEPARATOR: &str = "\n";

pub(super) fn default_separator() -> String {
    DEFAULT_SEPARATOR.to_string()
}

/// Whose sources an attribution block credits.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum AttributionScope {
    /// The layers of every visible map frame on the block's page.
    #[default]
    Page,
    /// The layers of one map frame on the block's page.
    Frame { id: ArtId },
}

/// An attribution block's typography: what point text has but its content.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AttributionTextStyle {
    pub font: FontSpec,
    #[serde(default)]
    pub align: TextAlign,
    /// Extra advance after each character, in points.
    #[serde(default)]
    pub tracking_pt: f64,
}

/// The block as the point text it draws: an [`ArtKind::Text`] node with
/// the block's id, name, visibility, lock, transform and appearance, whose
/// content is the [`compose`]d credits, set in the block's typography at
/// its anchor with a [`TextFrame::Point`] frame. The one text pipeline
/// (`carto_render::art_text`, the page compiler, the SVG and PDF writers)
/// lays out and draws this, so a block's glyphs are a text's. `None` when
/// `node` is not an attribution block or its composition is empty (a block
/// with nothing to say draws nothing).
pub fn as_point_text(node: &ArtNode) -> Option<ArtNode> {
    let ArtKind::Attribution {
        text_style,
        anchor,
        separator,
        prefix,
        suffix,
        credits,
        ..
    } = &node.kind
    else {
        return None;
    };
    let content = compose(prefix, credits, separator, suffix);
    if content.is_empty() {
        return None;
    }
    Some(ArtNode {
        kind: ArtKind::Text {
            content,
            font: text_style.font.clone(),
            align: text_style.align,
            tracking_pt: text_style.tracking_pt,
            anchor: *anchor,
            frame: TextFrame::Point,
            paragraph_style: None,
            overrides: Vec::new(),
            runs: Vec::new(),
            leading_pt: None,
            space_before_pt: 0.0,
            space_after_pt: 0.0,
            indent_pt: 0.0,
        },
        id: node.id,
        name: node.name.clone(),
        visible: node.visible,
        locked: node.locked,
        transform: node.transform,
        appearance: node.appearance.clone(),
    })
}

/// The block's text: `prefix`, the credits joined by `separator`, then
/// `suffix`, byte for byte.
pub fn compose(prefix: &str, credits: &[String], separator: &str, suffix: &str) -> String {
    let mut text = String::from(prefix);
    text.push_str(&credits.join(separator));
    text.push_str(suffix);
    text
}

/// Point text's character rule (`text`'s content): no control character
/// but tab, line feed and carriage return.
fn allowed(c: char) -> bool {
    !c.is_control() || matches!(c, '\t' | '\n' | '\r')
}

/// The first character of `text` a credit, separator, prefix or suffix
/// must not hold: a control character but tab, line feed and carriage
/// return. The session skips a source's credit that holds one, with a
/// diagnostic, rather than refusing the whole block.
pub fn disallowed_char(text: &str) -> Option<char> {
    text.chars().find(|c| !allowed(*c))
}

fn check_chars(field: ArtField, what: &str, value: &str) -> Result<(), ArtError> {
    match disallowed_char(value) {
        Some(c) => Err(ArtError::new(
            field,
            format!(
                "the {what} must not contain the control character U+{:04X}",
                u32::from(c)
            ),
        )),
        None => Ok(()),
    }
}

/// A separator 1 to [`MAX_SEPARATOR_BYTES`] bytes, a prefix and a suffix at
/// most [`MAX_AFFIX_BYTES`], at most [`MAX_CREDITS`] credits each not
/// empty, all without control characters but tab, line feed and carriage
/// return, the composition at most [`MAX_TEXT_BYTES`]; the font, tracking
/// and anchor as point text takes them.
pub(super) fn validate(
    text_style: &AttributionTextStyle,
    anchor: [f64; 2],
    separator: &str,
    prefix: &str,
    suffix: &str,
    credits: &[String],
) -> Result<(), ArtError> {
    if separator.is_empty() || separator.len() > MAX_SEPARATOR_BYTES {
        return Err(ArtError::new(
            ArtField::Separator,
            format!(
                "the separator must be 1 to {MAX_SEPARATOR_BYTES} bytes, not {}",
                separator.len()
            ),
        ));
    }
    check_chars(ArtField::Separator, "separator", separator)?;
    for (field, what, value) in [
        (ArtField::Prefix, "prefix", prefix),
        (ArtField::Suffix, "suffix", suffix),
    ] {
        if value.len() > MAX_AFFIX_BYTES {
            return Err(ArtError::new(
                field,
                format!(
                    "the {what} is {} bytes; it must be at most {MAX_AFFIX_BYTES}",
                    value.len()
                ),
            ));
        }
        check_chars(field, what, value)?;
    }
    if credits.len() > MAX_CREDITS {
        return Err(ArtError::new(
            ArtField::Credits,
            format!(
                "{} credit lines; a block holds at most {MAX_CREDITS}",
                credits.len()
            ),
        ));
    }
    for credit in credits {
        if credit.is_empty() {
            return Err(ArtError::new(
                ArtField::Credits,
                "a credit line must not be empty",
            ));
        }
        check_chars(ArtField::Credits, "credit", credit)?;
    }
    let content = compose(prefix, credits, separator, suffix);
    if content.len() > MAX_TEXT_BYTES {
        return Err(ArtError::new(
            ArtField::Credits,
            format!(
                "the block's text is {} bytes; it must be at most {MAX_TEXT_BYTES}",
                content.len()
            ),
        ));
    }
    // The font, tracking and anchor as point text checks them; an empty
    // block (no credits yet) is checked with a stand-in, since it draws
    // nothing rather than being refused.
    let checked = if content.is_empty() { " " } else { &content };
    text::validate(checked, &text_style.font, text_style.tracking_pt, anchor)
}

/// The anchor as a box, as for point text: its glyphs take the shaper.
pub(super) fn bounds(anchor: [f64; 2]) -> [f64; 4] {
    text::bounds(anchor, &TextFrame::Point)
}

/// As point text: one plain fill colours the glyphs; a stroke is refused.
pub(super) fn check_appearance(appearance: &Appearance) -> Result<(), ArtError> {
    text::check_appearance(appearance).and_then(|()| appearance.check_one_plain_fill())
}

/// The composed text as one point-text item filled with the appearance's
/// fill, exactly as [`as_point_text`]'s text draws; nothing when there is no
/// fill or nothing to say.
pub(super) fn to_items(
    text_style: &AttributionTextStyle,
    anchor: [f64; 2],
    separator: &str,
    prefix: &str,
    suffix: &str,
    credits: &[String],
    appearance: &Appearance,
) -> Vec<crate::display_list::Item> {
    let content = compose(prefix, credits, separator, suffix);
    if content.is_empty() {
        return Vec::new();
    }
    text::to_items(
        &content,
        &text_style.font,
        text_style.align,
        text_style.tracking_pt,
        anchor,
        &TextFrame::Point,
        appearance,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::art::{ArtNode, Paint, Stroke};
    use crate::display_list::Item;
    use crate::style::Color;

    const OVERTURE: &str = "© OpenStreetMap contributors, Overture Maps Foundation";

    fn block(credits: &[&str]) -> ArtKind {
        ArtKind::Attribution {
            scope: AttributionScope::Page,
            text_style: AttributionTextStyle {
                font: FontSpec::new("Helvetica", 7.0),
                align: TextAlign::Left,
                tracking_pt: 0.0,
            },
            anchor: [0.0, 0.0],
            separator: default_separator(),
            prefix: "Sources: ".into(),
            suffix: String::new(),
            credits: credits.iter().map(|c| c.to_string()).collect(),
        }
    }

    #[test]
    fn a_block_round_trips_as_documented_json_and_defaults_its_options() {
        let id = ArtId::new();
        let mut kind = block(&[OVERTURE, "Made with Natural Earth"]);
        if let ArtKind::Attribution { scope, .. } = &mut kind {
            *scope = AttributionScope::Frame { id };
        }
        let json = serde_json::to_value(&kind).unwrap();
        assert_eq!(json["type"], "attribution");
        assert_eq!(
            json["scope"],
            serde_json::json!({"type": "frame", "id": id.to_string()})
        );
        assert_eq!(json["separator"], "\n");
        assert_eq!(json["credits"][1], "Made with Natural Earth");
        assert_eq!(serde_json::from_value::<ArtKind>(json).unwrap(), kind);
        // Everything but the scope and the font is optional on read.
        let minimal: ArtKind = serde_json::from_str(
            r#"{"type":"attribution","scope":{"type":"page"},
                "text_style":{"font":{"family":"Helvetica","size_pt":7}}}"#,
        )
        .unwrap();
        let ArtKind::Attribution {
            separator,
            prefix,
            suffix,
            credits,
            anchor,
            text_style,
            ..
        } = &minimal
        else {
            panic!("{minimal:?}")
        };
        assert_eq!(
            (separator.as_str(), prefix.as_str(), suffix.as_str()),
            ("\n", "", "")
        );
        assert!(credits.is_empty());
        assert_eq!(*anchor, [0.0, 0.0]);
        assert_eq!(
            (text_style.align, text_style.tracking_pt),
            (TextAlign::Left, 0.0)
        );
        // Unknown fields are refused, not dropped.
        assert!(
            serde_json::from_str::<ArtKind>(
                r#"{"type":"attribution","scope":{"type":"page"},"licence":"x",
                    "text_style":{"font":{"family":"Helvetica","size_pt":7}}}"#
            )
            .is_err()
        );
        assert!(serde_json::from_str::<AttributionScope>(r#"{"type":"layer"}"#).is_err());
    }

    #[test]
    fn the_block_draws_its_composition_as_one_text_item_and_nothing_when_empty() {
        let fill = Appearance::fill(Paint::solid(Color::BLACK));
        let mut node = ArtNode::new("Credits", block(&[OVERTURE, "Made with Natural Earth"]));
        node.transform = [1.0, 0.0, 0.0, 1.0, 36.0, 560.0];
        node.appearance = fill.clone();
        let composed = format!("Sources: {OVERTURE}\nMade with Natural Earth");
        // The block is the point text of its composition, keeping the
        // node's identity, transform and appearance.
        let text = as_point_text(&node).unwrap();
        assert_eq!(
            (text.id, &text.name, text.transform, &text.appearance),
            (node.id, &node.name, node.transform, &node.appearance)
        );
        let ArtKind::Text {
            content,
            font,
            frame,
            ..
        } = &text.kind
        else {
            panic!("{text:?}")
        };
        assert_eq!(content, &composed);
        assert_eq!(font.family, "Helvetica");
        assert!(frame.is_point());
        // It draws what that text draws.
        let items = node.kind.to_items(&fill);
        assert_eq!(items, text.kind.to_items(&fill));
        let [Item::Text(item)] = items.as_slice() else {
            panic!("{items:?}")
        };
        assert_eq!(item.text, composed);
        assert!(
            node.kind.to_items(&Appearance::none()).is_empty(),
            "no fill"
        );
        // No credits and no affixes: nothing drawn, and still valid.
        let mut empty = node.clone();
        if let ArtKind::Attribution {
            prefix, credits, ..
        } = &mut empty.kind
        {
            prefix.clear();
            credits.clear();
        }
        assert!(empty.kind.to_items(&fill).is_empty());
        assert!(as_point_text(&empty).is_none());
        empty.validate().unwrap();
        // A rectangle is no block.
        let rect = ArtNode::new(
            "Box",
            ArtKind::Rect {
                w: 1.0,
                h: 1.0,
                corner: 0.0,
            },
        );
        assert!(as_point_text(&rect).is_none());
    }

    /// The block's own fields, to edit in a test.
    struct Fields<'a> {
        separator: &'a mut String,
        prefix: &'a mut String,
        suffix: &'a mut String,
        credits: &'a mut Vec<String>,
        style: &'a mut AttributionTextStyle,
    }

    fn refused(edit: fn(Fields<'_>)) -> ArtField {
        let mut kind = block(&[OVERTURE]);
        let ArtKind::Attribution {
            separator,
            prefix,
            suffix,
            credits,
            text_style,
            ..
        } = &mut kind
        else {
            unreachable!()
        };
        edit(Fields {
            separator,
            prefix,
            suffix,
            credits,
            style: text_style,
        });
        kind.validate().unwrap_err().field
    }

    #[test]
    fn bad_values_are_refused_with_their_field() {
        assert_eq!(refused(|f| f.separator.clear()), ArtField::Separator);
        assert_eq!(
            refused(|f| *f.separator = "x".repeat(65)),
            ArtField::Separator
        );
        assert_eq!(refused(|f| *f.prefix = "\u{7}".into()), ArtField::Prefix);
        assert_eq!(
            refused(|f| *f.suffix = "x".repeat(MAX_AFFIX_BYTES + 1)),
            ArtField::Suffix
        );
        assert_eq!(
            refused(|f| f.credits.push(String::new())),
            ArtField::Credits
        );
        assert_eq!(
            refused(|f| *f.credits = vec!["x".repeat(4096); MAX_TEXT_BYTES / 4096 + 1]),
            ArtField::Credits
        );
        assert_eq!(
            refused(|f| f.style.font.size_pt = 0.0),
            ArtField::FontSizePt
        );
        assert_eq!(
            refused(|f| f.style.tracking_pt = f64::NAN),
            ArtField::TrackingPt
        );
        // Like text, a block takes a fill and no stroke.
        let mut node = ArtNode::new("Credits", block(&[OVERTURE]));
        node.appearance = Appearance::fill(Paint::solid(Color::BLACK));
        node.validate().unwrap();
        node.appearance = node
            .appearance
            .clone()
            .with_stroke(Some(Stroke::solid(Color::BLACK, 1.0)));
        assert_eq!(node.validate().unwrap_err().field, ArtField::Stroke);
    }
}
