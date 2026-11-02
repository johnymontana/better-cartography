//! A group's soft mask as one undo step (#882): [`SetGroupMask`] makes a
//! group a masked group (`after` names the child that masks it, its kind
//! and whether it is inverted), changes the mask, or releases it (`after`
//! is `None`). Nothing else changes: the mask child keeps its place,
//! transform and appearance, so a release draws it again exactly as it was,
//! and revert puts `before` back.
//!
//! It refuses, with the project unchanged, a missing node, a node that is
//! not a group, a group that is locked or inside a locked group, a group
//! whose mask is no longer `before` (a stale edit), and a mask that is not
//! directly in the group (the group itself, an ancestor or anything
//! outside it: a mask never contains the group it masks), is a map frame
//! or the group's clip, or would nest clipping and masked groups more than
//! [`MAX_CLIP_DEPTH`] deep (`carto_core::art::mask`).
//!
//! [`MAX_CLIP_DEPTH`]: crate::art::MAX_CLIP_DEPTH

use super::art::{art_not_found, locked};
use super::{ChangeFacet, ChangeSet, Command, CommandError};
use crate::art::{ArtId, ArtKind, GroupMask, Page};
use crate::project::Project;

fn other(message: impl Into<String>) -> CommandError {
    CommandError::Other(message.into())
}

/// Set group `id`'s mask from `before` to `after` (see the module
/// documentation).
#[derive(Debug)]
pub struct SetGroupMask {
    pub id: ArtId,
    pub before: Option<GroupMask>,
    pub after: Option<GroupMask>,
    name: String,
}

impl SetGroupMask {
    pub fn new(id: ArtId, before: Option<GroupMask>, after: Option<GroupMask>) -> Self {
        SetGroupMask {
            id,
            before,
            after,
            name: String::new(),
        }
    }

    /// Swap the group's mask from `from` to `to`, checking the page after;
    /// on a refusal the mask is `from` again.
    fn swap(
        &mut self,
        project: &mut Project,
        from: Option<GroupMask>,
        to: Option<GroupMask>,
    ) -> Result<(), CommandError> {
        let at = project
            .art_location(self.id)
            .ok_or_else(|| art_not_found(self.id))?;
        if let Some(node) = project.effective_lock(self.id) {
            return Err(locked(node));
        }
        let group = project
            .art_mut(self.id)
            .ok_or_else(|| art_not_found(self.id))?;
        self.name = group.name.clone();
        let ArtKind::Group { mask, .. } = &mut group.kind else {
            return Err(other(format!(
                "artwork “{}” is a {}, not a group",
                group.name,
                group.kind.noun()
            )));
        };
        if *mask != from {
            return Err(other(format!("the mask of “{}” changed", self.name)));
        }
        *mask = to;
        let checked = project
            .page(at.page)
            .ok_or_else(|| other(format!("page not found: {}", at.page)))
            .and_then(|p| Page::validate(p).map_err(|e| other(e.message)));
        if let Err(error) = checked {
            if let Some(ArtKind::Group { mask, .. }) = project.art_mut(self.id).map(|g| &mut g.kind)
            {
                *mask = from;
            }
            return Err(error);
        }
        Ok(())
    }
}

impl Command for SetGroupMask {
    fn changes(&self) -> ChangeSet {
        ChangeSet::document(ChangeFacet::Page)
    }

