//! Paragraph and character styles (#867): list, add, edit and remove the
//! document's named text styles, apply one to a text or a range of it, set
//! character values on a range (or any value on the whole text), and reset
//! an override so the style's value applies again. Each edit is one undo
//! step: `AddTextStyle`, `SetTextStyle` and `RemoveTextStyle` for the
//! styles (an edit rewriting every text that uses the style in the same
//! step), `SetArt` for a text. The CLI (`carto art text-style`), the FFI
//! (`Engine.text_style_*`, `Engine.art_text_apply_style`, …) and the
//! `art.text_style.*`, `art.text.apply_style`, `art.text.set_range` and
//! `art.text.remove_override` rows all call these methods.
//!
//! The model and the cascade are `carto_core::art::text_style`'s; this
//! module resolves names, swatches and ranges, and refuses bad input at the
//! argument that holds it, changing nothing.

use carto_core::art::text_style::{
    CharBase, TextStyleError, edit_range, normalize_runs, restyle_node, validate_text_styles,
};
use carto_core::art::{
    ArtError, ArtField, ArtId, ArtKind, ArtNode, CharProps, Paint, TextAlign, TextProp, TextRun,
    TextStyle, TextStyleId, TextStyleKind,
};
use carto_core::color::{ColorValue, PaintRef};
use carto_core::command::{
    AddTextStyle, ArtPatch, FontPatch, RemoveTextStyle, SetArt, SetTextStyle, TextStylePatch,
    restyled_by,
};
use serde::{Deserialize, Serialize};

use super::{refused, text};
use crate::{Session, SessionError, ValidationProblem};

/// A new text style: its name and kind, the style it is based on (an id or
/// a name) and the properties it sets. A fill given as a swatch takes the
/// swatch's value.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TextStyleSpec {
    pub name: String,
    /// `paragraph` when absent.
    #[serde(default)]
    pub kind: Option<TextStyleKind>,
    /// The id or the name of a style of the same kind.
    #[serde(default)]
    pub based_on: Option<String>,
    /// The font family.
    #[serde(default)]
    pub font: Option<String>,
    #[serde(default)]
    pub size_pt: Option<f64>,
    #[serde(default)]
    pub weight: Option<u16>,
    #[serde(default)]
    pub italic: Option<bool>,
    #[serde(default)]
    pub tracking_pt: Option<f64>,
    /// A colour, or a document swatch whose value is copied.
    #[serde(default)]
    pub fill: Option<PaintRef>,
    /// Paragraph styles only: baseline to baseline, in points.
    #[serde(default)]
    pub leading_pt: Option<f64>,
    #[serde(default)]
    pub align: Option<TextAlign>,
    #[serde(default)]
    pub space_before_pt: Option<f64>,
    #[serde(default)]
    pub space_after_pt: Option<f64>,
    /// The left indent of every line, in points.
    #[serde(default)]
    pub indent_pt: Option<f64>,
}

/// The properties a style sets, a range takes or a whole text takes, as
/// given (#867): absent ones are not given. A fill is a colour or a
/// document swatch, whose value is copied.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct TextStyleProps {
    /// The font family.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size_pt: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub weight: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub italic: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tracking_pt: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fill: Option<PaintRef>,
    /// Paragraph: baseline to baseline, in points.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub leading_pt: Option<f64>,
    /// Paragraph.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub align: Option<TextAlign>,
    /// Paragraph: extra space above and below each paragraph, in points.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub space_before_pt: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub space_after_pt: Option<f64>,
    /// Paragraph: the left indent of every line, in points.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub indent_pt: Option<f64>,
}

impl TextStyleProps {
    /// The first paragraph property given.
    fn paragraph_prop(&self) -> Option<TextProp> {
        [
            (self.leading_pt.is_some(), TextProp::LeadingPt),
            (self.align.is_some(), TextProp::Align),
            (self.space_before_pt.is_some(), TextProp::SpaceBeforePt),
            (self.space_after_pt.is_some(), TextProp::SpaceAfterPt),
            (self.indent_pt.is_some(), TextProp::IndentPt),
        ]
        .into_iter()
        .find_map(|(given, prop)| given.then_some(prop))
    }

