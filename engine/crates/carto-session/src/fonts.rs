//! Fonts in a document (#862): which fonts its text asks for and what they
//! are set in, replacing one family with another, and turning text into
//! outlines.
//!
//! - [`Session::font_report`] (`art.font_report.get`, `carto fonts
//!   report`): one [`FontUse`] per requested font (family, weight and
//!   italic) of the drawn text on every page, with the faces its glyphs are
//!   actually set in ([`carto_render::font_report`]), the text nodes using
//!   it, its missing glyphs and whether a PDF can embed it. Its
//!   [`FontStatus`] tells a substituted family, a fallback run (characters
//!   the face lacks, drawn from another installed face; not a substitution,
//!   #845) and a missing glyph apart. The lists are capped so the report
//!   fits the agent's 8192-byte result, and say how much was left out.
//! - [`Session::replace_font`] (`art.text.set_family`, `carto fonts
//!   replace`): every unlocked text in one family set in another, as one
//!   undo step; with `preview` it reports the texts it would change and
//!   their substitution state after, and commits nothing.
//! - [`Session::outline_text`] (`art.text_outline.add`, `carto art
//!   outline`): each text's glyphs as one compound path directly above it,
//!   the text hidden and kept, as one undo step ("Outline text"). The path
//!   has the text's transform and fill, so it draws what the text drew,
//!   without a font; a text inside a group (#855) is outlined in that
//!   group. One compound path per text, not a group of glyph paths. A
//!   text with glyphs in a face that has no outlines (colour emoji) is
//!   refused: its outline would leave them out.
//!
//! The report lists artwork text only. A map frame's labels ask for their
//! font through their layer's label style (`font.family`), which
//! `art.text.set_family` does not change; a PDF exported with the `refuse`
//! font policy names a label's frame and layer and points at the layer's
//! style instead (`carto_render::font_report::MapText`).

use carto_core::art::group::{all_nodes, visible_nodes};
use carto_core::art::path::MAX_PATH_NODES;
use carto_core::art::{ArtId, ArtKind, ArtNode, FillRule, MAX_NAME_BYTES};
use carto_core::command::{AddArt, ArtPatch, FontPatch, ReparentArt, SetArt};
use carto_render::font_report::{Embeddability, FaceRole, FaceUse, TextFonts, node_fonts};
use serde::{Deserialize, Serialize};

use crate::{Session, SessionError, ValidationProblem};

/// The most text nodes a [`FontUse`] lists.
pub const MAX_REPORT_OBJECTS: usize = 16;
/// The most faces a [`FontUse`] lists.
pub const MAX_REPORT_FACES: usize = 8;
/// The most bytes a [`FontReport`] takes as JSON: fonts past it are left
/// out (and counted), so `art.font_report.get` stays within the agent's
/// 8192-byte result with its envelope.
pub const MAX_REPORT_BYTES: usize = 7168;
/// The most texts a [`FontReplacement`] lists.
pub const MAX_REPLACEMENT_TEXTS: usize = 32;

/// A font as text asks for it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, schemars::JsonSchema)]
pub struct RequestedFont {
    pub family: String,
    pub weight: u16,
    pub italic: bool,
}

impl RequestedFont {
    pub(crate) fn from_use(text: &TextFonts) -> Option<Self> {
        Some(Self {
            family: text.requested_family.clone()?,
            weight: text.weight,
            italic: text.italic,
        })
    }
}

/// How a requested font is set, worst first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FontStatus {
    /// The family is not installed: the text is set in another family.
    Substituted,
    /// Some characters no installed font has; they print as placeholders.
    MissingGlyphs,
    /// The family is installed; characters it lacks are set in another
    /// installed face (not a substitution).
    Fallback,
    /// Every glyph is in the requested family.
    Ok,
}

