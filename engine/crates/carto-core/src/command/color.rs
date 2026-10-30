//! Document swatch commands (#854). Each is one undo step that stores what
//! `apply` displaced, so `revert` puts back exactly what was there.
//!
//! A paint applied from a global swatch keeps the swatch's value and its
//! id ([`Paint::linked`]). [`SetSwatch`] rewrites every such paint in the
//! same step, so the paints and the swatch never disagree; [`RemoveSwatch`]
//! unlinks them, each keeping the value it had. Both rewrite a locked
//! node's paint too: a lock refuses edits of the node itself, while the
//! swatch is the document's. Every command reports the document facet
//! [`ChangeFacet::Document`], plus [`ChangeFacet::Page`] when it rewrote a
//! paint.

use serde::{Deserialize, Serialize};

use super::{ChangeFacet, ChangeSet, Command, CommandError};
use crate::art::{ArtId, ArtNode, Page, Paint, Stroke};
use crate::color::{ColorValue, Swatch, SwatchId, validate_links, validate_swatches};
use crate::project::Project;

/// Which of a node's paints: its fill or its stroke.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PaintSlot {
    Fill,
    Stroke,
}

/// A change to a swatch; absent fields are left as they are.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct SwatchPatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The new colour; every paint linked to the swatch takes it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<ColorValue>,
    /// Whether paints applied from the swatch stay linked to it. Making a
    /// swatch local unlinks its paints, which keep their value; a spot
    /// swatch is always global.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub global: Option<bool>,
}

impl SwatchPatch {
    /// `swatch` with the patch applied (not checked).
    pub fn apply_to(&self, swatch: &Swatch) -> Swatch {
        let mut next = swatch.clone();
        if let Some(name) = &self.name {
            next.name = name.clone();
        }
        if let Some(value) = &self.value {
            next.value = value.clone();
        }
        if let Some(global) = self.global {
            next.global = global;
        }
        next
    }
}

/// A paint a swatch command displaced: where it was and what it was.
type Displaced = Vec<(ArtId, PaintSlot, Paint)>;

fn swatch_not_found(id: SwatchId) -> CommandError {
    CommandError::Other(format!("swatch not found: {id}"))
}

fn nothing_to_restore() -> CommandError {
    CommandError::Other("nothing to restore".into())
}

fn node_mut(pages: &mut [Page], id: ArtId) -> Option<&mut ArtNode> {
    pages
        .iter_mut()
        .find_map(|p| p.items.iter_mut().find(|n| n.id == id))
}

/// The paint in `slot` of `node`, if it has one.
fn paint_of(node: &ArtNode, slot: PaintSlot) -> Option<&Paint> {
    match slot {
        PaintSlot::Fill => node.appearance.fill_paint(),
        PaintSlot::Stroke => node.appearance.stroke().map(Stroke::paint),
    }
}

/// Put `paint` in `slot` of `node`; a stroke keeps its width.
fn set_paint(node: &mut ArtNode, slot: PaintSlot, paint: Paint) {
    let appearance = std::mem::take(&mut node.appearance);
    node.appearance = match slot {
        PaintSlot::Fill => appearance.with_fill(Some(paint)),
        PaintSlot::Stroke => {
            let width = appearance.stroke().map_or(0.0, Stroke::width_pt);
            appearance.with_stroke(Some(Stroke::new(paint, width)))
        }
    };
}

/// Replace each paint linked to `id` with `make(paint)` in a copy of
/// `pages`: the copy and the paints it displaced, in the order given.
fn rewrite_linked(
    project: &Project,
    id: SwatchId,
    make: impl Fn(&Paint) -> Paint,
) -> Result<(Vec<Page>, Displaced), CommandError> {
    let mut pages = project.pages.clone();
    let mut displaced = Vec::new();
    for (art, slot) in project.paints_linked_to(id) {
        let node = node_mut(&mut pages, art)
            .ok_or_else(|| CommandError::Other(format!("artwork not found: {art}")))?;
        let current = paint_of(node, slot)
            .cloned()
            .ok_or_else(|| CommandError::Other(format!("artwork {art} lost its paint")))?;
        set_paint(node, slot, make(&current));
        displaced.push((art, slot, current));
    }
    Ok((pages, displaced))
}

/// Put back the paints `displaced` stored.
fn restore_paints(project: &mut Project, displaced: Displaced) -> Result<(), CommandError> {
    for (art, slot, paint) in displaced {
        let node = project
            .art_mut(art)
            .ok_or_else(|| CommandError::Other(format!("artwork not found: {art}")))?;
        set_paint(node, slot, paint);
    }
    Ok(())
}

