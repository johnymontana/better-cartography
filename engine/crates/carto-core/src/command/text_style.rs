//! Paragraph and character style commands (#867). Each is one undo step
//! that stores what `apply` displaced, so `revert` puts back exactly what
//! was there: the style, and every text node it rewrote, whole.
//!
//! A text set in a style holds the style's values (`art::text_style`).
//! [`SetTextStyle`] rewrites every text that uses the style, directly or
//! through a style based on it, in the same step, but for the properties
//! each lists as overrides; [`RemoveTextStyle`] unlinks them, each keeping
//! the values it had. Both rewrite a locked node's text too: a lock refuses
//! edits of the node itself, while the style is the document's (as a
//! swatch is, `command::color`). Every command reports the document facet
//! [`ChangeFacet::Document`], plus [`ChangeFacet::Page`] when it rewrote a
//! text.

use serde::{Deserialize, Serialize};

use super::art::double_option;
use super::{ChangeFacet, ChangeSet, Command, CommandError};
use crate::art::text_style::{node_uses, restyle_node, unlink_node, validate_text_styles};
use crate::art::{ArtId, ArtKind, ArtNode, Page, TextAlign, TextStyle, TextStyleId};
use crate::color::ColorValue;
use crate::project::Project;

/// A change to a text style; absent fields are left as they are, and a
/// property given as `null` is no longer set by the style (it takes its
/// `based_on` style's, or leaves the text's own value).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct TextStylePatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The style it is based on, or `null` for none.
    #[serde(
        deserialize_with = "double_option::deserialize",
        skip_serializing_if = "Option::is_none"
    )]
    pub based_on: Option<Option<TextStyleId>>,
    #[serde(
        deserialize_with = "double_option::deserialize",
        skip_serializing_if = "Option::is_none"
    )]
    pub font: Option<Option<String>>,
    #[serde(
        deserialize_with = "double_option::deserialize",
        skip_serializing_if = "Option::is_none"
    )]
    pub size_pt: Option<Option<f64>>,
    #[serde(
        deserialize_with = "double_option::deserialize",
        skip_serializing_if = "Option::is_none"
    )]
    pub weight: Option<Option<u16>>,
    #[serde(
        deserialize_with = "double_option::deserialize",
        skip_serializing_if = "Option::is_none"
    )]
    pub italic: Option<Option<bool>>,
    #[serde(
        deserialize_with = "double_option::deserialize",
        skip_serializing_if = "Option::is_none"
    )]
    pub leading_pt: Option<Option<f64>>,
    #[serde(
        deserialize_with = "double_option::deserialize",
        skip_serializing_if = "Option::is_none"
    )]
    pub tracking_pt: Option<Option<f64>>,
    #[serde(
        deserialize_with = "double_option::deserialize",
        skip_serializing_if = "Option::is_none"
    )]
    pub align: Option<Option<TextAlign>>,
    #[serde(
        deserialize_with = "double_option::deserialize",
        skip_serializing_if = "Option::is_none"
    )]
    pub space_before_pt: Option<Option<f64>>,
    #[serde(
        deserialize_with = "double_option::deserialize",
        skip_serializing_if = "Option::is_none"
    )]
    pub space_after_pt: Option<Option<f64>>,
    #[serde(
        deserialize_with = "double_option::deserialize",
        skip_serializing_if = "Option::is_none"
    )]
    pub indent_pt: Option<Option<f64>>,
    #[serde(
        deserialize_with = "double_option::deserialize",
        skip_serializing_if = "Option::is_none"
    )]
    pub fill: Option<Option<ColorValue>>,
}

impl TextStylePatch {
    /// `style` with the patch applied (not checked).
    pub fn apply_to(&self, style: &TextStyle) -> TextStyle {
        fn put<T: Clone>(field: &mut Option<T>, given: &Option<Option<T>>) {
            if let Some(value) = given {
                field.clone_from(value);
            }
        }
        let mut next = style.clone();
        if let Some(name) = &self.name {
            next.name.clone_from(name);
        }
        put(&mut next.based_on, &self.based_on);
        put(&mut next.font, &self.font);
        put(&mut next.size_pt, &self.size_pt);
        put(&mut next.weight, &self.weight);
        put(&mut next.italic, &self.italic);
        put(&mut next.leading_pt, &self.leading_pt);
        put(&mut next.tracking_pt, &self.tracking_pt);
        put(&mut next.align, &self.align);
        put(&mut next.space_before_pt, &self.space_before_pt);
        put(&mut next.space_after_pt, &self.space_after_pt);
        put(&mut next.indent_pt, &self.indent_pt);
        put(&mut next.fill, &self.fill);
        next
    }
}

/// A text node a style command displaced, whole.
type Displaced = Vec<(ArtId, ArtNode)>;

fn style_not_found(id: TextStyleId) -> CommandError {
    CommandError::Other(format!("text style not found: {id}"))
}

fn nothing_to_restore() -> CommandError {
    CommandError::Other("nothing to restore".into())
}