    fn is_empty(&self) -> bool {
        *self == TextStyleProps::default()
    }
}

/// A change to a text style: absent fields are left as they are; a
/// property given as `null` is no longer set by the style.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TextStyleUpdate {
    #[serde(default)]
    pub name: Option<String>,
    /// The id or name of the style it is based on, or `null` for none.
    #[serde(default, deserialize_with = "some")]
    pub based_on: Option<Option<String>>,
    #[serde(default, deserialize_with = "some")]
    pub font: Option<Option<String>>,
    #[serde(default, deserialize_with = "some")]
    pub size_pt: Option<Option<f64>>,
    #[serde(default, deserialize_with = "some")]
    pub weight: Option<Option<u16>>,
    #[serde(default, deserialize_with = "some")]
    pub italic: Option<Option<bool>>,
    #[serde(default, deserialize_with = "some")]
    pub tracking_pt: Option<Option<f64>>,
    #[serde(default, deserialize_with = "some")]
    pub fill: Option<Option<PaintRef>>,
    #[serde(default, deserialize_with = "some")]
    pub leading_pt: Option<Option<f64>>,
    #[serde(default, deserialize_with = "some")]
    pub align: Option<Option<TextAlign>>,
    #[serde(default, deserialize_with = "some")]
    pub space_before_pt: Option<Option<f64>>,
    #[serde(default, deserialize_with = "some")]
    pub space_after_pt: Option<Option<f64>>,
    #[serde(default, deserialize_with = "some")]
    pub indent_pt: Option<Option<f64>>,
}

/// `Some(None)` for an explicit `null`, `None` (by `default`) for absent.
fn some<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}

/// A style as `art.text_style.list` reports it: the style, its values with
/// its chain's (`resolved`), and how many texts and style runs use it
/// directly.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct TextStyleRecord {
    pub style: TextStyle,
    /// What the style sets with the styles it is based on.
    pub resolved: ResolvedStyle,
    pub text_count: usize,
    pub run_count: usize,
}

/// A style's values with its chain's: absent ones are set by no style in
/// it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, schemars::JsonSchema)]
pub struct ResolvedStyle {
    #[serde(flatten)]
    pub char: CharProps,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub leading_pt: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub align: Option<TextAlign>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub space_before_pt: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub space_after_pt: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub indent_pt: Option<f64>,
}

/// A text style a text record names: its id and name.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct TextStyleLink {
    pub id: TextStyleId,
    pub name: String,
}

/// One style run as `art.text.get` reports it: the run and the text it
/// covers.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct TextRunRecord {
    #[serde(flatten)]
    pub run: TextRun,
    pub text: String,
    /// The character style's name, when the run has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub char_style_name: Option<String>,
}

fn problem(path: &str, code: &str, message: impl Into<String>) -> SessionError {
    SessionError::Validation(vec![ValidationProblem {
        path: path.into(),
        code: code.into(),
        message: message.into(),
    }])
}

/// A refused style at its argument: `/<field>` (a property's own name,
/// `name`, `based_on`); an id problem at `at`.
fn style_problem(e: TextStyleError, at: &str) -> SessionError {
    let path = match e.field {
        "id" => at.to_string(),
        field => format!("/{field}"),
    };
    problem(&path, "range", e.message)
}

impl Session {
    /// The style `style` names: its id, or its name ignoring case. Refused
    /// at `at` when none has it.
    fn existing_text_style(&self, style: &str, at: &str) -> Result<TextStyleId, SessionError> {
        let styles = &self.project.text_styles;
        let by_id = style
            .parse::<TextStyleId>()
            .ok()
            .filter(|id| styles.iter().any(|s| s.id == *id));
        let found = by_id.or_else(|| {
            let name = style.trim().to_lowercase();
            styles
                .iter()
                .find(|s| s.name.trim().to_lowercase() == name)
                .map(|s| s.id)
        });
        found.ok_or_else(|| {
            problem(
                at,
                "missing_target",
                format!("no text style has the id or name {style:?}"),
            )
        })
    }

    fn text_style(&self, id: TextStyleId) -> &TextStyle {
        (self.project.text_styles.iter())
            .find(|s| s.id == id)
            .expect("an existing style")
    }