/// One requested font of the document and how it is set.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct FontUse {
    pub requested: RequestedFont,
    /// Its worst case over the texts using it; `substituted` and
    /// `missing_glyphs` say each on its own.
    pub status: FontStatus,
    /// The family the text is set in: the requested one, or the system's
    /// fallback when it is not installed.
    pub resolved_family: Option<String>,
    pub substituted: bool,
    /// The faces glyphs are set in (family and PostScript name), with the
    /// characters each sets: at most [`MAX_REPORT_FACES`].
    pub resolved: Vec<FaceUse>,
    pub truncated_faces: usize,
    /// The text nodes asking for it: at most [`MAX_REPORT_OBJECTS`].
    pub objects: Vec<ArtId>,
    pub truncated_objects: usize,
    /// Glyphs no installed font has, over every text using it.
    pub missing_glyphs: usize,
    /// Their distinct characters (at most 24).
    pub missing_characters: String,
    /// Whether a PDF can embed every face it is set in.
    pub embeddable: bool,
}

/// [`Session::font_report`]: every requested font of the document's drawn
/// text, worst first.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct FontReport {
    pub fonts: Vec<FontUse>,
    /// Fonts left out to keep the report within [`MAX_REPORT_BYTES`]:
    /// the last ones, those set best.
    pub truncated_fonts: usize,
    /// How many text nodes were read: the visible, filled artwork text of
    /// every page (hidden text draws nothing and needs no font; map
    /// frames' labels are not listed).
    pub text_count: usize,
}

/// `art.text.set_family`'s request: replace one family with another.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FontReplaceSpec {
    /// The family to replace, compared ignoring ASCII case and surrounding
    /// whitespace.
    pub from_family: String,
    /// The family to set instead, as the system names it.
    pub to_family: String,
    /// Only the texts of this page (an id); every page when absent.
    #[serde(default)]
    pub page_id: Option<String>,
    /// Report what would change without changing anything.
    #[serde(default)]
    pub preview: bool,
}

/// One text a font replacement changes (or would change).
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct ReplacedText {
    pub art_id: ArtId,
    pub name: String,
    /// The family it is set in after the replacement.
    pub resolved_family: Option<String>,
    /// Whether the new family is substituted (not installed).
    pub substituted: bool,
}

/// What [`Session::replace_font`] changed, or with `preview` would change.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct FontReplacement {
    pub preview: bool,
    /// Whether the change was committed (one undo step); never with
    /// `preview`, nor when no text changes.
    pub committed: bool,
    pub from_family: String,
    pub to_family: String,
    /// At most [`MAX_REPLACEMENT_TEXTS`].
    pub texts: Vec<ReplacedText>,
    pub truncated_texts: usize,
    /// Texts in the family that are locked and left as they are: at most
    /// [`MAX_REPLACEMENT_TEXTS`].
    pub locked: Vec<ArtId>,
    pub truncated_locked: usize,
}

/// One text [`Session::outline_text`] outlined.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct OutlinedText {
    /// The text, now hidden.
    pub text_id: ArtId,
    /// The compound path directly above it.
    pub outline_id: ArtId,
    pub subpath_count: usize,
    pub node_count: usize,
}

/// [`Session::outline_text`]'s result.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct TextOutlines {
    pub outlined: Vec<OutlinedText>,
}

fn problem(path: &str, code: &str, message: impl Into<String>) -> SessionError {
    SessionError::Validation(vec![ValidationProblem {
        path: path.into(),
        code: code.into(),
        message: message.into(),
    }])
}

fn status(fonts: &TextFonts) -> FontStatus {
    if fonts.substituted {
        FontStatus::Substituted
    } else if fonts.missing_glyphs > 0 {
        FontStatus::MissingGlyphs
    } else if fonts.faces.iter().any(|f| f.role == FaceRole::Fallback) {
        FontStatus::Fallback
    } else {
        FontStatus::Ok
    }
}

/// `into` with the characters of `more` it lacks, up to 24.
fn merge_sample(into: &mut String, more: &str) {
    for c in more.chars() {
        if into.chars().count() >= carto_render::font_report::MAX_SAMPLE_CHARS {
            return;
        }
        if !into.contains(c) {
            into.push(c);
        }
    }
}

/// `name` and a suffix, cut on a character boundary to a valid name.
fn suffixed(name: &str, suffix: &str) -> String {
    let mut base = name.to_string();
    while base.len() + suffix.len() > MAX_NAME_BYTES {
        base.pop();
    }
    format!("{base}{suffix}")
}