fn changes(rewrote: bool) -> ChangeSet {
    let mut changes = ChangeSet::document(ChangeFacet::Document);
    if rewrote {
        changes.document.insert(ChangeFacet::Page);
    }
    changes
}

/// Every text node of `pages` (group children included) that `make`
/// changes: its id and what it becomes, in page and tree order.
fn changed_nodes(
    pages: &[Page],
    mut make: impl FnMut(&ArtNode) -> Result<Option<ArtNode>, String>,
) -> Result<Vec<(ArtId, ArtNode)>, String> {
    let mut out = Vec::new();
    for node in pages
        .iter()
        .flat_map(|p| crate::art::group::all_nodes(&p.items))
    {
        if !matches!(node.kind, ArtKind::Text { .. }) {
            continue;
        }
        if let Some(next) = make(node)? {
            out.push((node.id, next));
        }
    }
    Ok(out)
}

/// What every text that uses style `id` (directly or through a style based
/// on it) becomes under the document's next `styles`: the nodes that change,
/// each restyled ([`restyle_node`]). Refused, naming the text, when a
/// restyled text is not valid.
pub fn restyled_by(
    project: &Project,
    styles: &[TextStyle],
    id: TextStyleId,
) -> Result<Vec<(ArtId, ArtNode)>, String> {
    changed_nodes(&project.pages, |node| {
        if !node_uses(node, styles, id) {
            return Ok(None);
        }
        restyle_node(node, styles).map_err(|e| format!("text “{}”: {}", node.name, e.message))
    })
}

/// Put `nodes` in place of the nodes of their ids in `project`, returning
/// what each displaced.
fn replace_nodes(
    project: &mut Project,
    nodes: Vec<(ArtId, ArtNode)>,
) -> Result<Displaced, CommandError> {
    let mut displaced = Vec::with_capacity(nodes.len());
    for (id, next) in nodes {
        let node = project
            .art_mut(id)
            .ok_or_else(|| CommandError::Other(format!("artwork not found: {id}")))?;
        displaced.push((id, std::mem::replace(node, next)));
    }
    Ok(displaced)
}

/// Put back the nodes `displaced` stored, last first.
fn restore_nodes(project: &mut Project, displaced: Displaced) -> Result<(), CommandError> {
    for (id, node) in displaced.into_iter().rev() {
        let slot = project
            .art_mut(id)
            .ok_or_else(|| CommandError::Other(format!("artwork not found: {id}")))?;
        *slot = node;
    }
    Ok(())
}

/// Append a text style to the document. Refused when it or the document's
/// styles with it are invalid ([`validate_text_styles`]).
#[derive(Debug)]
pub struct AddTextStyle {
    pub style: TextStyle,
}

impl Command for AddTextStyle {
    fn changes(&self) -> ChangeSet {
        changes(false)
    }

    fn label(&self) -> String {
        format!("Add text style “{}”", self.style.name)
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let mut styles = project.text_styles.clone();
        styles.push(self.style.clone());
        validate_text_styles(&styles).map_err(|e| CommandError::Other(e.message))?;
        project.text_styles = styles;
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let index = project
            .text_styles
            .iter()
            .position(|s| s.id == self.style.id)
            .ok_or_else(|| style_not_found(self.style.id))?;
        project.text_styles.remove(index);
        Ok(())
    }
}

/// Change a text style ([`TextStylePatch`]) and every text that uses it,
/// in one step: each takes the style's new values but for its overrides.
#[derive(Debug)]
pub struct SetTextStyle {
    pub id: TextStyleId,
    pub patch: TextStylePatch,
    previous: Option<TextStyle>,
    rewritten: Displaced,
}

impl SetTextStyle {
    pub fn new(id: TextStyleId, patch: TextStylePatch) -> Self {
        SetTextStyle {
            id,
            patch,
            previous: None,
            rewritten: Vec::new(),
        }
    }
}

impl Command for SetTextStyle {
    fn changes(&self) -> ChangeSet {
        changes(!self.rewritten.is_empty())
    }

    fn label(&self) -> String {
        let name = match (&self.previous, &self.patch.name) {
            (Some(style), _) => style.name.as_str(),
            (None, Some(name)) => name.as_str(),
            (None, None) => "",
        };
        format!("Edit text style “{name}”")
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let index = project
            .text_styles
            .iter()
            .position(|s| s.id == self.id)
            .ok_or_else(|| style_not_found(self.id))?;
        let next = self.patch.apply_to(&project.text_styles[index]);
        let mut styles = project.text_styles.clone();
        styles[index] = next;
        validate_text_styles(&styles).map_err(|e| CommandError::Other(e.message))?;
        let nodes = restyled_by(project, &styles, self.id).map_err(CommandError::Other)?;
        self.previous = Some(std::mem::replace(&mut project.text_styles, styles).remove(index));
        self.rewritten = replace_nodes(project, nodes)?;
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let previous = self.previous.take().ok_or_else(nothing_to_restore)?;
        let slot = project
            .text_styles
            .iter_mut()
            .find(|s| s.id == self.id)
            .ok_or_else(|| style_not_found(self.id))?;
        *slot = previous;
        restore_nodes(project, std::mem::take(&mut self.rewritten))
    }
}