    /// A fill given as a colour or a swatch, as a colour value (a swatch's
    /// is copied). Refused at `/fill`.
    fn fill_value(&self, fill: &PaintRef) -> Result<ColorValue, SessionError> {
        Paint::resolve(fill, &self.project.swatches)
            .map(|p| p.value().clone())
            .map_err(|e| problem("/fill", "range", format!("fill: {e}")))
    }

    /// Count every direct use in one walk, including text in nested groups.
    fn style_uses(&self) -> std::collections::HashMap<TextStyleId, (usize, usize)> {
        let mut uses = std::collections::HashMap::new();
        for node in self
            .project
            .pages
            .iter()
            .flat_map(|p| carto_core::art::group::all_nodes(&p.items))
        {
            if let ArtKind::Text {
                paragraph_style,
                runs,
                ..
            } = &node.kind
            {
                if let Some(id) = paragraph_style {
                    uses.entry(*id).or_insert((0, 0)).0 += 1;
                }
                for id in runs.iter().filter_map(|r| r.char_style) {
                    uses.entry(id).or_insert((0, 0)).1 += 1;
                }
            }
        }
        uses
    }

    fn style_record(
        &self,
        style: &TextStyle,
        (text_count, run_count): (usize, usize),
    ) -> TextStyleRecord {
        let resolved = carto_core::art::text_style::resolve(&self.project.text_styles, style.id)
            .unwrap_or_default();
        TextStyleRecord {
            style: style.clone(),
            resolved: ResolvedStyle {
                char: resolved.char,
                leading_pt: resolved.para.leading_pt,
                align: resolved.para.align,
                space_before_pt: resolved.para.space_before_pt,
                space_after_pt: resolved.para.space_after_pt,
                indent_pt: resolved.para.indent_pt,
            },
            text_count,
            run_count,
        }
    }

    /// The document's text styles, in order.
    pub fn text_style_list(&self) -> Vec<TextStyleRecord> {
        if self.project.text_styles.is_empty() {
            return Vec::new();
        }
        let uses = self.style_uses();
        (self.project.text_styles.iter())
            .map(|s| self.style_record(s, uses.get(&s.id).copied().unwrap_or_default()))
            .collect()
    }

    /// Add a text style as one undo step ("Add text style “…”") and return
    /// its record. The name is trimmed.
    pub fn text_style_add(&mut self, spec: TextStyleSpec) -> Result<TextStyleRecord, SessionError> {
        self.terrain_writable()?;
        let based_on = match &spec.based_on {
            Some(s) => Some(self.existing_text_style(s, "/based_on")?),
            None => None,
        };
        let p = &spec;
        let style = TextStyle {
            id: TextStyleId::new(),
            name: spec.name.trim().to_string(),
            kind: spec.kind.unwrap_or(TextStyleKind::Paragraph),
            based_on,
            font: p.font.clone(),
            size_pt: p.size_pt,
            weight: p.weight,
            italic: p.italic,
            leading_pt: p.leading_pt,
            tracking_pt: p.tracking_pt,
            align: p.align,
            space_before_pt: p.space_before_pt,
            space_after_pt: p.space_after_pt,
            indent_pt: p.indent_pt,
            fill: p.fill.as_ref().map(|f| self.fill_value(f)).transpose()?,
        };
        let mut styles = self.project.text_styles.clone();
        styles.push(style.clone());
        validate_text_styles(&styles).map_err(|e| style_problem(e, "/based_on"))?;
        let id = style.id;
        self.execute_art_command(Box::new(AddTextStyle { style }))?;
        Ok(self.style_record(self.text_style(id), (0, 0)))
    }