impl Session {
    /// The fonts of the document's text (see the module documentation):
    /// one [`FontUse`] per requested font, worst status first.
    pub fn font_report(&self) -> FontReport {
        let mut fonts: Vec<FontUse> = Vec::new();
        let mut text_count = 0;
        for page in &self.project.pages {
            // Drawn text anywhere in the page's tree (#855), at its page
            // transform, as the page compiler lays it out.
            for node in visible_nodes(&page.items) {
                if node.appearance.fill_paint().is_none() {
                    continue;
                }
                if !matches!(node.kind, ArtKind::Text { .. }) {
                    continue;
                }
                text_count += 1;
                let placed = self.at_page(node.id, node);
                let mut counted = std::collections::BTreeSet::new();
                for text in carto_render::font_report::node_font_uses(&placed, &page.items) {
                    let Some(requested) = RequestedFont::from_use(&text) else {
                        continue;
                    };
                    let first_use = counted.insert(requested.clone());
                    let at = match fonts.iter().position(|f| f.requested == requested) {
                        Some(i) => i,
                        None => {
                            fonts.push(FontUse {
                                requested,
                                status: FontStatus::Ok,
                                resolved_family: text.resolved_family.clone(),
                                substituted: text.substituted,
                                resolved: Vec::new(),
                                truncated_faces: 0,
                                objects: Vec::new(),
                                truncated_objects: 0,
                                missing_glyphs: 0,
                                missing_characters: String::new(),
                                embeddable: true,
                            });
                            fonts.len() - 1
                        }
                    };
                    let entry = &mut fonts[at];
                    entry.status = entry.status.min(status(&text));
                    entry.substituted |= text.substituted;
                    if first_use {
                        if entry.objects.len() < MAX_REPORT_OBJECTS {
                            entry.objects.push(node.id);
                        } else {
                            entry.truncated_objects += 1;
                        }
                    }
                    entry.missing_glyphs += text.missing_glyphs;
                    merge_sample(&mut entry.missing_characters, &text.missing_characters);
                    for face in text.faces {
                        entry.embeddable &= face.embeddable == Embeddability::Embeddable;
                        match (entry.resolved.iter_mut()).find(|f| {
                            f.postscript_name == face.postscript_name
                                && f.family == face.family
                                && f.role == face.role
                        }) {
                            Some(known) => {
                                known.glyphs += face.glyphs;
                                merge_sample(&mut known.characters, &face.characters);
                            }
                            None => entry.resolved.push(face),
                        }
                    }
                }
            }
        }
        for entry in &mut fonts {
            entry.resolved.sort_by_key(|f| f.role);
            if entry.resolved.len() > MAX_REPORT_FACES {
                entry.truncated_faces = entry.resolved.len() - MAX_REPORT_FACES;
                entry.resolved.truncate(MAX_REPORT_FACES);
            }
        }
        fonts.sort_by(|a, b| {
            (a.status, a.requested.family.to_lowercase(), &a.requested).cmp(&(
                b.status,
                b.requested.family.to_lowercase(),
                &b.requested,
            ))
        });
        let mut report = FontReport {
            fonts,
            truncated_fonts: 0,
            text_count,
        };
        // Keep the worst fonts that fit.
        let size = |r: &FontReport| serde_json::to_vec(r).map_or(usize::MAX, |v| v.len());
        while report.fonts.len() > 1 && size(&report) > MAX_REPORT_BYTES {
            report.fonts.pop();
            report.truncated_fonts += 1;
        }
        report
    }

