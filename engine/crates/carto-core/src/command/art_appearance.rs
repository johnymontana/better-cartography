//! A node's appearance stack as one undo step (#866): every add, edit,
//! removal and reorder of its fill and stroke slots is one
//! [`SetArtAppearance`], an exact swap of the whole appearance. The caller
//! (`carto_session`'s `art_appearance_*`) checks the new appearance before
//! it executes the command.

use super::art::{art_not_found, locked};
use super::{ChangeFacet, ChangeSet, Command, CommandError};
use crate::art::{Appearance, ArtId};
use crate::project::Project;

/// Replace artwork `id`'s appearance `before` with `after`; revert puts
/// `before` back. Refused for a locked node, and when the node's
/// appearance is no longer `before` (so a stale edit cannot overwrite a
/// newer one).
#[derive(Debug)]
pub struct SetArtAppearance {
    pub id: ArtId,
    before: Appearance,
    after: Appearance,
    name: String,
}

impl SetArtAppearance {
    pub fn new(id: ArtId, before: Appearance, after: Appearance) -> Self {
        SetArtAppearance {
            id,
            before,
            after,
            name: String::new(),
        }
    }
}

impl Command for SetArtAppearance {
    fn changes(&self) -> ChangeSet {
        ChangeSet::document(ChangeFacet::Page)
    }