    /// Edit a text style as one undo step ("Edit text style “…”"): every
    /// text that uses it, directly or through a style based on it, takes
    /// its new values in the same step, but for the properties it
    /// overrides. `false`, and no step, when nothing changes.
    pub fn text_style_set(
        &mut self,
        style: &str,
        update: TextStyleUpdate,
    ) -> Result<bool, SessionError> {
        self.terrain_writable()?;
        let id = self.existing_text_style(style, "/style_id")?;
        let based_on = match &update.based_on {
            Some(Some(s)) => Some(Some(self.existing_text_style(s, "/based_on")?)),
            Some(None) => Some(None),
            None => None,
        };
        let fill = match &update.fill {
            Some(Some(f)) => Some(Some(self.fill_value(f)?)),
            Some(None) => Some(None),
            None => None,
        };
        let patch = TextStylePatch {
            name: update.name.map(|n| n.trim().to_string()),
            based_on,
            font: update.font,
            size_pt: update.size_pt,
            weight: update.weight,
            italic: update.italic,
            leading_pt: update.leading_pt,
            tracking_pt: update.tracking_pt,
            align: update.align,
            space_before_pt: update.space_before_pt,
            space_after_pt: update.space_after_pt,
            indent_pt: update.indent_pt,
            fill,
        };
        let current = self.text_style(id);
        let next = patch.apply_to(current);
        if next == *current {
            return Ok(false);
        }
        let mut styles = self.project.text_styles.clone();
        if let Some(slot) = styles.iter_mut().find(|s| s.id == id) {
            *slot = next;
        }
        validate_text_styles(&styles).map_err(|e| style_problem(e, "/style_id"))?;
        // Every restyled text is valid and its glyphs stay in bounds.
        let restyled = restyled_by(&self.project, &styles, id)
            .map_err(|e| problem("/style_id", "range", e))?;
        for (art, node) in &restyled {
            text::check_shaped_reach(
                &self.at_page(*art, node),
                self.page_items_of(*art),
                "/size_pt",
            )?;
        }
        self.execute_art_command(Box::new(SetTextStyle::new(id, patch)))?;
        Ok(true)
    }

    /// Remove a text style as one undo step ("Remove text style “…”"):
    /// every text and run linked to it keeps its values and is unlinked;
    /// Undo relinks them. Refused while another style is based on it.
    pub fn text_style_remove(&mut self, style: &str) -> Result<(), SessionError> {
        self.terrain_writable()?;
        let id = self.existing_text_style(style, "/style_id")?;
        let children: Vec<String> = (self.project.text_styles.iter())
            .filter(|s| s.based_on == Some(id))
            .map(|s| format!("“{}”", s.name))
            .collect();
        if !children.is_empty() {
            return Err(problem(
                "/style_id",
                "range",
                format!(
                    "text style “{}” cannot be removed while {} based on it; base {} on another \
                     style or remove {} first",
                    self.text_style(id).name,
                    children.join(", "),
                    if children.len() == 1 { "it" } else { "them" },
                    if children.len() == 1 { "it" } else { "them" },
                ),
            ));
        }
        self.execute_art_command(Box::new(RemoveTextStyle::new(id)))?;
        Ok(())
    }

    /// Delete a style only when unused, or explicitly reassign all of its users.
    pub fn text_style_delete(
        &mut self,
        style: &str,
        replacement: Option<&str>,
    ) -> Result<(), SessionError> {
        if let Some(to) = replacement {
            return self.text_style_replace(style, to);
        }
        self.terrain_writable()?;
        let id = self.existing_text_style(style, "/style_id")?;
        let (texts, runs) = self.style_uses().get(&id).copied().unwrap_or_default();
        if texts > 0
            || runs > 0
            || self
                .project
                .text_styles
                .iter()
                .any(|other| other.based_on == Some(id))
        {
            return Err(problem(
                "/replacement",
                "in_use",
                "Choose a replacement for this style's users, or cancel.",
            ));
        }
        self.text_style_remove(style)
    }

    /// Replace direct users and derived styles before deleting the original, in one undo step.
    pub fn text_style_replace(
        &mut self,
        style: &str,
        replacement: &str,
    ) -> Result<(), SessionError> {
        self.terrain_writable()?;
        let id = self.existing_text_style(style, "/style_id")?;
        let to = self.existing_text_style(replacement, "/replacement")?;
        let (_, nodes) = RemoveTextStyle::replacement_state(self.project(), id, to)
            .map_err(|e| problem("/replacement", "style", e.to_string()))?;
        for (art, next) in nodes {
            text::check_shaped_reach(
                &self.at_page(art, &next),
                self.page_items_of(art),
                "/replacement",
            )?;
        }
        self.execute_art_command(Box::new(RemoveTextStyle::replacing(id, to)))
    }

