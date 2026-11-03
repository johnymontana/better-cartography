//! Replacing sibling artwork by computed artwork (#873): the one command
//! behind a path boolean, making a compound path and releasing one.
//!
//! [`CombineArt`] removes operand nodes that share one parent and puts the
//! result nodes in their place: at the index of the topmost operand among
//! what is left, bottom first. The geometry is computed by the caller
//! (`carto_core::art::boolean`, through the session) before the command
//! runs, so `apply` only checks and swaps nodes. It refuses, with the
//! project unchanged, an operand that is missing, locked or in a locked
//! group, the clip of a clipping group (#879), operands with different
//! parents, an operand that changed since the result was computed, a
//! result id already in use, and a result that is not a valid page. It
//! stores the sibling list before `apply` and puts it back on `revert`, so
//! undo restores the operands exactly, byte for byte.

use super::{ChangeFacet, ChangeSet, Command, CommandError};
use crate::art::{ArtId, ArtNode, Page, PageId};
use crate::project::Project;

fn other(message: impl Into<String>) -> CommandError {
    CommandError::Other(message.into())
}

/// The sibling list `parent` holds on `page`, stored before the edit and
/// put back on revert.
#[derive(Debug, Clone)]
struct Snapshot {
    page: PageId,
    parent: Option<ArtId>,
    items: Vec<ArtNode>,
}

impl Snapshot {
    fn take(project: &Project, page: PageId, parent: Option<ArtId>) -> Result<Self, CommandError> {
        let items = project
            .page(page)
            .and_then(|p| p.siblings(parent))
            .ok_or_else(|| other("the artwork to combine is gone"))?
            .clone();
        Ok(Snapshot {
            page,
            parent,
            items,
        })
    }

    fn restore(self, project: &mut Project) -> Result<(), CommandError> {
        let list = project
            .page_mut(self.page)
            .and_then(|p| p.siblings_mut(self.parent))
            .ok_or_else(|| other("the artwork to restore is gone"))?;
        *list = self.items;
        Ok(())
    }
}

/// Replace operand nodes by result nodes (see the module documentation).
#[derive(Debug)]
pub struct CombineArt {
    /// The operands as they were when the result was computed, in any
    /// order.
    pub operands: Vec<ArtNode>,
    /// The nodes that take their place, bottom first.
    pub result: Vec<ArtNode>,
    label: String,
    before: Option<Snapshot>,
}

impl CombineArt {
    /// Replace `operands` (as they are now) by `result`; `label` is the
    /// undo step's name.
    pub fn new(operands: Vec<ArtNode>, result: Vec<ArtNode>, label: impl Into<String>) -> Self {
        CombineArt {
            operands,
            result,
            label: label.into(),
            before: None,
        }
    }
}

impl Command for CombineArt {
    fn changes(&self) -> ChangeSet {
        ChangeSet::document(ChangeFacet::Page)
    }

