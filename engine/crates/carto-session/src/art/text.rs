//! Point text on pages (#845): add a title, read it back with its layout
//! (lines, the glyphs' box, the face it is set in), and edit its content,
//! font, alignment and tracking. Each edit is one undo step through
//! `AddArt` or `SetArt`; the CLI (`carto art add text`, `carto art get`,
//! `carto art set --text/--font/--size/--align`), the FFI
//! (`Engine.art_add_text`, `Engine.art_text_get`, `Engine.art_text_set`)
//! and the `art.text.*` rows call these.
//!
//! The model is `carto_core::art::text`'s; the layout is the label
//! shaper's (`carto_render::art_text`). Content is stored exactly as given,
//! byte for byte.

use carto_core::art::{ArtField, ArtKind, ArtNode, FontSpec, IDENTITY, MAX_ART_EXTENT_PT, Paint};
use carto_core::color::PaintRef;
use carto_core::command::{AddArt, ArtPatch, FontPatch, SetArt};
use carto_core::{Appearance, Color};
use carto_render::art_text;
use serde::{Deserialize, Serialize};

pub use carto_core::art::TextAlign;
pub use carto_render::art_text::{TextLayout, TextLine};

use super::{ArtRecord, invalid, refused};
use crate::{Session, SessionError, ValidationProblem};

/// The colour of a new text's glyphs when none is given.
pub const DEFAULT_TEXT_FILL: Color = Color::BLACK;

/// A new point text: where its anchor goes on the page, its content and
/// font, and optionally its name, alignment, tracking, fill and position
/// among the page's items.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TextSpec {
    /// The content's first 40 characters when absent.
    #[serde(default)]
    pub name: Option<String>,
    /// `[x, y]` on the page of the anchor (the first line's baseline at the
    /// aligned end), in points: the transform's translation, the kind's own
    /// anchor staying at `[0, 0]`.
    pub at_pt: [f64; 2],
    /// Any UTF-8 text, kept byte for byte; `\n` breaks a line.
    pub content: String,
    pub font: FontSpec,
    /// `left` when absent.
    #[serde(default)]
    pub align: Option<TextAlign>,
    /// Extra advance after each character, in points; 0 when absent.
    #[serde(default)]
    pub tracking_pt: Option<f64>,
    /// The glyphs' colour; black when absent.
    #[serde(default)]
    pub fill: Option<PaintRef>,
    /// Zero-based position among the page's items (bottom first); on top
    /// when absent.
    #[serde(default)]
    pub index: Option<usize>,
}

/// A change to a text's own fields; absent fields are left as they are.
/// Name, visibility, transform and fill are `art.node.set`'s.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TextPatch {
    /// Replaces all of the content, byte for byte.
    #[serde(default)]
    pub content: Option<String>,
    /// The font fields given replace the font's own.
    #[serde(default)]
    pub font: Option<FontPatch>,
    #[serde(default)]
    pub align: Option<TextAlign>,
    #[serde(default)]
    pub tracking_pt: Option<f64>,
}

/// A text node as `art.text.get` reports it: its record and its layout by
/// the label shaper.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct TextRecord {
    #[serde(flatten)]
    pub record: ArtRecord,
    pub layout: TextLayout,
}

fn problem(path: &str, code: &str, message: impl Into<String>) -> SessionError {
    SessionError::Validation(vec![ValidationProblem {
        path: path.into(),
        code: code.into(),
        message: message.into(),
    }])
}

/// A name from the content: its first line's first 40 characters, without
/// control characters; "Text <n>" when that leaves nothing.
fn name_from(content: &str, ordinal: usize) -> String {
    let first = content.lines().next().unwrap_or("");
    let name: String = first
        .chars()
        .filter(|c| !c.is_control())
        .take(40)
        .collect::<String>()
        .trim()
        .to_string();
    if name.is_empty() || !carto_core::art::is_valid_name(&name) {
        format!("Text {ordinal}")
    } else {
        name
    }
}