    /// The text node `art_id`, unlocked: its id and node. Another kind is
    /// refused at `/art_id`.
    fn styled_text(&self, art_id: &str) -> Result<(ArtId, ArtNode), SessionError> {
        self.terrain_writable()?;
        let record = self.text_get(art_id)?;
        let id = record.record.node.id;
        self.check_art_unlocked(id)?;
        if !matches!(record.record.node.kind, ArtKind::Text { .. }) {
            return Err(problem(
                "/art_id",
                "type",
                format!("artwork “{}” is not text", record.record.node.name),
            ));
        }
        Ok((id, record.record.node))
    }

    /// Commit text `id` becoming `next` (its style fields and values) as
    /// one undo step through `SetArt`; `false`, and no step, when nothing
    /// changes.
    fn commit_styled(&mut self, id: ArtId, next: ArtNode) -> Result<bool, SessionError> {
        let node = self.project.art(id).expect("an existing text");
        if next == *node {
            return Ok(false);
        }
        let ArtKind::Text {
            font,
            align,
            tracking_pt,
            paragraph_style,
            overrides,
            runs,
            leading_pt,
            space_before_pt,
            space_after_pt,
            indent_pt,
            ..
        } = &next.kind
        else {
            unreachable!("text")
        };
        let fill = next.appearance.fill_paint().map(|p| p.value().clone());
        let fill_changed = node.appearance.fill_paint().map(|p| p.value()) != fill.as_ref();
        let patch = ArtPatch {
            font: Some(FontPatch {
                family: Some(font.family.clone()),
                size_pt: Some(font.size_pt),
                weight: Some(font.weight),
                italic: Some(font.italic),
            }),
            align: Some(*align),
            tracking_pt: Some(*tracking_pt),
            fill: fill_changed.then(|| fill.map(PaintRef::Value)),
            paragraph_style: Some(*paragraph_style),
            overrides: Some(overrides.clone()),
            runs: Some(runs.clone()),
            leading_pt: Some(*leading_pt),
            space_before_pt: Some(*space_before_pt),
            space_after_pt: Some(*space_after_pt),
            indent_pt: Some(*indent_pt),
            ..ArtPatch::default()
        };
        let patched = patch
            .apply_to(node, &self.project.swatches)
            .map_err(|e| refused("", e))?;
        text::check_shaped_reach(
            &self.at_page(id, &patched),
            self.page_items_of(id),
            "/art_id",
        )?;
        self.execute_art_command(Box::new(SetArt::new(id, patch)))?;
        Ok(true)
    }

    /// Apply a style to a text as one undo step. A paragraph style is the
    /// whole text's: it takes every value the style sets, its overrides
    /// cleared (`range` is refused). A character style is set on `range`
    /// (bytes of the content on character boundaries; all of it when
    /// absent): the runs there drop their own character values and
    /// overrides and take the style's, the paragraph's for what it does not
    /// set. `style` `None` unlinks the text's paragraph style (without
    /// `range`) or the character styles in `range`, each keeping its
    /// values. `false`, and no step, when nothing changes.
    pub fn text_apply_style(
        &mut self,
        art_id: &str,
        style: Option<&str>,
        range: Option<[usize; 2]>,
    ) -> Result<bool, SessionError> {
        self.text_apply_style_with_overrides(art_id, style, range, false)
    }

