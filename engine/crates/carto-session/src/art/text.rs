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
//!
//! Area and path text (#851): a text's `frame` wraps it in a box or sets it
//! along a path artwork on its page (`TextSpec::frame`, `set_text_frame`,
//! the `art.text.set_frame` row, `carto art set --box/--on-path`), and
//! `text_layout` (the `art.text_layout.get` row, `carto art get --layout`)
//! reports its lines and whether it is overset. A path text's path must be
//! a path on the same page when the frame is set; removing the path later
//! keeps the text, which is then reported overset.

use carto_core::art::transform::{compose, invert};
use carto_core::art::{
    ArtField, ArtKind, ArtNode, FontSpec, IDENTITY, MAX_ART_EXTENT_PT, PageId, Paint, TextFrame,
};
use carto_core::color::PaintRef;
use carto_core::command::{AddArt, ArtPatch, FontPatch, SetArt};
use carto_core::{Appearance, Color};
use carto_render::art_text;
use serde::{Deserialize, Serialize};

pub use carto_core::art::{TextAlign, VAlign};
pub use carto_render::art_text::{LayoutFrame, TextLayout, TextLine};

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
    /// Area or path text (#851): a box whose top-left corner is `at_pt`,
    /// or a path artwork on the same page; point text when absent.
    #[serde(default)]
    pub frame: Option<TextFrame>,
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
    /// Effective character values for an optional inspector range.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selection: Option<super::TypographySelection>,
    /// The paragraph style the text is set in, by id and name (#867).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paragraph_style: Option<super::TextStyleLink>,
    /// The properties the text keeps whatever its paragraph style says
    /// (#867).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub overrides: Vec<carto_core::art::TextProp>,
    /// Its style runs, each with the text it covers (#867).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub runs: Vec<super::TextRunRecord>,
}