    fn label(&self) -> String {
        self.label.clone()
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let first = self
            .operands
            .first()
            .ok_or_else(|| other("give the artwork to combine"))?;
        let place = project
            .art_location(first.id)
            .ok_or_else(|| other(format!("artwork not found: {}", first.id)))?;
        let ids: Vec<ArtId> = self.operands.iter().map(|n| n.id).collect();
        for operand in &self.operands {
            let at = project
                .art_location(operand.id)
                .ok_or_else(|| other(format!("artwork not found: {}", operand.id)))?;
            if at.page != place.page || at.parents != place.parents {
                return Err(other(
                    "the artwork to combine must share one parent: all at the top level of one \
                     page, or all in one group",
                ));
            }
            if let Some(locked) = project.effective_lock(operand.id) {
                return Err(other(format!("artwork “{}” is locked", locked.name)));
            }
            project.check_not_clipping(operand.id).map_err(other)?;
            if project.art(operand.id) != Some(operand) {
                return Err(other(format!(
                    "artwork “{}” changed since the result was computed",
                    operand.name
                )));
            }
        }
        if let Some(used) = self
            .result
            .iter()
            .find(|n| !ids.contains(&n.id) && project.art(n.id).is_some())
        {
            return Err(other(format!("artwork id {} is already used", used.id)));
        }
        let snapshot = Snapshot::take(project, place.page, place.parent())?;
        let siblings = project
            .page_mut(place.page)
            .and_then(|p| p.siblings_mut(place.parent()))
            .ok_or_else(|| other("the artwork to combine is gone"))?;
        type Indexed = Vec<(usize, ArtNode)>;
        let (members, rest): (Indexed, Indexed) = std::mem::take(siblings)
            .into_iter()
            .enumerate()
            .partition(|(_, n)| ids.contains(&n.id));
        let topmost = members.last().map_or(0, |(i, _)| *i);
        let at = (topmost + 1 - members.len()).min(rest.len());
        let mut next: Vec<ArtNode> = rest.into_iter().map(|(_, n)| n).collect();
        next.splice(at..at, self.result.iter().cloned());
        *siblings = next;
        let valid = project
            .page(place.page)
            .ok_or_else(|| other(format!("page not found: {}", place.page)))
            .and_then(|p| Page::validate(p).map_err(|e| other(e.message)));
        if let Err(error) = valid {
            snapshot.restore(project)?;
            return Err(error);
        }
        project.refresh_schema_version();
        self.before = Some(snapshot);
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        self.before
            .take()
            .ok_or_else(|| other("nothing to restore"))?
            .restore(project)?;
        project.refresh_schema_version();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::art::{ArtKind, IDENTITY};
    use crate::command::{AddArt, AddPage, History};

    fn rect(name: &str, x: f64) -> ArtNode {
        let mut n = ArtNode::new(
            name,
            ArtKind::Rect {
                w: 10.0,
                h: 10.0,
                corner: 0.0,
            },
        );
        n.transform = [1.0, 0.0, 0.0, 1.0, x, 0.0];
        n
    }

    /// A page with rectangles A, B, C, D, bottom first.
    fn project() -> (Project, History, PageId, Vec<ArtNode>) {
        let mut project = Project::new("Combine");
        let mut history = History::new();
        let page = Page::new("Page 1", [595.0, 842.0]);
        let page_id = page.id;
        history
            .execute(&mut project, Box::new(AddPage { page, index: None }))
            .unwrap();
        let nodes: Vec<ArtNode> = ["A", "B", "C", "D"]
            .iter()
            .enumerate()
            .map(|(i, n)| rect(n, 20.0 * i as f64))
            .collect();
        for node in &nodes {
            history
                .execute(
                    &mut project,
                    Box::new(AddArt {
                        page: page_id,
                        node: node.clone(),
                        index: None,
                    }),
                )
                .unwrap();
        }
        (project, history, page_id, nodes)
    }

    fn names(project: &Project, page: PageId) -> Vec<String> {
        project
            .page(page)
            .unwrap()
            .items
            .iter()
            .map(|n| n.name.clone())
            .collect()
    }

    #[test]
    fn the_result_takes_the_topmost_operands_place_and_undo_restores_exactly() {
        let (mut project, mut history, page, nodes) = project();
        let before = serde_json::to_string(&project.pages).unwrap();
        let mut result = ArtNode::new(
            "AC",
            ArtKind::Rect {
                w: 50.0,
                h: 10.0,
                corner: 0.0,
            },
        );
        result.transform = IDENTITY;
        let command = CombineArt::new(
            vec![nodes[2].clone(), nodes[0].clone()],
            vec![result],
            "Unite “C”",
        );
        history.execute(&mut project, Box::new(command)).unwrap();
        // A and C go; the result is where C was among B, D.
        assert_eq!(names(&project, page), ["B", "AC", "D"]);
        assert_eq!(history.undo_label(), Some("Unite “C”"));
        history.undo(&mut project).unwrap();
        assert_eq!(serde_json::to_string(&project.pages).unwrap(), before);
        history.redo(&mut project).unwrap();
        assert_eq!(names(&project, page), ["B", "AC", "D"]);
    }

    #[test]
    fn locked_changed_and_missing_operands_are_refused_without_a_change() {
        let (mut project, mut history, page, nodes) = project();
        let before = serde_json::to_string(&project.pages).unwrap();
        let result = vec![rect("R", 0.0)];
        // Changed since computed.
        let mut stale = nodes[1].clone();
        stale.name = "Old".into();
        let e = history
            .execute(
                &mut project,
                Box::new(CombineArt::new(
                    vec![nodes[0].clone(), stale],
                    result.clone(),
                    "x",
                )),
            )
            .unwrap_err();
        assert!(e.to_string().contains("changed"), "{e}");
        // Missing.
        let e = history
            .execute(
                &mut project,
                Box::new(CombineArt::new(
                    vec![nodes[0].clone(), rect("Gone", 0.0)],
                    result.clone(),
                    "x",
                )),
            )
            .unwrap_err();
        assert!(e.to_string().contains("not found"), "{e}");
        // A result id already used elsewhere.
        let e = history
            .execute(
                &mut project,
                Box::new(CombineArt::new(
                    vec![nodes[0].clone(), nodes[1].clone()],
                    vec![nodes[3].clone()],
                    "x",
                )),
            )
            .unwrap_err();
        assert!(e.to_string().contains("already used"), "{e}");
        assert_eq!(serde_json::to_string(&project.pages).unwrap(), before);
        // Locked.
        project.page_mut(page).unwrap().items[1].locked = true;
        let locked = project.page(page).unwrap().items[1].clone();
        let e = history
            .execute(
                &mut project,
                Box::new(CombineArt::new(vec![nodes[0].clone(), locked], result, "x")),
            )
            .unwrap_err();
        assert!(e.to_string().contains("locked"), "{e}");
        assert_eq!(names(&project, page), ["A", "B", "C", "D"]);
    }
}