    fn label(&self) -> String {
        match (self.before, self.after) {
            (_, None) => format!("Release mask of “{}”", self.name),
            (None, Some(_)) => format!("Mask “{}”", self.name),
            (Some(_), Some(_)) => format!("Change mask of “{}”", self.name),
        }
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        self.swap(project, self.before, self.after)
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        self.swap(project, self.after, self.before)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::art::mask::{MaskKind, mask_of};
    use crate::art::{ArtNode, FontSpec, MAX_CLIP_DEPTH};
    use crate::command::{GroupArt, History, RemoveArt, ReparentArt, SetGroupClip};

    fn content(p: &Project) -> String {
        serde_json::to_string(&Project {
            revision: 0,
            ..p.clone()
        })
        .unwrap()
    }

    fn rect(name: &str) -> ArtNode {
        ArtNode::new(
            name,
            ArtKind::Rect {
                w: 40.0,
                h: 20.0,
                corner: 0.0,
            },
        )
    }

    fn text(name: &str) -> ArtNode {
        ArtNode::new(
            name,
            ArtKind::Text {
                content: "MASK".into(),
                font: FontSpec::new("Helvetica", 12.0),
                align: Default::default(),
                tracking_pt: 0.0,
                anchor: [0.0, 12.0],
                frame: Default::default(),
                paragraph_style: None,
                overrides: Vec::new(),
                runs: Vec::new(),
                leading_pt: None,
                space_before_pt: 0.0,
                space_after_pt: 0.0,
                indent_pt: 0.0,
            },
        )
    }

    fn group(name: &str, children: Vec<ArtNode>) -> ArtNode {
        ArtNode::new(
            name,
            ArtKind::Group {
                children,
                clip: None,
                mask: None,
            },
        )
    }

    fn luminance(by: ArtId) -> Option<GroupMask> {
        Some(GroupMask::new(by, MaskKind::Luminance, false))
    }

    /// A page with group “G” of a rectangle, a text and a nested group
    /// “Inner” of one rectangle, and a rectangle beside it: (project, group,
    /// [rect, text, inner, inner's rect, beside]).
    fn sample() -> (Project, ArtId, [ArtId; 5]) {
        let (a, t) = (rect("A"), text("Words"));
        let deep = rect("Deep");
        let inner = group("Inner", vec![deep]);
        let ids = [a.id, t.id, inner.id];
        let deep_id = match &inner.kind {
            ArtKind::Group { children, .. } => children[0].id,
            _ => unreachable!(),
        };
        let g = group("G", vec![a, t, inner]);
        let id = g.id;
        let beside = rect("Beside");
        let beside_id = beside.id;
        let mut page = Page::new("One", [595.0, 842.0]);
        page.items.push(g);
        page.items.push(beside);
        let mut p = Project::new("Masks");
        p.pages.push(page);
        (p, id, [ids[0], ids[1], ids[2], deep_id, beside_id])
    }

    #[test]
    fn a_plain_group_has_no_mask_key_and_a_mask_round_trips() {
        let (mut p, g, [_, t, ..]) = sample();
        let json = serde_json::to_string(&p.pages[0]).unwrap();
        assert!(!json.contains("mask"), "{json}");
        SetGroupMask::new(g, None, Some(GroupMask::new(t, MaskKind::Alpha, true)))
            .apply(&mut p)
            .unwrap();
        let json = serde_json::to_string(&p.pages[0]).unwrap();
        assert!(
            json.contains(&format!(
                "\"mask\":{{\"by\":\"{t}\",\"kind\":\"alpha\",\"invert\":true}}"
            )),
            "{json}"
        );
        let back: Page = serde_json::from_str(&json).unwrap();
        assert_eq!(back, p.pages[0]);
        // `kind` and `invert` default to a plain luminance mask.
        let short: serde_json::Value =
            serde_json::from_str(&format!("{{\"by\":\"{t}\"}}")).unwrap();
        let mask: GroupMask = serde_json::from_value(short).unwrap();
        assert_eq!(mask, luminance(t).unwrap());
    }

    #[test]
    fn make_set_and_release_are_exact_swaps_and_revert_byte_identically() {
        let (mut p, g, [a, t, inner, ..]) = sample();
        let flat = content(&p);
        let mut history = History::default();
        history
            .execute(&mut p, Box::new(SetGroupMask::new(g, None, luminance(t))))
            .unwrap();
        assert_eq!(history.undo_label(), Some("Mask “G”"));
        assert_eq!(mask_of(p.art(g).unwrap()).map(|m| m.by), Some(t));
        let masked = content(&p);
        // Inverted, then by the nested group, then released.
        let inverted = Some(GroupMask {
            invert: true,
            ..luminance(t).unwrap()
        });
        history
            .execute(
                &mut p,
                Box::new(SetGroupMask::new(g, luminance(t), inverted)),
            )
            .unwrap();
        assert_eq!(history.undo_label(), Some("Change mask of “G”"));
        history
            .execute(
                &mut p,
                Box::new(SetGroupMask::new(g, inverted, luminance(inner))),
            )
            .unwrap();
        history
            .execute(
                &mut p,
                Box::new(SetGroupMask::new(g, luminance(inner), None)),
            )
            .unwrap();
        assert_eq!(history.undo_label(), Some("Release mask of “G”"));
        assert_eq!(content(&p), flat, "release restores the unmasked group");
        for _ in 0..3 {
            history.undo(&mut p).unwrap();
        }
        assert_eq!(content(&p), masked);
        history.undo(&mut p).unwrap();
        assert_eq!(content(&p), flat, "no mask key on a group without one");
        history.redo(&mut p).unwrap();
        assert_eq!(content(&p), masked);
        // A rectangle masks as well.
        history
            .execute(
                &mut p,
                Box::new(SetGroupMask::new(g, luminance(t), luminance(a))),
            )
            .unwrap();
    }

    #[test]
    fn cyclic_dangling_and_wrong_masks_are_refused_before_mutation() {
        let (mut p, g, [a, _, inner, deep, beside]) = sample();
        let before = content(&p);
        for (id, from, to, says) in [
            // The group itself, an ancestor, a grandchild, a node outside
            // it: none is directly in the group, so no mask contains the
            // group it masks.
            (g, None, luminance(g), "not directly in it"),
            (inner, None, luminance(g), "not directly in it"),
            (g, None, luminance(deep), "not directly in it"),
            (g, None, luminance(beside), "not directly in it"),
            (g, None, luminance(ArtId::new()), "not directly in it"),
            (beside, None, luminance(a), "not a group"),
            (g, luminance(a), None, "changed"),
            (ArtId::new(), None, None, "not found"),
        ] {
            let error = SetGroupMask::new(id, from, to)
                .apply(&mut p)
                .unwrap_err()
                .to_string();
            assert!(error.contains(says), "{error}");
            assert_eq!(content(&p), before);
        }
        // The clip child cannot mask, nor the mask child clip.
        SetGroupClip::new(g, None, Some(a)).apply(&mut p).unwrap();
        let clipped = content(&p);
        let error = SetGroupMask::new(g, None, luminance(a))
            .apply(&mut p)
            .unwrap_err()
            .to_string();
        assert!(error.contains("cannot both clip and mask"), "{error}");
        assert_eq!(content(&p), clipped);
        // A locked group.
        p.art_mut(g).unwrap().locked = true;
        let error = SetGroupMask::new(g, None, luminance(inner))
            .apply(&mut p)
            .unwrap_err()
            .to_string();
        assert!(error.contains("“G” is locked"), "{error}");
    }

    #[test]
    fn the_mask_child_leaves_its_group_only_after_a_release() {
        let (mut p, g, [a, t, ..]) = sample();
        SetGroupMask::new(g, None, luminance(t))
            .apply(&mut p)
            .unwrap();
        let before = p.clone();
        let says = "“Words” is the mask of “G”; release the mask first";
        assert_eq!(
            RemoveArt::new(t).apply(&mut p).unwrap_err().to_string(),
            says
        );
        assert_eq!(
            ReparentArt::new(t, None, None)
                .apply(&mut p)
                .unwrap_err()
                .to_string(),
            says
        );
        assert_eq!(
            GroupArt::new(vec![a, t], "Sub")
                .apply(&mut p)
                .unwrap_err()
                .to_string(),
            says
        );
        assert_eq!(p, before);
        // The mask child cannot become the clip either.
        let error = SetGroupClip::new(g, None, Some(t))
            .apply(&mut p)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("only a closed parametric shape or a path clips"),
            "{error}"
        );
        // Restacking inside the group is fine; released, it goes.
        let mut restack = ReparentArt::new(t, Some(g), Some(0));
        restack.apply(&mut p).unwrap();
        restack.revert(&mut p).unwrap();
        assert_eq!(p, before);
        SetGroupMask::new(g, luminance(t), None)
            .apply(&mut p)
            .unwrap();
        RemoveArt::new(t).apply(&mut p).unwrap();
        // A rectangle masking cannot become the clip.
        SetGroupMask::new(g, None, luminance(a))
            .apply(&mut p)
            .unwrap();
        let masked = content(&p);
        let error = SetGroupClip::new(g, None, Some(a))
            .apply(&mut p)
            .unwrap_err()
            .to_string();
        assert!(error.contains("cannot both clip and mask"), "{error}");
        assert_eq!(content(&p), masked);
    }