fn swatch_changes(rewrote_paints: bool) -> ChangeSet {
    let mut changes = ChangeSet::document(ChangeFacet::Document);
    if rewrote_paints {
        changes.document.insert(ChangeFacet::Page);
    }
    changes
}

/// Append a swatch to the document. Refused when its id or its spot ink is
/// already the document's, or when it is invalid ([`validate_swatches`]).
#[derive(Debug)]
pub struct AddSwatch {
    pub swatch: Swatch,
}

impl Command for AddSwatch {
    fn changes(&self) -> ChangeSet {
        swatch_changes(false)
    }

    fn label(&self) -> String {
        "Add swatch".into()
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let mut swatches = project.swatches.clone();
        swatches.push(self.swatch.clone());
        validate_swatches(&swatches).map_err(CommandError::Other)?;
        project.swatches = swatches;
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let index = project
            .swatches
            .iter()
            .position(|s| s.id == self.swatch.id)
            .ok_or_else(|| swatch_not_found(self.swatch.id))?;
        project.swatches.remove(index);
        Ok(())
    }
}

/// Change a swatch ([`SwatchPatch`]) and every paint linked to it, in one
/// step: a linked paint takes the new value, or is unlinked (keeping the
/// new value) when the swatch stops being global.
#[derive(Debug)]
pub struct SetSwatch {
    pub id: SwatchId,
    pub patch: SwatchPatch,
    previous: Option<Swatch>,
    rewritten: Displaced,
}

impl SetSwatch {
    pub fn new(id: SwatchId, patch: SwatchPatch) -> Self {
        SetSwatch {
            id,
            patch,
            previous: None,
            rewritten: Vec::new(),
        }
    }
}

impl Command for SetSwatch {
    fn changes(&self) -> ChangeSet {
        swatch_changes(!self.rewritten.is_empty())
    }

    fn label(&self) -> String {
        "Edit swatch".into()
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let index = project
            .swatches
            .iter()
            .position(|s| s.id == self.id)
            .ok_or_else(|| swatch_not_found(self.id))?;
        let next = self.patch.apply_to(&project.swatches[index]);
        let mut swatches = project.swatches.clone();
        swatches[index] = next.clone();
        validate_swatches(&swatches).map_err(CommandError::Other)?;
        let current = &project.swatches[index];
        // A rename touches no paint: a linked paint already holds the value.
        let repaint = next.value != current.value || next.global != current.global;
        let (pages, rewritten) = if repaint {
            rewrite_linked(project, self.id, |_| {
                if next.global {
                    Paint::linked(next.value.clone(), next.id)
                } else {
                    Paint::from_value(next.value.clone())
                }
            })?
        } else {
            (project.pages.clone(), Vec::new())
        };
        validate_links(&pages, &swatches).map_err(CommandError::Other)?;
        self.previous = Some(std::mem::replace(&mut project.swatches[index], next));
        if repaint {
            project.pages = pages;
        }
        self.rewritten = rewritten;
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let previous = self.previous.take().ok_or_else(nothing_to_restore)?;
        let slot = project
            .swatches
            .iter_mut()
            .find(|s| s.id == self.id)
            .ok_or_else(|| swatch_not_found(self.id))?;
        *slot = previous;
        restore_paints(project, std::mem::take(&mut self.rewritten))
    }
}

/// Remove a swatch. Every paint linked to it is unlinked and keeps the
/// value it had; revert puts the swatch back at its index and relinks them.
#[derive(Debug)]
pub struct RemoveSwatch {
    pub id: SwatchId,
    removed: Option<(usize, Swatch)>,
    unlinked: Displaced,
}

impl RemoveSwatch {
    pub fn new(id: SwatchId) -> Self {
        RemoveSwatch {
            id,
            removed: None,
            unlinked: Vec::new(),
        }
    }
}

impl Command for RemoveSwatch {
    fn changes(&self) -> ChangeSet {
        swatch_changes(!self.unlinked.is_empty())
    }