/// Refuse a text whose shaped glyphs reach past ±`MAX_ART_EXTENT_PT` on the
/// page, the bound every other kind's geometry keeps (ADR 0015): its model
/// bounds are only its anchor, the glyphs taking the shaper. Nothing for a
/// node of another kind.
pub(super) fn check_shaped_reach(node: &ArtNode, at: &str) -> Result<(), SessionError> {
    let Some(bounds) = art_text::layout(node).and_then(|l| l.page_bounds_pt) else {
        return Ok(());
    };
    let reach = bounds.iter().fold(0.0_f64, |m, v| m.max(v.abs()));
    if reach.is_finite() && reach <= MAX_ART_EXTENT_PT {
        return Ok(());
    }
    Err(invalid(
        at,
        format!(
            "text “{}” reaches {reach} pt from the page origin once set; it must stay within \
             ±{MAX_ART_EXTENT_PT} pt",
            node.name
        ),
    ))
}

impl Session {
    /// Put a point text on a page as one undo step and return its record.
    pub fn add_text(&mut self, page_id: &str, spec: TextSpec) -> Result<ArtRecord, SessionError> {
        let command = self.prepare_add_text(page_id, spec)?;
        let id = command.node.id;
        self.execute_art_command(Box::new(command))?;
        self.art_record(id)
    }