    /// `n` masked groups inside one another, each masked by its own
    /// rectangle.
    fn nested(n: usize) -> ArtNode {
        let mut node = rect("Leaf");
        for i in 0..n {
            let by = rect(&format!("Mask {i}"));
            let by_id = by.id;
            node = ArtNode::new(
                format!("Level {i}"),
                ArtKind::Group {
                    children: vec![node, by],
                    clip: None,
                    mask: luminance(by_id),
                },
            );
        }
        node
    }

    #[test]
    fn clip_and_mask_levels_share_one_depth_bound() {
        let ok = nested(MAX_CLIP_DEPTH);
        assert_eq!(crate::art::mask::clip_depth(&ok), MAX_CLIP_DEPTH);
        ok.validate().unwrap();
        let error = nested(MAX_CLIP_DEPTH + 1).validate().unwrap_err();
        assert_eq!(error.field, crate::art::ArtField::Mask);
        assert!(error.message.contains("nest 17 deep"), "{error}");
        // A clip on the outermost of 16 masked levels is the 17th layer.
        let mut p = Project::new("Deep");
        let mut page = Page::new("One", [595.0, 842.0]);
        let clip_by = rect("Clip");
        let clip_id = clip_by.id;
        let outer = group("Outer", vec![ok, clip_by]);
        let outer_id = outer.id;
        page.items.push(outer);
        p.pages.push(page);
        let before = content(&p);
        let error = SetGroupClip::new(outer_id, None, Some(clip_id))
            .apply(&mut p)
            .unwrap_err()
            .to_string();
        assert!(error.contains("nest 17 deep"), "{error}");
        assert_eq!(content(&p), before);
    }
}