    fn label(&self) -> String {
        format!("Edit appearance of “{}”", self.name)
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let chain = project
            .art_chain(self.id)
            .ok_or_else(|| art_not_found(self.id))?;
        let node = chain.last().ok_or_else(|| art_not_found(self.id))?;
        if let Some(owner) = chain.iter().rev().find(|n| n.locked) {
            return Err(locked(owner));
        }
        if node.graphic_style.is_some() && self.before != self.after {
            return Err(CommandError::Other(
                "Detach the graphic style before changing this appearance.".into(),
            ));
        }
        for paint in self.after.paints() {
            crate::color::validate_stop_links(paint, &node.name, &project.swatches)
                .map_err(CommandError::Other)?;
        }
        if node.appearance != self.before {
            return Err(CommandError::Other(format!(
                "the appearance of “{}” changed",
                node.name
            )));
        }
        // A marker or outside stroke can extend past the saved artwork limit
        // even when the centerline fits. Check each enclosing group's space
        // because the package reader validates every subtree on its own.
        if self
            .after
            .slots()
            .iter()
            .any(|slot| slot.kind.uses_stroke_detail())
        {
            let mut candidate = (*node).clone();
            candidate.appearance = self.after.clone();
            let mut placement = crate::art::IDENTITY;
            for member in chain.iter().rev() {
                placement = crate::art::transform::compose(&member.transform, &placement);
                candidate
                    .check_reach_through(&placement)
                    .map_err(|e| CommandError::Other(e.message))?;
            }
        }
        self.name = node.name.clone();
        project
            .art_mut(self.id)
            .ok_or_else(|| art_not_found(self.id))?
            .appearance = self.after.clone();
        if self.before.required_reader() != self.after.required_reader() {
            project.refresh_schema_version();
        }
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let node = project
            .art_mut(self.id)
            .ok_or_else(|| art_not_found(self.id))?;
        if node.appearance != self.after {
            return Err(CommandError::Other(format!(
                "the appearance of “{}” changed",
                node.name
            )));
        }
        node.appearance = self.before.clone();
        if self.before.required_reader() != self.after.required_reader() {
            project.refresh_schema_version();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::art::{AppearanceSlot, ArtKind, ArtNode, Page, Paint, SlotId, SlotKind, Stroke};
    use crate::command::History;
    use crate::display_list::BlendMode;
    use crate::style::Color;

    fn content(p: &Project) -> Project {
        Project {
            revision: 0,
            ..p.clone()
        }
    }

    /// A project with one rectangle, filled red and stroked black.
    fn sample() -> (Project, ArtId) {
        let mut p = Project::new("Appearance");
        let mut node = ArtNode::new(
            "Box",
            ArtKind::Rect {
                w: 10.0,
                h: 10.0,
                corner: 0.0,
            },
        );
        node.appearance = Appearance::fill(Paint::solid(Color::rgb(0xcc, 0x33, 0x33)))
            .with_stroke(Some(Stroke::solid(Color::BLACK, 1.0)));
        let id = node.id;
        let mut page = Page::new("One", [595.0, 842.0]);
        page.items.push(node);
        p.pages.push(page);
        (p, id)
    }

    fn cased(before: &Appearance) -> Appearance {
        let mut slots = before.slots().to_vec();
        slots.push(AppearanceSlot {
            opacity: 0.5,
            blend: BlendMode::Multiply,
            ..AppearanceSlot::new(
                SlotId::new(),
                SlotKind::stroke(4.0),
                Paint::solid(Color::WHITE),
            )
        });
        slots.swap(1, 2);
        Appearance::from_slots(slots)
    }

    #[test]
    fn set_art_appearance_applies_and_reverts_exactly() {
        let (mut p, id) = sample();
        let before = p.art(id).unwrap().appearance.clone();
        let after = cased(&before);
        let snapshot = content(&p);
        let mut h = History::new();
        h.execute(
            &mut p,
            Box::new(SetArtAppearance::new(id, before.clone(), after.clone())),
        )
        .unwrap();
        assert_eq!(p.art(id).unwrap().appearance, after);
        let committed = h.take_committed();
        assert_eq!(committed.len(), 1);
        assert_eq!(
            committed[0].changes.document,
            [ChangeFacet::Page].into_iter().collect()
        );
        assert_eq!(h.undo_label(), Some("Edit appearance of “Box”"));
        h.undo(&mut p).unwrap();
        assert_eq!(content(&p), snapshot);
        h.redo(&mut p).unwrap();
        assert_eq!(p.art(id).unwrap().appearance, after);
        h.undo(&mut p).unwrap();
        assert_eq!(content(&p), snapshot);
    }

    #[test]
    fn detailed_stroke_refuses_ink_beyond_the_parent_group_extent() {
        use crate::art::{MAX_ART_EXTENT_PT, StrokeAlign};
        let (mut project, id) = sample();
        let children = std::mem::take(&mut project.pages[0].items);
        let mut group = ArtNode::new(
            "Inset",
            ArtKind::Group {
                children,
                clip: None,
                mask: None,
            },
        );
        group.transform[4] = MAX_ART_EXTENT_PT - 11.0;
        project.pages[0].items.push(group);
        project.pages[0].validate().unwrap();
        let before = project.art(id).unwrap().appearance.clone();
        let mut slots = before.slots().to_vec();
        if let SlotKind::Stroke {
            align, width_pt, ..
        } = &mut slots[1].kind
        {
            *align = StrokeAlign::Outside;
            *width_pt = 4.0;
        }
        let snapshot = project.clone();
        let mut history = History::new();
        let err = history
            .execute(
                &mut project,
                Box::new(SetArtAppearance::new(
                    id,
                    before,
                    Appearance::from_slots(slots),
                )),
            )
            .unwrap_err();
        assert!(err.to_string().contains("reaches"), "{err}");
        assert_eq!(project, snapshot);
        assert_eq!(history.undo_label(), None);
    }

    #[test]
    fn a_locked_node_or_a_stale_appearance_is_refused_without_a_change() {
        let (mut p, id) = sample();
        let before = p.art(id).unwrap().appearance.clone();
        let after = cased(&before);
        p.art_mut(id).unwrap().locked = true;
        let snapshot = p.clone();
        let mut command = SetArtAppearance::new(id, before.clone(), after.clone());
        let error = command.apply(&mut p).unwrap_err().to_string();
        assert!(error.contains("is locked"), "{error}");
        assert_eq!(p, snapshot);
        p.art_mut(id).unwrap().locked = false;
        let mut stale = SetArtAppearance::new(id, Appearance::none(), after);
        let error = stale.apply(&mut p).unwrap_err().to_string();
        assert!(error.contains("changed"), "{error}");
        let mut missing = SetArtAppearance::new(ArtId::new(), before.clone(), before);
        let error = missing.apply(&mut p).unwrap_err().to_string();
        assert!(error.contains("artwork not found"), "{error}");
    }
}