pub(super) fn problem(path: &str, code: &str, message: impl Into<String>) -> SessionError {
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
/// bounds are only its anchor, the glyphs taking the shaper. `items` are its
/// page's (a path text's path is there). Nothing for a node of another
/// kind.
pub(super) fn check_shaped_reach(
    node: &ArtNode,
    items: &[ArtNode],
    at: &str,
) -> Result<(), SessionError> {
    let Some(bounds) = art_text::layout(node, items).and_then(|l| l.page_bounds_pt) else {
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

/// Refuse a path text whose path is not a path artwork on its page
/// (`items`), at `/frame/path`; nothing for another frame.
fn check_frame_target(frame: &TextFrame, items: &[ArtNode]) -> Result<(), SessionError> {
    let TextFrame::OnPath { path, .. } = frame else {
        return Ok(());
    };
    // Anywhere in the page's tree, a group's children included (#855).
    match carto_core::art::group::find_placed(items, *path).map(|(n, _)| n) {
        Some(ArtNode {
            kind: ArtKind::Path { .. },
            ..
        }) => Ok(()),
        Some(other) => Err(problem(
            "/frame/path",
            "type",
            format!(
                "artwork “{}” is a {}, not a path; text can only be set along a path",
                other.name,
                other.kind.noun()
            ),
        )),
        None => Err(problem(
            "/frame/path",
            "missing_target",
            format!("no path {path} is on the text's page"),
        )),
    }
}

impl Session {
    /// The artwork of page `id` (empty when there is no such page).
    pub(super) fn items_of_page(&self, id: PageId) -> &[ArtNode] {
        self.project.page(id).map_or(&[], |p| p.items.as_slice())
    }

    /// Put text on a page as one undo step and return its record.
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
                    .flat_map(|p| carto_core::art::group::all_nodes(&p.items))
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
                frame: spec.frame.unwrap_or_default(),
                paragraph_style: None,
                overrides: Vec::new(),
                runs: Vec::new(),
                leading_pt: None,
                space_before_pt: 0.0,
                space_after_pt: 0.0,
                indent_pt: 0.0,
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
        if let ArtKind::Text { frame, .. } = &node.kind {
            check_frame_target(frame, self.items_of_page(page))?;
        }
        check_shaped_reach(&node, self.items_of_page(page), "/at_pt")?;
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
        let items = self.items_of_page(record.page_id);
        let placed = self.at_page(record.node.id, &record.node);
        let Some(layout) = art_text::layout(&placed, items) else {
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
        let (paragraph_style, overrides, runs) = match &record.node.kind {
            ArtKind::Text {
                content,
                paragraph_style,
                overrides,
                runs,
                ..
            } => {
                let name = |id: carto_core::art::TextStyleId| {
                    (self.project.text_styles.iter())
                        .find(|s| s.id == id)
                        .map(|s| s.name.clone())
                };
                let link = paragraph_style
                    .and_then(|id| name(id).map(|name| super::TextStyleLink { id, name }));
                let runs = runs
                    .iter()
                    .map(|run| super::TextRunRecord {
                        run: run.clone(),
                        text: content
                            .get(run.range[0]..run.range[1])
                            .unwrap_or_default()
                            .to_string(),
                        char_style_name: run.char_style.and_then(name),
                    })
                    .collect();
                (link, overrides.clone(), runs)
            }
            _ => (None, Vec::new(), Vec::new()),
        };
        Ok(TextRecord {
            record,
            layout,
            paragraph_style,
            overrides,
            runs,
            selection: None,
        })
    }

    /// Keep an intervening text edit, including a byte-distinct Unicode spelling.
    pub fn set_text_content_if_current(
        &mut self,
        art_id: &str,
        original: &str,
        content: String,
    ) -> Result<bool, SessionError> {
        let id = self.existing_art(art_id)?;
        let current = self
            .project
            .art(id)
            .ok_or_else(|| SessionError::ArtNotFound(art_id.into()))?;
        if !matches!(&current.kind, ArtKind::Text { content, .. } if content == original) {
            return Err(SessionError::Other("The text changed since editing began. Copy or discard this draft and reopen the current text.".into()));
        }
        self.set_text(
            art_id,
            TextPatch {
                content: Some(content),
                ..Default::default()
            },
        )
    }

    /// Change a text's content, font, alignment or tracking as one undo
    /// step; `false`, and no step, when nothing changes. Refused for a
    /// locked node and for a node of another kind; invalid values change
    /// nothing.
    pub fn set_text(&mut self, art_id: &str, patch: TextPatch) -> Result<bool, SessionError> {
        let Some(command) = self.prepare_set_text(art_id, patch)? else {
            return Ok(false);
        };
        self.execute_art_command(Box::new(command))?;
        Ok(true)
    }

    pub(crate) fn prepare_set_text(
        &self,
        art_id: &str,
        patch: TextPatch,
    ) -> Result<Option<SetArt>, SessionError> {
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
            return Ok(None);
        }
        check_shaped_reach(
            &self.at_page(id, &next),
            self.page_items_of(id),
            "/font/size_pt",
        )?;
        Ok(Some(SetArt::new(id, patch)))
    }

    /// One text's layout (#851): its lines, how many there are and how many
    /// are drawn, and whether it is overset. A node of another kind is
    /// refused at `/art_id`.
    pub fn text_layout(&self, art_id: &str) -> Result<TextLayout, SessionError> {
        Ok(self.text_get(art_id)?.layout)
    }

    /// Set a text's frame (#851) as one undo step: point text, a box whose
    /// top-left corner is the text's anchor, or a path artwork on the same
    /// page. `false`, and no step, when the frame is unchanged. Refused for
    /// a locked node, a node that is not text, an invalid box or offset, and
    /// a path that is not a path on the text's page; nothing changes then.
    pub fn set_text_frame(&mut self, art_id: &str, frame: TextFrame) -> Result<bool, SessionError> {
        self.terrain_writable()?;
        let record = self.text_get(art_id)?;
        let id = record.record.node.id;
        self.check_art_unlocked(id)?;
        let patch = ArtPatch {
            frame: Some(frame),
            ..ArtPatch::default()
        };
        let node = &record.record.node;
        let next = patch
            .apply_to(node, &self.project.swatches)
            .map_err(|e| refused("", e))?;
        if next == *node {
            return Ok(false);
        }
        let items = self.page_items_of(id);
        if let Some(frame) = &patch.frame {
            check_frame_target(frame, items)?;
        }
        check_shaped_reach(&self.at_page(id, &next), items, "/frame")?;
        self.execute_art_command(Box::new(SetArt::new(id, patch)))?;
        Ok(true)
    }
}

/// Whether `after` is `before`, a text set along a path, moved or turned
/// rigidly: its transform changes by a rotation and translation of its own
/// space (`inv(before) · after`), which leaves it exactly where it was on
/// the page. A path text is drawn along its path through the inverse of its
/// own transform (`carto_render::art_text`), so its translation is never
/// seen and a rigid change of its own space lays the same glyphs out at the
/// same page points; only a scale, shear or reflection shows. `false` for
/// another frame or kind, and when the transform is unchanged.
pub(crate) fn path_text_motion_only(before: &ArtNode, after: &ArtNode) -> bool {
    let on_path = |n: &ArtNode| {
        matches!(
            &n.kind,
            ArtKind::Text {
                frame: TextFrame::OnPath { .. },
                ..
            }
        )
    };
    if !on_path(before) || !on_path(after) || before.transform == after.transform {
        return false;
    }
    let Some(inverse) = invert(&before.transform) else {
        return false;
    };
    let [a, b, c, d, ..] = compose(&inverse, &after.transform);
    const EPS: f64 = 1e-9;
    (a - d).abs() < EPS && (b + c).abs() < EPS && (a * a + b * b - 1.0).abs() < EPS
}

/// The refusal of a change [`path_text_motion_only`] finds, at `at`.
pub(crate) fn path_text_motion_refusal(node: &ArtNode, at: &str) -> SessionError {
    invalid(
        at,
        format!(
            "text “{}” is set along a path and follows it: moving or turning it changes \
             nothing on the page; move or turn the path, or change the text's offset along it \
             (art.text.set_frame, carto art set --offset)",
            node.name
        ),
    )
}

/// `art.node.set`'s and `Session::set_art`'s check of a patch's text frame
/// (#851): a path text's path is a path on the node's page.
pub(super) fn check_patch_frame(patch: &ArtPatch, items: &[ArtNode]) -> Result<(), SessionError> {
    match &patch.frame {
        Some(frame) => check_frame_target(frame, items),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PageSize, PageSpec, RectSpec};
    use carto_core::art::VAlign;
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
            frame: None,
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

    const OVERSET: &str = "This box is one line high, so most of this sentence does not fit: \
        it is overset, kept in full and not drawn.";

    fn boxed(content: &str, w: f64, h: f64) -> TextSpec {
        TextSpec {
            font: FontSpec::new("Helvetica", 12.0),
            at_pt: [72.0, 300.0],
            frame: Some(TextFrame::Area {
                w,
                h,
                inset: 4.0,
                valign: VAlign::Top,
            }),
            ..spec(content)
        }
    }

    fn arc(s: &mut Session, page: &str) -> String {
        s.add_path(
            page,
            crate::PathSpec {
                name: Some("Arc".into()),
                subpaths: None,
                svg_d: Some("M0 120 C150 0 270 0 420 120".into()),
                at_pt: Some([85.0, 120.0]),
                fill_rule: None,
                fill: None,
                stroke: Some(Color::rgb(0x88, 0x88, 0x88).into()),
                stroke_width_pt: None,
                index: None,
            },
        )
        .unwrap()
        .node
        .id
        .to_string()
    }

    #[test]
    fn an_overset_box_is_reported_and_enlarging_it_clears_that_in_one_undo_step() {
        let (mut s, page) = session();
        let art = s
            .add_text(&page, boxed(OVERSET, 180.0, 24.0))
            .unwrap()
            .node
            .id
            .to_string();
        let layout = s.text_layout(&art).unwrap();
        assert_eq!(layout.frame, LayoutFrame::Area);
        assert!(layout.overset, "{layout:?}");
        assert!(layout.visible_line_count < layout.line_count);
        // The record's bounds are the box.
        assert_eq!(
            s.art_get(&art).unwrap().bounds_pt,
            [72.0, 300.0, 252.0, 324.0]
        );
        let before = content(&s);
        let revision = s.revision();
        s.take_change_events();
        let bigger = TextFrame::Area {
            w: 180.0,
            h: 200.0,
            inset: 4.0,
            valign: VAlign::Top,
        };
        assert!(s.set_text_frame(&art, bigger.clone()).unwrap());
        assert_eq!(s.revision(), revision + 1);
        assert_eq!(
            s.undo_label(),
            Some("Edit “This box is one line high, so most of th”")
        );
        assert_eq!(s.take_change_events().len(), 1);
        let layout = s.text_layout(&art).unwrap();
        assert!(!layout.overset, "{layout:?}");
        assert_eq!(layout.visible_line_count, layout.line_count);
        // The same frame again records nothing.
        assert!(!s.set_text_frame(&art, bigger).unwrap());
        assert_eq!(s.revision(), revision + 1);
        s.undo().unwrap();
        assert_eq!(content(&s), before);
        assert!(s.text_layout(&art).unwrap().overset);
        s.redo().unwrap();
        assert!(!s.text_layout(&art).unwrap().overset);
        // Back to point text, and through art.node.set's patch too.
        assert!(s.set_text_frame(&art, TextFrame::Point).unwrap());
        assert_eq!(s.text_layout(&art).unwrap().frame, LayoutFrame::Point);
        s.undo().unwrap();
        assert!(
            s.set_art(
                &art,
                ArtPatch {
                    frame: Some(TextFrame::Point),
                    ..ArtPatch::default()
                }
            )
            .unwrap()
        );
        s.undo().unwrap();
        assert_eq!(s.text_layout(&art).unwrap().frame, LayoutFrame::Area);
    }

    #[test]
    fn hidden_overset_text_survives_save_reopen_undo_and_redo_byte_for_byte() {
        let (mut s, page) = session();
        let path = arc(&mut s, &page);
        let content_bytes = format!("{OVERSET}\n{MULTILINGUAL}");
        let boxed_art = s
            .add_text(&page, boxed(&content_bytes, 180.0, 24.0))
            .unwrap()
            .node
            .id
            .to_string();
        let curved = s
            .add_text(
                &page,
                TextSpec {
                    at_pt: [0.0, 0.0],
                    align: Some(TextAlign::Center),
                    frame: Some(TextFrame::OnPath {
                        path: path.parse().unwrap(),
                        offset: 220.0,
                    }),
                    ..spec("Larkspur Range")
                },
            )
            .unwrap()
            .node
            .id
            .to_string();
        assert!(s.text_layout(&boxed_art).unwrap().overset);
        let curved_layout = s.text_layout(&curved).unwrap();
        assert_eq!(curved_layout.frame, LayoutFrame::OnPath);
        assert!(!curved_layout.overset, "{curved_layout:?}");
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("f.bcarto");
        s.save_package(&package).unwrap();
        let mut reopened = Session::open_package(&package).unwrap();
        assert_eq!(content(&reopened), content(&s));
        assert_eq!(
            stored(&reopened, &boxed_art).as_bytes(),
            content_bytes.as_bytes()
        );
        assert_eq!(
            reopened.text_layout(&curved).unwrap(),
            curved_layout,
            "the reopened path text is laid out the same"
        );
        // Undo and redo of a frame change keep the hidden text too.
        assert!(
            reopened
                .set_text_frame(
                    &boxed_art,
                    TextFrame::Area {
                        w: 180.0,
                        h: 300.0,
                        inset: 4.0,
                        valign: VAlign::Bottom
                    }
                )
                .unwrap()
        );
        assert_eq!(
            stored(&reopened, &boxed_art).as_bytes(),
            content_bytes.as_bytes()
        );
        reopened.undo().unwrap();
        assert_eq!(content(&reopened), content(&s));
        reopened.redo().unwrap();
        assert_eq!(
            stored(&reopened, &boxed_art).as_bytes(),
            content_bytes.as_bytes()
        );
    }

    #[test]
    fn path_text_needs_a_path_on_its_page_and_outlives_it() {
        let (mut s, page) = session();
        let path = arc(&mut s, &page);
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
        let other_page = s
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
        let elsewhere = arc(&mut s, &other_page);
        let art = s
            .add_text(&page, spec("Larkspur Range"))
            .unwrap()
            .node
            .id
            .to_string();
        let before = content(&s);
        let revision = s.revision();
        let on = |id: &str| TextFrame::OnPath {
            path: id.parse().unwrap(),
            offset: 0.0,
        };
        let problem = |e: SessionError| match e {
            SessionError::Validation(p) => (p[0].path.clone(), p[0].code.clone()),
            other => panic!("{other:?}"),
        };
        for (target, code) in [
            (rect.as_str(), "type"),
            (elsewhere.as_str(), "missing_target"),
            ("00000000-0000-0000-0000-000000000000", "missing_target"),
        ] {
            assert_eq!(
                problem(s.set_text_frame(&art, on(target)).unwrap_err()),
                ("/frame/path".to_string(), code.to_string())
            );
            assert_eq!(
                problem(
                    s.set_art(
                        &art,
                        ArtPatch {
                            frame: Some(on(target)),
                            ..ArtPatch::default()
                        }
                    )
                    .unwrap_err()
                ),
                ("/frame/path".to_string(), code.to_string())
            );
            assert_eq!(
                problem(
                    s.add_text(
                        &page,
                        TextSpec {
                            frame: Some(on(target)),
                            ..spec("x")
                        }
                    )
                    .unwrap_err()
                ),
                ("/frame/path".to_string(), code.to_string())
            );
        }
        // Bad boxes and frames on another kind name their field.
        let bad_box = TextFrame::Area {
            w: 0.0,
            h: 10.0,
            inset: 0.0,
            valign: VAlign::Top,
        };
        assert_eq!(
            problem(s.set_text_frame(&art, bad_box).unwrap_err()).0,
            "/frame/w"
        );
        assert_eq!(
            problem(s.set_text_frame(&rect, TextFrame::Point).unwrap_err()).0,
            "/art_id"
        );
        assert_eq!(
            problem(
                s.set_art(
                    &rect,
                    ArtPatch {
                        frame: Some(TextFrame::Point),
                        ..ArtPatch::default()
                    }
                )
                .unwrap_err()
            ),
            ("/frame".to_string(), "range".to_string())
        );
        assert_eq!(content(&s), before, "nothing changed");
        assert_eq!(s.revision(), revision);

        // Set along the arc; removing the arc keeps the text, overset, and
        // a page export says why; undo brings the arc and the curve back.
        assert!(s.set_text_frame(&art, on(&path)).unwrap());
        assert!(!s.text_layout(&art).unwrap().overset);
        s.remove_art(&[path.as_str()]).unwrap();
        let orphan = s.text_layout(&art).unwrap();
        assert!(orphan.overset && orphan.lines.is_empty(), "{orphan:?}");
        assert_eq!(stored(&s, &art), "Larkspur Range");
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("o.svg");
        let done = match s
            .export_page(
                &page,
                &out,
                &crate::PageExportOptions {
                    format: crate::PageExportFormat::Svg,
                    ..crate::PageExportOptions::default()
                },
                crate::JobRequest::default(),
                &mut |_| true,
            )
            .unwrap()
        {
            crate::Started::New(export) => export,
            crate::Started::Existing(r) => panic!("{r:?}"),
        };
        assert!(
            done.warnings
                .iter()
                .any(|w| w.contains("which is not on its page") && w.contains("kept")),
            "{:?}",
            done.warnings
        );
        s.undo().unwrap();
        assert!(!s.text_layout(&art).unwrap().overset);
        // A locked text refuses a frame.
        s.set_art_locked(&art, true).unwrap();
        assert!(matches!(
            s.set_text_frame(&art, TextFrame::Point),
            Err(SessionError::Locked(_))
        ));
    }

    /// #851 review: a path text follows its path, so moving, turning or
    /// aligning it alone would be an undo step that changes nothing on the
    /// page. Each is refused with nothing changed; in a selection with
    /// other nodes it is left where it is and the others move. A scale
    /// still shows and is still one step.
    #[test]
    fn moving_a_path_text_alone_is_refused_and_a_selection_moves_the_rest() {
        use crate::{AlignEdge, AlignRequest, AlignTo, TransformOp, TransformRequest};
        let (mut s, page) = session();
        let path = arc(&mut s, &page);
        let art = s
            .add_text(
                &page,
                TextSpec {
                    frame: Some(TextFrame::OnPath {
                        path: path.parse().unwrap(),
                        offset: 40.0,
                    }),
                    ..spec("Larkspur")
                },
            )
            .unwrap()
            .node
            .id
            .to_string();
        let before = content(&s);
        let revision = s.revision();
        let refused_at = |e: SessionError| match e {
            SessionError::Validation(p) => p[0].path.clone(),
            other => panic!("{other:?}"),
        };
        let mut moved = s.art_get(&art).unwrap().node.transform;
        moved[4] += 300.0;
        moved[5] += 300.0;
        assert_eq!(
            refused_at(
                s.set_art(
                    &art,
                    ArtPatch {
                        transform: Some(moved),
                        ..ArtPatch::default()
                    }
                )
                .unwrap_err()
            ),
            "/transform"
        );
        let request = |op| TransformRequest {
            art_ids: vec![art.clone()],
            op,
            origin_pt: None,
        };
        for op in [
            TransformOp::Move {
                dx_pt: 10.0,
                dy_pt: 0.0,
            },
            TransformOp::Rotate { angle_deg: 30.0 },
        ] {
            assert_eq!(
                refused_at(s.art_transform(request(op)).unwrap_err()),
                "/art_ids"
            );
        }
        let align = |ids: Vec<String>| AlignRequest {
            art_ids: ids,
            edge: AlignEdge::Left,
            to: AlignTo::Page,
            distribute: false,
        };
        assert_eq!(
            refused_at(s.art_align(align(vec![art.clone()])).unwrap_err()),
            "/art_ids"
        );
        assert_eq!(content(&s), before, "nothing changed");
        assert_eq!(s.revision(), revision);

        // With the path in the selection, the path moves (and the text with
        // it) as one step; the text node's own transform is left alone.
        let text_transform = s.art_get(&art).unwrap().node.transform;
        let bounds = s.text_layout(&art).unwrap().page_bounds_pt.unwrap();
        s.art_align(align(vec![art.clone(), path.clone()])).unwrap();
        assert_eq!(s.revision(), revision + 1);
        assert_eq!(s.art_get(&art).unwrap().node.transform, text_transform);
        let after = s.text_layout(&art).unwrap().page_bounds_pt.unwrap();
        assert!(after[0] < bounds[0] - 1.0, "{bounds:?} → {after:?}");
        s.undo().unwrap();
        assert_eq!(content(&s), before);

        // A scale changes the glyphs on the page and is one step.
        s.art_transform(request(TransformOp::Scale {
            sx: 0.5,
            sy: 0.5,
            keep_stroke_width: false,
        }))
        .unwrap();
        assert_eq!(s.revision(), revision + 3);
        let scaled = s.text_layout(&art).unwrap().page_bounds_pt.unwrap();
        assert!(scaled[3] - scaled[1] < bounds[3] - bounds[1], "{scaled:?}");
    }
}