    /// [`add_text`](Self::add_text)'s checks and command.
    fn prepare_add_text(&self, page_id: &str, spec: TextSpec) -> Result<AddArt, SessionError> {
        let page = self.existing_page(page_id)?;
        let name = match spec.name.as_deref().map(str::trim) {
            Some(name) => name.to_string(),
            None => {
                let texts = self
                    .project
                    .pages
                    .iter()
                    .flat_map(|p| &p.items)
                    .filter(|n| matches!(n.kind, ArtKind::Text { .. }))
                    .count();
                name_from(&spec.content, texts + 1)
            }
        };
        let mut node = ArtNode::new(
            name,
            ArtKind::Text {
                content: spec.content,
                font: spec.font,
                align: spec.align.unwrap_or_default(),
                tracking_pt: spec.tracking_pt.unwrap_or(0.0),
                anchor: [0.0, 0.0],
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
        node.validate().map_err(|e| refused("/text", e))?;
        check_shaped_reach(&node, "/at_pt")?;
        Ok(AddArt {
            page,
            node,
            index: spec.index,
        })
    }

    /// One text node with its layout. A node of another kind is refused at
    /// `/art_id`.
    pub fn text_get(&self, art_id: &str) -> Result<TextRecord, SessionError> {
        let record = self.art_get(art_id)?;
        let Some(layout) = art_text::layout(&record.node) else {
            return Err(problem(
                "/art_id",
                "type",
                format!(
                    "artwork “{}” is a {}, not text",
                    record.node.name,
                    record.node.kind.noun()
                ),
            ));
        };
        Ok(TextRecord { record, layout })
    }

    /// Change a text's content, font, alignment or tracking as one undo
    /// step; `false`, and no step, when nothing changes. Refused for a
    /// locked node and for a node of another kind; invalid values change
    /// nothing.
    pub fn set_text(&mut self, art_id: &str, patch: TextPatch) -> Result<bool, SessionError> {
        let record = self.text_get(art_id)?;
        let id = record.record.node.id;
        self.check_art_unlocked(id)?;
        let patch = ArtPatch {
            content: patch.content,
            font: patch.font.filter(|f| !f.is_empty()),
            align: patch.align,
            tracking_pt: patch.tracking_pt,
            ..ArtPatch::default()
        };
        let node = &record.record.node;
        let next = patch
            .apply_to(node, &self.project.swatches)
            .map_err(|e| refused("", e))?;
        if next == *node {
            return Ok(false);
        }
        check_shaped_reach(&next, "/font/size_pt")?;
        self.execute_art_command(Box::new(SetArt::new(id, patch)))?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PageSize, PageSpec, RectSpec};
    use carto_core::art::{MAX_TEXT_BYTES, PT_PER_MM};
    use carto_core::command::ChangeFacet;

    /// Decomposed Å (A + U+030A), Greek with combining psili and oxia, and
    /// Japanese with a line break: the multilingual fixture.
    const MULTILINGUAL: &str = "A\u{30A}lesund — Ο\u{313}\u{301}λυμπος\n槍ヶ岳 Yari-ga-take";

    fn session() -> (Session, String) {
        let mut s = Session::new("Text");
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

    fn spec(content: &str) -> TextSpec {
        TextSpec {
            name: None,
            at_pt: [30.0 * PT_PER_MM, 25.0 * PT_PER_MM],
            content: content.into(),
            font: FontSpec::new("Georgia", 48.0),
            align: None,
            tracking_pt: None,
            fill: None,
            index: None,
        }
    }

    fn content(s: &Session) -> serde_json::Value {
        crate::revision::content_json(&s.project_json().unwrap())
    }

    fn stored(s: &Session, art: &str) -> String {
        match s.art_get(art).unwrap().node.kind {
            ArtKind::Text { content, .. } => content,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_issue_title_is_added_at_its_anchor_as_one_undo_step() {
        let (mut s, page) = session();
        let empty = content(&s);
        let added = s.add_text(&page, spec("Larkspur Range")).unwrap();
        assert_eq!(s.undo_label(), Some("Add text “Larkspur Range”"));
        let events = s.take_change_events();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].document, [ChangeFacet::Page]);
        let node = &added.node;
        assert_eq!(node.name, "Larkspur Range");
        let [_, _, _, _, e, f] = node.transform;
        assert!((e - 30.0 * PT_PER_MM).abs() < 1e-9 && (f - 25.0 * PT_PER_MM).abs() < 1e-9);
        assert_eq!(
            node.appearance.fill_paint().map(Paint::color),
            Some(DEFAULT_TEXT_FILL)
        );
        assert!(node.appearance.stroke().is_none());
        assert_eq!(
            node.kind,
            ArtKind::Text {
                content: "Larkspur Range".into(),
                font: FontSpec::new("Georgia", 48.0),
                align: TextAlign::Left,
                tracking_pt: 0.0,
                anchor: [0.0, 0.0],
            }
        );
        let text = s.text_get(&node.id.to_string()).unwrap();
        assert_eq!(text.record, added);
        assert_eq!(text.layout.lines.len(), 1);
        assert_eq!(Some(added.bounds_pt), text.layout.page_bounds_pt);
        let [x0, y0, x1, y1] = added.bounds_pt;
        assert!(
            x1 > x0 + 100.0 && y0 < f - 20.0 && y1 > f,
            "{:?}",
            added.bounds_pt
        );
        s.undo().unwrap();
        assert_eq!(content(&s), empty);
        s.redo().unwrap();
        assert_eq!(s.art_list(None).unwrap(), [added]);
        // Names come from the content's first line, else "Text <n>".
        let next = s.add_text(&page, spec("\nSecond")).unwrap();
        assert_eq!(next.node.name, "Text 2");
        let long = s.add_text(&page, spec(&"é".repeat(60))).unwrap();
        assert_eq!(long.node.name.chars().count(), 40);
    }

    #[test]
    fn multilingual_content_survives_save_reopen_undo_and_redo_byte_for_byte() {
        let (mut s, page) = session();
        let art = s
            .add_text(&page, spec(MULTILINGUAL))
            .unwrap()
            .node
            .id
            .to_string();
        assert_eq!(stored(&s, &art).as_bytes(), MULTILINGUAL.as_bytes());
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("t.bcarto");
        s.save_package(&package).unwrap();
        let raw = std::fs::read_to_string(package.join("project.json")).unwrap();
        assert!(
            raw.contains(MULTILINGUAL) || raw.contains("\\n"),
            "stored as text"
        );
        let mut reopened = Session::open_package(&package).unwrap();
        assert_eq!(stored(&reopened, &art).as_bytes(), MULTILINGUAL.as_bytes());
        assert_eq!(reopened.art_list(None).unwrap(), s.art_list(None).unwrap());
        // An edit and its undo give the same bytes back, combining marks
        // included; NFC would turn A + U+030A into U+00C5.
        let composed = "\u{C5}lesund";
        assert!(
            reopened
                .set_text(
                    &art,
                    TextPatch {
                        content: Some(composed.into()),
                        ..TextPatch::default()
                    }
                )
                .unwrap()
        );
        assert_eq!(stored(&reopened, &art), composed);
        reopened.undo().unwrap();
        assert_eq!(stored(&reopened, &art).as_bytes(), MULTILINGUAL.as_bytes());
        reopened.redo().unwrap();
        assert_eq!(stored(&reopened, &art), composed);
        // The two lines are laid out as two.
        reopened.undo().unwrap();
        let layout = reopened.text_get(&art).unwrap().layout;
        assert_eq!(layout.lines.len(), 2);
        assert_eq!(layout.lines[1].text, "槍ヶ岳 Yari-ga-take");
    }

    #[test]
    fn font_alignment_and_tracking_edits_are_one_step_each_and_undo_exactly() {
        let (mut s, page) = session();
        let art = s
            .add_text(&page, spec("Larkspur Range"))
            .unwrap()
            .node
            .id
            .to_string();
        let before = content(&s);
        let revision = s.revision();
        assert!(!s.set_text(&art, TextPatch::default()).unwrap());
        assert!(
            !s.set_text(
                &art,
                TextPatch {
                    font: Some(FontPatch::default()),
                    align: Some(TextAlign::Left),
                    ..TextPatch::default()
                }
            )
            .unwrap()
        );
        assert_eq!(s.revision(), revision, "unchanged edits record nothing");
        assert!(
            s.set_text(
                &art,
                TextPatch {
                    font: Some(FontPatch {
                        family: Some("Helvetica".into()),
                        size_pt: Some(24.0),
                        weight: Some(700),
                        italic: Some(true),
                    }),
                    align: Some(TextAlign::Center),
                    tracking_pt: Some(2.5),
                    ..TextPatch::default()
                }
            )
            .unwrap()
        );
        assert_eq!(s.undo_label(), Some("Edit “Larkspur Range”"));
        let ArtKind::Text {
            font,
            align,
            tracking_pt,
            ..
        } = s.art_get(&art).unwrap().node.kind
        else {
            unreachable!()
        };
        assert_eq!(
            (font.family.as_str(), font.size_pt, font.weight, font.italic),
            ("Helvetica", 24.0, 700, true)
        );
        assert_eq!((align, tracking_pt), (TextAlign::Center, 2.5));
        s.undo().unwrap();
        assert_eq!(content(&s), before);
        // The same through art.node.set's patch.
        assert!(
            s.set_art(
                &art,
                ArtPatch {
                    content: Some("Larkspur".into()),
                    fill: Some(Some(Color::rgb(0x33, 0x66, 0x99).into())),
                    ..ArtPatch::default()
                }
            )
            .unwrap()
        );
        assert_eq!(stored(&s, &art), "Larkspur");
        s.undo().unwrap();
        assert_eq!(content(&s), before);
    }

    #[test]
    fn invalid_text_fails_at_its_argument_without_mutating_anything() {
        let (mut s, page) = session();
        let art = s
            .add_text(&page, spec("Title"))
            .unwrap()
            .node
            .id
            .to_string();
        let rect = s
            .add_rect(
                &page,
                RectSpec {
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
        let before = content(&s);
        let revision = s.revision();
        let path_of = |e: SessionError| match e {
            SessionError::Validation(p) => p[0].path.clone(),
            other => panic!("{other:?}"),
        };
        let bad_add = |s: &mut Session, edit: &dyn Fn(&mut TextSpec)| {
            let mut spec = spec("Title");
            edit(&mut spec);
            path_of(s.add_text(&page, spec).unwrap_err())
        };
        assert_eq!(bad_add(&mut s, &|t| t.content.clear()), "/content");
        assert_eq!(
            bad_add(&mut s, &|t| t.content = "a\u{1b}[0m".into()),
            "/content"
        );
        assert_eq!(
            bad_add(&mut s, &|t| t.content = "x".repeat(MAX_TEXT_BYTES + 1)),
            "/content"
        );
        assert_eq!(
            bad_add(&mut s, &|t| t.font.family = " ".into()),
            "/font/family"
        );
        assert_eq!(bad_add(&mut s, &|t| t.font.size_pt = 0.0), "/font/size_pt");
        assert_eq!(
            bad_add(&mut s, &|t| t.font.size_pt = f64::NAN),
            "/font/size_pt"
        );
        assert_eq!(bad_add(&mut s, &|t| t.font.weight = 0), "/font/weight");
        assert_eq!(
            bad_add(&mut s, &|t| t.tracking_pt = Some(1e300)),
            "/tracking_pt"
        );
        assert_eq!(bad_add(&mut s, &|t| t.at_pt = [1e300, 0.0]), "/at_pt");
        assert_eq!(bad_add(&mut s, &|t| t.name = Some("".into())), "/name");
        // A size within its own bound whose glyphs, set at the far edge,
        // reach past the page bound.
        assert_eq!(
            bad_add(&mut s, &|t| {
                t.at_pt = [MAX_ART_EXTENT_PT - 1.0, 0.0];
                t.font.size_pt = 1000.0;
            }),
            "/at_pt"
        );
        assert!(matches!(
            s.add_text("00000000-0000-0000-0000-000000000000", spec("T")),
            Err(SessionError::PageNotFound(_))
        ));
        let bad_set =
            |s: &mut Session, patch: TextPatch| path_of(s.set_text(&art, patch).unwrap_err());
        assert_eq!(
            bad_set(
                &mut s,
                TextPatch {
                    content: Some(String::new()),
                    ..TextPatch::default()
                }
            ),
            "/content"
        );
        assert_eq!(
            bad_set(
                &mut s,
                TextPatch {
                    font: Some(FontPatch {
                        size_pt: Some(-3.0),
                        ..FontPatch::default()
                    }),
                    ..TextPatch::default()
                }
            ),
            "/font/size_pt"
        );
        assert_eq!(path_of(s.text_get(&rect).unwrap_err()), "/art_id");
        assert_eq!(
            path_of(
                s.set_text(
                    &rect,
                    TextPatch {
                        content: Some("x".into()),
                        ..TextPatch::default()
                    }
                )
                .unwrap_err()
            ),
            "/art_id"
        );
        // Text fields on a rectangle, geometry on a text, a stroke on a
        // text: refused at their argument.
        let bad_patch =
            |s: &mut Session, id: &str, patch: ArtPatch| path_of(s.set_art(id, patch).unwrap_err());
        assert_eq!(
            bad_patch(
                &mut s,
                &rect,
                ArtPatch {
                    content: Some("x".into()),
                    ..ArtPatch::default()
                }
            ),
            "/content"
        );
        assert_eq!(
            bad_patch(
                &mut s,
                &art,
                ArtPatch {
                    size_pt: Some([1.0, 1.0]),
                    ..ArtPatch::default()
                }
            ),
            "/size_pt"
        );
        assert_eq!(
            bad_patch(
                &mut s,
                &art,
                ArtPatch {
                    stroke: Some(Some(Color::BLACK.into())),
                    ..ArtPatch::default()
                }
            ),
            "/stroke"
        );
        // A transform that moves the shaped glyphs past the page bound.
        assert_eq!(
            bad_patch(
                &mut s,
                &art,
                ArtPatch {
                    transform: Some([1.0, 0.0, 0.0, 1.0, MAX_ART_EXTENT_PT - 1.0, 100.0]),
                    ..ArtPatch::default()
                }
            ),
            "/transform"
        );
        assert_eq!(content(&s), before, "nothing changed");
        assert_eq!(s.revision(), revision);
        // Locked text refuses edits.
        s.set_art_locked(&art, true).unwrap();
        assert!(matches!(
            s.set_text(
                &art,
                TextPatch {
                    content: Some("x".into()),
                    ..TextPatch::default()
                }
            ),
            Err(SessionError::Locked(_))
        ));
    }
}
