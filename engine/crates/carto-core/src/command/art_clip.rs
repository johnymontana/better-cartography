//! A group's clip as one undo step (#879): [`SetGroupClip`] makes a group a
//! clipping group (`after` names the child that clips it), changes which
//! child clips it, or releases the clip (`after` is `None`). Nothing else
//! changes: the clip child keeps its place, transform and appearance, so a
//! release draws it again exactly as it was, and revert puts `before` back.
//!
//! It refuses, with the project unchanged, a missing node, a node that is
//! not a group, a group that is locked or inside a locked group, a group
//! whose clip is no longer `before` (a stale edit), and a clip that is not
//! a rectangle or path directly in the group or that would nest clipping
//! groups more than [`MAX_CLIP_DEPTH`] deep (`carto_core::art::mask`).
//!
//! [`MAX_CLIP_DEPTH`]: crate::art::MAX_CLIP_DEPTH

use super::art::{art_not_found, locked};
use super::{ChangeFacet, ChangeSet, Command, CommandError};
use crate::art::{ArtId, ArtKind, Page};
use crate::project::Project;

fn other(message: impl Into<String>) -> CommandError {
    CommandError::Other(message.into())
}

/// Set group `id`'s clip from `before` to `after` (see the module
/// documentation).
#[derive(Debug)]
pub struct SetGroupClip {
    pub id: ArtId,
    pub before: Option<ArtId>,
    pub after: Option<ArtId>,
    name: String,
}

impl SetGroupClip {
    pub fn new(id: ArtId, before: Option<ArtId>, after: Option<ArtId>) -> Self {
        SetGroupClip {
            id,
            before,
            after,
            name: String::new(),
        }
    }

    /// Swap the group's clip from `from` to `to`, checking the page after;
    /// on a refusal the clip is `from` again.
    fn swap(
        &mut self,
        project: &mut Project,
        from: Option<ArtId>,
        to: Option<ArtId>,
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
        let ArtKind::Group { clip, .. } = &mut group.kind else {
            return Err(other(format!(
                "artwork “{}” is a {}, not a group",
                group.name,
                group.kind.noun()
            )));
        };
        if *clip != from {
            return Err(other(format!("the clip of “{}” changed", self.name)));
        }
        *clip = to;
        let checked = project
            .page(at.page)
            .ok_or_else(|| other(format!("page not found: {}", at.page)))
            .and_then(|p| Page::validate(p).map_err(|e| other(e.message)));
        if let Err(error) = checked {
            if let Some(ArtKind::Group { clip, .. }) = project.art_mut(self.id).map(|g| &mut g.kind)
            {
                *clip = from;
            }
            return Err(error);
        }
        Ok(())
    }
}

impl Command for SetGroupClip {
    fn changes(&self) -> ChangeSet {
        ChangeSet::document(ChangeFacet::Page)
    }

    fn label(&self) -> String {
        match self.after {
            Some(_) => format!("Clip “{}”", self.name),
            None => format!("Release clip of “{}”", self.name),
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
    use crate::art::{ArtNode, IDENTITY, PathNode, Subpath};
    use crate::command::History;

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

    fn triangle() -> ArtNode {
        ArtNode::new(
            "Triangle",
            ArtKind::Path {
                subpaths: vec![Subpath {
                    closed: true,
                    nodes: vec![
                        PathNode::corner(0, [0.0, 0.0]),
                        PathNode::corner(1, [30.0, 0.0]),
                        PathNode::corner(2, [0.0, 30.0]),
                    ],
                }],
                fill_rule: Default::default(),
            },
        )
    }

    /// A page with group “G” of a rectangle and a triangle, and a text
    /// beside the group: (project, group, [rect, triangle]).
    fn sample() -> (Project, ArtId, [ArtId; 2]) {
        let (a, b) = (rect("A"), triangle());
        let ids = [a.id, b.id];
        let mut group = ArtNode::new(
            "G",
            ArtKind::Group {
                children: vec![a, b],
                clip: None,
                mask: None,
            },
        );
        group.transform = [1.0, 0.0, 0.0, 1.0, 50.0, 60.0];
        let id = group.id;
        let mut page = Page::new("One", [595.0, 842.0]);
        page.items.push(group);
        page.items.push(rect("Beside"));
        let mut p = Project::new("Clips");
        p.pages.push(page);
        (p, id, ids)
    }

    #[test]
    fn make_and_release_are_exact_swaps_and_revert_byte_identically() {
        let (mut p, g, [a, b]) = sample();
        let flat = content(&p);
        let mut history = History::default();
        history
            .execute(&mut p, Box::new(SetGroupClip::new(g, None, Some(b))))
            .unwrap();
        assert_eq!(history.undo_label(), Some("Clip “G”"));
        assert_eq!(crate::art::mask::clip_of(p.art(g).unwrap()), Some(b));
        let clipped = content(&p);
        assert!(clipped.contains(&format!("\"clip\":\"{b}\"")), "{clipped}");
        // Changing which child clips, then releasing.
        history
            .execute(&mut p, Box::new(SetGroupClip::new(g, Some(b), Some(a))))
            .unwrap();
        history
            .execute(&mut p, Box::new(SetGroupClip::new(g, Some(a), None)))
            .unwrap();
        assert_eq!(history.undo_label(), Some("Release clip of “G”"));
        assert_eq!(content(&p), flat, "release restores the unclipped group");
        history.undo(&mut p).unwrap();
        history.undo(&mut p).unwrap();
        assert_eq!(content(&p), clipped);
        history.undo(&mut p).unwrap();
        assert_eq!(content(&p), flat, "no clip key on a group without one");
        history.redo(&mut p).unwrap();
        assert_eq!(content(&p), clipped);
    }

    #[test]
    fn refusals_leave_the_project_unchanged() {
        let (mut p, g, [a, _]) = sample();
        let beside = p.pages[0].items[1].id;
        let before = content(&p);
        for (id, from, to, says) in [
            (beside, None, Some(a), "not a group"),
            (g, None, Some(beside), "not directly in it"),
            (g, None, Some(g), "not directly in it"),
            (g, Some(a), None, "changed"),
            (ArtId::new(), None, None, "not found"),
        ] {
            let error = SetGroupClip::new(id, from, to)
                .apply(&mut p)
                .unwrap_err()
                .to_string();
            assert!(error.contains(says), "{error}");
            assert_eq!(content(&p), before);
        }
        // A text cannot clip.
        let mut text = ArtNode::new(
            "Label",
            ArtKind::Text {
                content: "Hi".into(),
                font: crate::art::FontSpec::new("Helvetica", 12.0),
                align: Default::default(),
                tracking_pt: 0.0,
                anchor: [0.0, 0.0],
                frame: Default::default(),
                paragraph_style: None,
                overrides: Vec::new(),
                runs: Vec::new(),
                leading_pt: None,
                space_before_pt: 0.0,
                space_after_pt: 0.0,
                indent_pt: 0.0,
            },
        );
        text.transform = IDENTITY;
        let text_id = text.id;
        if let ArtKind::Group { children, .. } = &mut p.art_mut(g).unwrap().kind {
            children.push(text);
        }
        let before = content(&p);
        let error = SetGroupClip::new(g, None, Some(text_id))
            .apply(&mut p)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("only a closed parametric shape or a path clips"),
            "{error}"
        );
        assert_eq!(content(&p), before);
        // A locked group, and a group in a locked group.
        p.art_mut(g).unwrap().locked = true;
        let error = SetGroupClip::new(g, None, Some(a))
            .apply(&mut p)
            .unwrap_err()
            .to_string();
        assert!(error.contains("“G” is locked"), "{error}");
    }
}