    /// Apply a named style, optionally retaining the selection's local formatting.
    /// An unlinked run's explicit values become overrides on its first style.
    /// A linked run retains only its overrides, never values inherited from the old style.
    pub fn text_apply_style_with_overrides(
        &mut self,
        art_id: &str,
        style: Option<&str>,
        range: Option<[usize; 2]>,
        keep_overrides: bool,
    ) -> Result<bool, SessionError> {
        self.terrain_writable()?;
        let (id, node) = self.styled_text(art_id)?;
        let style = match style {
            Some(s) => Some(self.existing_text_style(s, "/style_id")?),
            None => None,
        };
        let kind = style.map(|s| self.text_style(s).kind);
        let mut next = node.clone();
        let base = CharBase::of(&node).expect("text");
        let ArtKind::Text {
            content,
            paragraph_style,
            overrides,
            runs,
            ..
        } = &mut next.kind
        else {
            unreachable!("text")
        };
        let whole = [0, content.len()];
        let at_range = |e: ArtError| match e.field {
            ArtField::RunsRange => problem("/range", "range", e.message),
            _ => refused("", e),
        };
        match (kind, range) {
            (Some(TextStyleKind::Paragraph), Some(_)) => {
                return Err(problem(
                    "/range",
                    "range",
                    "a paragraph style is applied to the whole text; give no range",
                ));
            }
            (Some(TextStyleKind::Paragraph), None) => {
                *paragraph_style = style;
                if !keep_overrides {
                    overrides.clear();
                }
            }
            (None, None) => {
                *paragraph_style = None;
                overrides.clear();
            }
            (Some(TextStyleKind::Character) | None, range) => {
                let range = range.unwrap_or(whole);
                let edited = edit_range(content, runs, range, |r| {
                    if style.is_some() && keep_overrides {
                        if r.char_style.is_none() {
                            r.overrides = r.props.set_props();
                        }
                    } else if style.is_some() {
                        r.props = CharProps::default();
                        r.overrides.clear();
                    } else {
                        r.overrides.clear();
                    }
                    r.char_style = style;
                })
                .map_err(at_range)?;
                *runs = normalize_runs(content, edited, &base).map_err(at_range)?;
            }
        }
        let next = self.restyled(next)?;
        self.commit_styled(id, next)
    }

    /// `node` with the document's styles applied ([`restyle_node`]).
    fn restyled(&self, node: ArtNode) -> Result<ArtNode, SessionError> {
        match restyle_node(&node, &self.project.text_styles) {
            Ok(Some(next)) => Ok(next),
            Ok(None) => {
                node.validate().map_err(|e| refused("", e))?;
                Ok(node)
            }
            Err(e) => Err(refused("", e)),
        }
    }

    /// Set values on a text as one undo step. With `range` (bytes of the
    /// content on character boundaries), the character values given are
    /// set on that part of it, splitting and merging its style runs; a run
    /// in a character style keeps them as overrides. Without, the values
    /// given (paragraph ones too) are the whole text's; a text in a
    /// paragraph style keeps them as overrides. `false`, and no step, when
    /// nothing changes. A paragraph value with a range is refused at its
    /// field.
    pub fn text_set_range(
        &mut self,
        art_id: &str,
        range: Option<[usize; 2]>,
        props: TextStyleProps,
    ) -> Result<bool, SessionError> {
        let (id, node) = self.styled_text(art_id)?;
        if props.is_empty() {
            return Ok(false);
        }
        let fill = props
            .fill
            .as_ref()
            .map(|f| self.fill_value(f))
            .transpose()?;
        let Some(range) = range else {
            // The whole text: an edit `SetArt` marks as overrides.
            let font = FontPatch {
                family: props.font.clone(),
                size_pt: props.size_pt,
                weight: props.weight,
                italic: props.italic,
            };
            let patch = ArtPatch {
                font: (!font.is_empty()).then_some(font),
                align: props.align,
                tracking_pt: props.tracking_pt,
                fill: fill.map(|v| Some(PaintRef::Value(v))),
                leading_pt: props.leading_pt.map(Some),
                space_before_pt: props.space_before_pt,
                space_after_pt: props.space_after_pt,
                indent_pt: props.indent_pt,
                ..ArtPatch::default()
            };
            // Refused at the argument: `size_pt`, not the font's field.
            let next =
                patch
                    .apply_to(&node, &self.project.swatches)
                    .map_err(|e| match e.field {
                        ArtField::FontFamily => problem("/font", "range", e.message),
                        ArtField::FontSizePt => problem("/size_pt", "range", e.message),
                        ArtField::FontWeight => problem("/weight", "range", e.message),
                        _ => refused("", e),
                    })?;
            if next == node {
                return Ok(false);
            }
            text::check_shaped_reach(&self.at_page(id, &next), self.page_items_of(id), "/size_pt")?;
            self.execute_art_command(Box::new(SetArt::new(id, patch)))?;
            return Ok(true);
        };
        if let Some(prop) = props.paragraph_prop() {
            return Err(problem(
                &format!("/{}", prop.name()),
                "range",
                format!(
                    "{} is a paragraph value: it is the whole text's; give no range",
                    prop.name()
                ),
            ));
        }
        let given = CharProps {
            font: props.font.clone(),
            size_pt: props.size_pt,
            weight: props.weight,
            italic: props.italic,
            tracking_pt: props.tracking_pt,
            fill,
        };
        given
            .validate()
            .map_err(|e| problem(&format!("/{}", e.prop.name()), "range", e.message))?;
        let mut next = node.clone();
        let base = CharBase::of(&node).expect("text");
        let ArtKind::Text { content, runs, .. } = &mut next.kind else {
            unreachable!("text")
        };
        let at_range = |e: ArtError| match e.field {
            ArtField::RunsRange => problem("/range", "range", e.message),
            _ => refused("", e),
        };
        let set = given.set_props();
        let edited = edit_range(content, runs, range, |r| {
            r.props.overlay(&given);
            if r.char_style.is_some() {
                for prop in &set {
                    if !r.overrides.contains(prop) {
                        r.overrides.push(*prop);
                    }
                }
            }
        })
        .map_err(at_range)?;
        *runs = normalize_runs(content, edited, &base).map_err(at_range)?;
        next.validate().map_err(|e| refused("", e))?;
        self.commit_styled(id, next)
    }