/// Remove a text style. Every text linked to it is unlinked and keeps its
/// values; revert puts the style back at its index and relinks them.
/// Refused while another style is based on it.
#[derive(Debug)]
pub struct RemoveTextStyle {
    pub id: TextStyleId,
    removed: Option<(usize, TextStyle)>,
    unlinked: Displaced,
    name: String,
    replacement: Option<TextStyleId>,
    former_styles: Option<Vec<TextStyle>>,
}

type ReplacementState = (Vec<TextStyle>, Vec<(ArtId, ArtNode)>);

impl RemoveTextStyle {
    pub fn new(id: TextStyleId) -> Self {
        RemoveTextStyle {
            id,
            removed: None,
            unlinked: Vec::new(),
            name: String::new(),
            replacement: None,
            former_styles: None,
        }
    }

    pub fn replacing(id: TextStyleId, replacement: TextStyleId) -> Self {
        Self {
            replacement: Some(replacement),
            ..Self::new(id)
        }
    }

    /// The named style, its derived styles and all affected text would be
    /// rebound together. The session checks these nodes' shaped reach before committing.
    pub fn replacement_state(
        project: &Project,
        id: TextStyleId,
        replacement: TextStyleId,
    ) -> Result<ReplacementState, CommandError> {
        let find = |key| {
            project
                .text_styles
                .iter()
                .find(|s| s.id == key)
                .ok_or_else(|| style_not_found(key))
        };
        let from = find(id)?;
        let to = find(replacement)?;
        if id == replacement
            || from.kind != to.kind
            || crate::art::text_style::uses(&project.text_styles, replacement, id)
        {
            return Err(CommandError::Other(
                "choose another style of the same kind that is not derived from the removed style"
                    .into(),
            ));
        }
        let mut styles = project.text_styles.clone();
        styles.retain(|style| style.id != id);
        for style in &mut styles {
            if style.based_on == Some(id) {
                style.based_on = Some(replacement);
            }
        }
        validate_text_styles(&styles).map_err(|e| CommandError::Other(e.message))?;
        let nodes = changed_nodes(&project.pages, |node| {
            if !node_uses(node, &project.text_styles, id) {
                return Ok(None);
            }
            let mut next = node.clone();
            if let ArtKind::Text {
                paragraph_style,
                runs,
                ..
            } = &mut next.kind
            {
                if *paragraph_style == Some(id) {
                    *paragraph_style = Some(replacement);
                }
                for run in runs {
                    if run.char_style == Some(id) {
                        run.char_style = Some(replacement);
                    }
                }
            }
            let next = restyle_node(&next, &styles)
                .map_err(|e| e.message)?
                .unwrap_or(next);
            Ok((next != *node).then_some(next))
        })
        .map_err(CommandError::Other)?;
        Ok((styles, nodes))
    }
}

impl Command for RemoveTextStyle {
    fn changes(&self) -> ChangeSet {
        changes(!self.unlinked.is_empty())
    }

    fn label(&self) -> String {
        format!("Remove text style “{}”", self.name)
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let index = project
            .text_styles
            .iter()
            .position(|s| s.id == self.id)
            .ok_or_else(|| style_not_found(self.id))?;
        let style = &project.text_styles[index];
        if let Some(to) = self.replacement {
            let (styles, nodes) = Self::replacement_state(project, self.id, to)?;
            self.name.clone_from(&style.name);
            self.unlinked = replace_nodes(project, nodes)?;
            self.former_styles = Some(std::mem::replace(&mut project.text_styles, styles));
            return Ok(());
        }
        let children: Vec<String> = (project.text_styles.iter())
            .filter(|s| s.based_on == Some(self.id))
            .map(|s| format!("“{}”", s.name))
            .collect();
        if !children.is_empty() {
            return Err(CommandError::Other(format!(
                "text style “{}” cannot be removed while {} {} based on it; base them on \
                 another style or remove them first",
                style.name,
                children.join(", "),
                if children.len() == 1 { "is" } else { "are" }
            )));
        }
        let nodes = changed_nodes(&project.pages, |node| {
            unlink_node(node, self.id).map_err(|e| format!("text “{}”: {}", node.name, e.message))
        })
        .map_err(CommandError::Other)?;
        let style = project.text_styles.remove(index);
        self.name.clone_from(&style.name);
        self.unlinked = replace_nodes(project, nodes)?;
        self.removed = Some((index, style));
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        if self.replacement.is_some() {
            project.text_styles = self.former_styles.take().ok_or_else(nothing_to_restore)?;
            return restore_nodes(project, std::mem::take(&mut self.unlinked));
        }
        let (index, style) = self.removed.take().ok_or_else(nothing_to_restore)?;
        project
            .text_styles
            .insert(index.min(project.text_styles.len()), style);
        restore_nodes(project, std::mem::take(&mut self.unlinked))
    }
}

#[cfg(test)]
#[path = "text_style_tests.rs"]
mod tests;