    /// Set every unlocked text in `spec.from_family` (on one page, or all)
    /// in `spec.to_family`, as one undo step; with `spec.preview`, only
    /// report which texts would change and how they would be set. Locked
    /// texts are left as they are and listed. Nothing is committed when no
    /// text changes. An empty or invalid family is refused at
    /// `/from_family` or `/to_family`, an unknown page at `/page_id`.
    pub fn replace_font(
        &mut self,
        spec: &FontReplaceSpec,
    ) -> Result<FontReplacement, SessionError> {
        let from = spec.from_family.trim();
        if from.is_empty() {
            return Err(problem(
                "/from_family",
                "range",
                "name the family to replace",
            ));
        }
        let to = spec.to_family.trim().to_string();
        if !carto_core::art::is_valid_name(&to) {
            return Err(problem(
                "/to_family",
                "range",
                format!("font family {to:?} must be 1–{MAX_NAME_BYTES} bytes of printable text"),
            ));
        }
        let page = spec
            .page_id
            .as_deref()
            .map(|id| self.existing_page(id))
            .transpose()?;
        let patch = ArtPatch {
            font: Some(FontPatch {
                family: Some(to.clone()),
                ..FontPatch::default()
            }),
            ..ArtPatch::default()
        };
        let mut changes: Vec<(ArtId, ReplacedText)> = Vec::new();
        let mut locked = Vec::new();
        for p in (self.project.pages.iter()).filter(|p| page.is_none_or(|id| p.id == id)) {
            // Text anywhere in the page's tree (#855).
            for node in all_nodes(&p.items) {
                let ArtKind::Text { font, .. } = &node.kind else {
                    continue;
                };
                if !font.family.trim().eq_ignore_ascii_case(from) {
                    continue;
                }
                // Locked itself or inside a locked group.
                if self.project.effective_lock(node.id).is_some() {
                    locked.push(node.id);
                    continue;
                }
                let next = patch
                    .apply_to(node, &self.project.swatches)
                    .map_err(|e| problem("/to_family", "range", e.message))?;
                if next == *node {
                    continue;
                }
                // The new face's glyphs stay within the extent bound.
                let placed = self.at_page(node.id, &next);
                crate::art::check_shaped_reach(&placed, &p.items, "/to_family")?;
                let layout = carto_render::art_text::layout(&placed, &p.items);
                changes.push((
                    node.id,
                    ReplacedText {
                        art_id: node.id,
                        name: node.name.clone(),
                        resolved_family: layout.as_ref().and_then(|l| l.resolved_family.clone()),
                        substituted: layout.is_some_and(|l| l.substituted),
                    },
                ));
            }
        }
        let committed = !spec.preview && !changes.is_empty();
        if committed {
            let ids: Vec<ArtId> = changes.iter().map(|(id, _)| *id).collect();
            self.history.transaction(
                &mut self.project,
                format!("Replace font “{from}” with “{to}”"),
                |h, p| {
                    for id in &ids {
                        h.execute(p, Box::new(SetArt::new(*id, patch.clone())))?;
                    }
                    Ok::<_, SessionError>(())
                },
            )?;
        }
        let mut texts: Vec<ReplacedText> = changes.into_iter().map(|(_, t)| t).collect();
        let truncated_texts = texts.len().saturating_sub(MAX_REPLACEMENT_TEXTS);
        texts.truncate(MAX_REPLACEMENT_TEXTS);
        let truncated_locked = locked.len().saturating_sub(MAX_REPLACEMENT_TEXTS);
        locked.truncate(MAX_REPLACEMENT_TEXTS);
        Ok(FontReplacement {
            preview: spec.preview,
            committed,
            from_family: from.to_string(),
            to_family: to,
            texts,
            truncated_texts,
            locked,
            truncated_locked,
        })
    }