    /// Reset an override as one undo step: `prop` is no longer the text's
    /// own (without `range`) or the runs' in `range`, and takes its style's
    /// value again; a run without a character style takes the paragraph's.
    /// `false`, and no step, when nothing was overridden. Without `range`
    /// the text must have a paragraph style (refused at `/art_id`); with
    /// one, `prop` must be a character property (refused at `/property`).
    pub fn text_reset_override(
        &mut self,
        art_id: &str,
        prop: TextProp,
        range: Option<[usize; 2]>,
    ) -> Result<bool, SessionError> {
        let (id, node) = self.styled_text(art_id)?;
        let mut next = node.clone();
        let base = CharBase::of(&node).expect("text");
        let ArtKind::Text {
            content,
            paragraph_style,
            overrides,
            runs,
            ..
        } = &mut next.kind
        else {
            unreachable!("text")
        };
        match range {
            None => {
                if paragraph_style.is_none() {
                    return Err(problem(
                        "/art_id",
                        "range",
                        format!(
                            "text “{}” has no paragraph style to take {prop} from; give a range \
                             to reset a style run's value",
                            node.name
                        ),
                    ));
                }
                if !overrides.contains(&prop) {
                    return Ok(false);
                }
                overrides.retain(|p| *p != prop);
            }
            Some(range) => {
                if prop.is_paragraph() {
                    return Err(problem(
                        "/property",
                        "range",
                        format!("{prop} is a paragraph value; reset it without a range"),
                    ));
                }
                let at_range = |e: ArtError| match e.field {
                    ArtField::RunsRange => problem("/range", "range", e.message),
                    _ => refused("", e),
                };
                let edited = edit_range(content, runs, range, |r| {
                    r.overrides.retain(|p| *p != prop);
                    r.props.take(prop, &CharProps::default());
                })
                .map_err(at_range)?;
                *runs = normalize_runs(content, edited, &base).map_err(at_range)?;
            }
        }
        let next = self.restyled(next)?;
        self.commit_styled(id, next)
    }
}

/// `art.node.set`'s and `Session::set_art`'s refusal of the style fields
/// (#867), which the text style methods set with their values.
pub(super) fn refuse_style_fields(patch: &ArtPatch) -> Result<(), SessionError> {
    let field = [
        (patch.paragraph_style.is_some(), "paragraph_style"),
        (patch.overrides.is_some(), "overrides"),
        (patch.runs.is_some(), "runs"),
    ]
    .into_iter()
    .find_map(|(given, field)| given.then_some(field));
    match field {
        Some(field) => Err(problem(
            &format!("/{field}"),
            "range",
            format!(
                "a text's {field} is set with its values by art.text.apply_style, \
                 art.text.set_range and art.text.remove_override (carto art text-style)"
            ),
        )),
        None => Ok(()),
    }
}

#[cfg(test)]
#[path = "text_style_tests.rs"]
mod tests;