    fn label(&self) -> String {
        "Remove swatch".into()
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let index = project
            .swatches
            .iter()
            .position(|s| s.id == self.id)
            .ok_or_else(|| swatch_not_found(self.id))?;
        let (pages, unlinked) = rewrite_linked(project, self.id, |paint| {
            Paint::from_value(paint.value().clone())
        })?;
        let swatch = project.swatches.remove(index);
        project.pages = pages;
        self.removed = Some((index, swatch));
        self.unlinked = unlinked;
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let (index, swatch) = self.removed.take().ok_or_else(nothing_to_restore)?;
        project
            .swatches
            .insert(index.min(project.swatches.len()), swatch);
        restore_paints(project, std::mem::take(&mut self.unlinked))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::art::{Appearance, ArtKind};
    use crate::command::History;
    use crate::style::Color;

    fn content(p: &Project) -> Project {
        Project {
            revision: 0,
            ..p.clone()
        }
    }

    fn reflex_blue() -> ColorValue {
        ColorValue::spot(
            "Reflex Blue",
            100.0,
            ColorValue::rgb(Color::rgb(0, 0x14, 0x89)),
        )
    }

    fn swatch(name: &str, value: ColorValue, global: bool) -> Swatch {
        Swatch {
            id: SwatchId::new(),
            name: name.into(),
            value,
            global,
        }
    }

    fn rect(name: &str) -> ArtNode {
        ArtNode::new(
            name,
            ArtKind::Rect {
                w: 10.0,
                h: 10.0,
                corner: 0.0,
            },
        )
    }

    /// A page with a rect filled from `s` (linked), one stroked from it
    /// (linked, 2 pt), and one with an unlinked sRGB fill.
    fn sample(s: &Swatch) -> (Project, ArtId, ArtId, ArtId) {
        let mut p = Project::new("Swatches");
        p.swatches = vec![s.clone()];
        let mut filled = rect("Filled");
        filled.appearance = Appearance::fill(Paint::linked(s.value.clone(), s.id));
        let mut stroked = rect("Stroked");
        stroked.locked = true;
        stroked.appearance = Appearance::none()
            .with_stroke(Some(Stroke::new(Paint::linked(s.value.clone(), s.id), 2.0)));
        let mut plain = rect("Plain");
        plain.appearance = Appearance::fill(Paint::solid(Color::rgb(0xcc, 0x33, 0x33)));
        let ids = (filled.id, stroked.id, plain.id);
        let mut page = Page::new("One", [595.0, 842.0]);
        page.items = vec![filled, stroked, plain];
        p.pages = vec![page];
        p.validate_terrain_storage().unwrap();
        (p, ids.0, ids.1, ids.2)
    }

    /// Execute, then undo, redo and undo again, checking each state exactly
    /// and the facets reported; the edited project.
    fn round_trip(p: &mut Project, cmd: Box<dyn Command>, facets: &[ChangeFacet]) -> Project {
        let before = content(p);
        let mut h = History::new();
        h.execute(p, cmd).unwrap();
        let after = content(p);
        assert_ne!(after, before, "the command changed nothing");
        let committed = h.take_committed();
        assert_eq!(committed.len(), 1);
        assert_eq!(
            committed[0].changes.document,
            facets.iter().copied().collect()
        );
        h.undo(p).unwrap();
        assert_eq!(content(p), before, "undo");
        h.redo(p).unwrap();
        assert_eq!(content(p), after, "redo");
        h.undo(p).unwrap();
        assert_eq!(content(p), before, "undo again");
        h.redo(p).unwrap();
        after
    }

    #[test]
    fn add_swatch_appends_and_reverts_exactly() {
        let blue = swatch("Reflex Blue", reflex_blue(), true);
        let mut p = Project::new("Swatches");
        let navy = swatch("Navy", ColorValue::cmyk(100.0, 72.0, 0.0, 6.0), false);
        p.swatches = vec![navy.clone()];
        let after = round_trip(
            &mut p,
            Box::new(AddSwatch {
                swatch: blue.clone(),
            }),
            &[ChangeFacet::Document],
        );
        assert_eq!(after.swatches, vec![navy, blue.clone()]);
        // The same ink twice is refused, and changes nothing.
        let before = p.clone();
        let mut again = AddSwatch {
            swatch: swatch("Blue", reflex_blue(), true),
        };
        let error = again.apply(&mut p).unwrap_err().to_string();
        assert!(error.contains("two swatches"), "{error}");
        let mut invalid = AddSwatch {
            swatch: swatch("Bad", ColorValue::cmyk(101.0, 0.0, 0.0, 0.0), false),
        };
        assert!(invalid.apply(&mut p).is_err());
        assert_eq!(p, before);
        assert_eq!(again.label(), "Add swatch");
    }

    #[test]
    fn set_swatch_rewrites_every_linked_paint_in_one_step() {
        let blue = swatch("Reflex Blue", reflex_blue(), true);
        let (mut p, filled, stroked, plain) = sample(&blue);
        let darker = ColorValue::spot("Reflex Blue", 80.0, ColorValue::cmyk(100.0, 72.0, 0.0, 6.0));
        let before = content(&p);
        let after = round_trip(
            &mut p,
            Box::new(SetSwatch::new(
                blue.id,
                SwatchPatch {
                    value: Some(darker.clone()),
                    name: Some("Blue".into()),
                    global: None,
                },
            )),
            &[ChangeFacet::Document, ChangeFacet::Page],
        );
        assert_eq!(after.swatches[0].value, darker);
        assert_eq!(after.swatches[0].name, "Blue");
        let fill = after.art(filled).unwrap().appearance.fill_paint().unwrap();
        assert_eq!(*fill, Paint::linked(darker.clone(), blue.id));
        let stroke = after.art(stroked).unwrap().appearance.stroke().unwrap();
        assert_eq!(*stroke.paint(), Paint::linked(darker, blue.id));
        assert_eq!(stroke.width_pt(), 2.0);
        assert_eq!(after.art(plain), before.art(plain));
    }

    #[test]
    fn renaming_a_linked_swatch_touches_no_paint() {
        let blue = swatch("Reflex Blue", reflex_blue(), true);
        let (mut p, _, _, _) = sample(&blue);
        let before = p.pages.clone();
        let after = round_trip(
            &mut p,
            Box::new(SetSwatch::new(
                blue.id,
                SwatchPatch {
                    name: Some("Pantone Reflex Blue".into()),
                    ..SwatchPatch::default()
                },
            )),
            &[ChangeFacet::Document],
        );
        assert_eq!(after.pages, before);
    }

    #[test]
    fn a_swatch_made_local_unlinks_its_paints() {
        let navy = swatch("Navy", ColorValue::cmyk(100.0, 72.0, 0.0, 6.0), true);
        let (mut p, filled, _, _) = sample(&navy);
        let after = round_trip(
            &mut p,
            Box::new(SetSwatch::new(
                navy.id,
                SwatchPatch {
                    global: Some(false),
                    ..SwatchPatch::default()
                },
            )),
            &[ChangeFacet::Document, ChangeFacet::Page],
        );
        let fill = after.art(filled).unwrap().appearance.fill_paint().unwrap();
        assert_eq!(*fill, Paint::from_value(navy.value.clone()));
        assert!(after.paints_linked_to(navy.id).is_empty());
        after.validate_terrain_storage().unwrap();
        // A spot swatch cannot be made local.
        let blue = swatch("Reflex Blue", reflex_blue(), true);
        let (mut p, _, _, _) = sample(&blue);
        let snapshot = p.clone();
        let mut local = SetSwatch::new(
            blue.id,
            SwatchPatch {
                global: Some(false),
                ..SwatchPatch::default()
            },
        );
        let error = local.apply(&mut p).unwrap_err().to_string();
        assert!(error.contains("always global"), "{error}");
        assert_eq!(p, snapshot);
    }

    #[test]
    fn a_swatch_without_paints_reports_the_document_only() {
        let navy = swatch("Navy", ColorValue::cmyk(100.0, 72.0, 0.0, 6.0), false);
        let mut p = Project::new("Swatches");
        p.swatches = vec![navy.clone()];
        round_trip(
            &mut p,
            Box::new(SetSwatch::new(
                navy.id,
                SwatchPatch {
                    name: Some("Dark navy".into()),
                    ..SwatchPatch::default()
                },
            )),
            &[ChangeFacet::Document],
        );
        let mut missing = SetSwatch::new(SwatchId::new(), SwatchPatch::default());
        assert!(
            missing
                .apply(&mut p)
                .unwrap_err()
                .to_string()
                .contains("swatch not found")
        );
    }

    #[test]
    fn remove_swatch_unlinks_paints_and_undo_relinks_them() {
        let blue = swatch("Reflex Blue", reflex_blue(), true);
        let (mut p, filled, stroked, _) = sample(&blue);
        let navy = swatch("Navy", ColorValue::cmyk(100.0, 72.0, 0.0, 6.0), false);
        p.swatches.push(navy.clone());
        let after = round_trip(
            &mut p,
            Box::new(RemoveSwatch::new(blue.id)),
            &[ChangeFacet::Document, ChangeFacet::Page],
        );
        assert_eq!(after.swatches, vec![navy.clone()]);
        let fill = after.art(filled).unwrap().appearance.fill_paint().unwrap();
        assert_eq!(*fill, Paint::from_value(reflex_blue()));
        let stroke = after.art(stroked).unwrap().appearance.stroke().unwrap();
        assert_eq!(*stroke.paint(), Paint::from_value(reflex_blue()));
        after.validate_terrain_storage().unwrap();
        // A swatch nothing is linked to reports the document only.
        let mut h = History::new();
        h.execute(&mut p, Box::new(RemoveSwatch::new(navy.id)))
            .unwrap();
        assert_eq!(h.take_committed()[0].changes.document.len(), 1);
        assert_eq!(RemoveSwatch::new(navy.id).label(), "Remove swatch");
    }
}