    /// Turn each text of `art_ids` into one compound path of its glyph
    /// outlines directly above it, with its transform and fill, and hide
    /// the text, all as one undo step ("Outline text"); see the module
    /// documentation. A repeated id counts once. Nothing changes when any
    /// id is missing, locked, hidden, not text, draws nothing (no fill, no
    /// glyph with an outline), draws a glyph of a face without outlines
    /// (colour emoji, which the outline would leave out) or outlines to
    /// more than `MAX_PATH_NODES` nodes; an empty list changes nothing.
    pub fn outline_text(&mut self, art_ids: &[&str]) -> Result<TextOutlines, SessionError> {
        let mut planned: Vec<(ArtId, ArtNode)> = Vec::new();
        for art_id in art_ids {
            let record = self.art_get(art_id)?;
            let node = &record.node;
            if planned.iter().any(|(id, _)| *id == node.id) {
                continue;
            }
            if !matches!(node.kind, ArtKind::Text { .. }) {
                return Err(problem(
                    "/art_ids",
                    "type",
                    format!(
                        "artwork “{}” is a {}, not text; only text is outlined",
                        node.name,
                        node.kind.noun()
                    ),
                ));
            }
            // Locked itself or inside a locked group (#855).
            self.check_art_unlocked(node.id)?;
            let empty = |why: &str| {
                problem(
                    "/art_ids",
                    "range",
                    format!("text “{}” {why}, so it has no outlines", node.name),
                )
            };
            if !self.project.effectively_visible(node.id) {
                return Err(empty("is hidden"));
            }
            if node.appearance.fill_paint().is_none() {
                return Err(empty("has no fill"));
            }
            // At its page transform (#855): a path text's glyphs are laid
            // out along its path through it.
            let placed = self.at_page(node.id, node);
            let items = self.page_items_of(node.id);
            // A colour (emoji) or bitmap face has no outlines: outlining
            // would leave its glyphs out and hide them with the text.
            if let Some(fonts) = node_fonts(&placed, items)
                && let Some(face) = (fonts.faces.iter())
                    .find(|f| f.glyphs > 0 && f.embeddable == Embeddability::NoOutlines)
            {
                let partly = if (fonts.faces.iter())
                    .any(|f| f.glyphs > 0 && f.embeddable != Embeddability::NoOutlines)
                {
                    " partly"
                } else {
                    ""
                };
                return Err(problem(
                    "/art_ids",
                    "range",
                    format!(
                        "text “{}” is set{partly} in “{}”, whose glyphs are colour images with \
                         no outlines, which outlining would leave out; remove those characters \
                         ({}) or set the text in another font",
                        node.name, face.family, face.characters
                    ),
                ));
            }
            // `None` only for another kind, which is refused above.
            let subpaths =
                carto_render::text_outline::text_outline(&placed, items).unwrap_or_default();
            if subpaths.is_empty() {
                return Err(empty("draws no glyph with an outline"));
            }
            let nodes: usize = subpaths.iter().map(|s| s.nodes.len()).sum();
            if nodes > MAX_PATH_NODES {
                return Err(problem(
                    "/art_ids",
                    "range",
                    format!(
                        "text “{}” outlines to {nodes} path nodes; a path holds at most \
                         {MAX_PATH_NODES}: outline a shorter text",
                        node.name
                    ),
                ));
            }
            let mut outline = ArtNode::new(
                suffixed(&node.name, " outlines"),
                ArtKind::Path {
                    subpaths,
                    fill_rule: FillRule::Nonzero,
                },
            );
            // Added at the page's top level at the text's page transform,
            // then moved beside the text when it is in a group.
            outline.transform = placed.transform;
            outline.appearance = node.appearance.clone();
            outline.validate().map_err(|e| {
                problem(
                    "/art_ids",
                    "range",
                    format!("text “{}” cannot be outlined: {}", node.name, e.message),
                )
            })?;
            planned.push((node.id, outline));
        }
        if planned.is_empty() {
            return Ok(TextOutlines {
                outlined: Vec::new(),
            });
        }
        let hide = ArtPatch {
            visible: Some(false),
            ..ArtPatch::default()
        };
        let outlined = self
            .history
            .transaction(&mut self.project, "Outline text", |h, p| {
                let mut outlined = Vec::new();
                for (text, outline) in &planned {
                    let at = p
                        .art_location(*text)
                        .ok_or_else(|| SessionError::ArtNotFound(text.to_string()))?;
                    let ArtKind::Path { subpaths, .. } = &outline.kind else {
                        unreachable!("an outline is a path");
                    };
                    outlined.push(OutlinedText {
                        text_id: *text,
                        outline_id: outline.id,
                        subpath_count: subpaths.len(),
                        node_count: subpaths.iter().map(|s| s.nodes.len()).sum(),
                    });
                    // Directly above the text among its siblings: on the
                    // page, or in its group (#855), which keeps it where it
                    // is on the page (`ReparentArt`).
                    let parent = at.parent();
                    h.execute(
                        p,
                        Box::new(AddArt {
                            page: at.page,
                            node: outline.clone(),
                            index: parent.is_none().then_some(at.index + 1),
                        }),
                    )?;
                    if parent.is_some() {
                        h.execute(
                            p,
                            Box::new(ReparentArt::new(outline.id, parent, Some(at.index + 1))),
                        )?;
                    }
                    h.execute(p, Box::new(SetArt::new(*text, hide.clone())))?;
                }
                Ok::<_, SessionError>(outlined)
            })?;
        Ok(TextOutlines { outlined })
    }
}

#[cfg(test)]
mod tests;
