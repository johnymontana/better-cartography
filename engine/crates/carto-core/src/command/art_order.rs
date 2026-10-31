//! Stacking order of a page's artwork (#846): bring nodes to the front,
//! send them to the back, or move them one step forward or backward, as
//! one undo step that stores the page's previous order. Nodes in a group
//! (#855) move among their siblings in it.

use serde::{Deserialize, Serialize};

use super::{ChangeFacet, ChangeSet, Command, CommandError};
use crate::art::{ArtId, ArtNode, Page, PageId};
use crate::project::Project;

/// Where [`ReorderArt`] moves its nodes in their page's stacking order
/// (bottom first: the last item draws on top). The moved nodes keep their
/// order relative to each other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ArtOrder {
    /// Above every other node.
    Front,
    /// Below every other node.
    Back,
    /// Each one step up, past the next node above that is not moved.
    Forward,
    /// Each one step down, past the next node below that is not moved.
    Backward,
}

impl ArtOrder {
    pub const ALL: [ArtOrder; 4] = [
        ArtOrder::Front,
        ArtOrder::Back,
        ArtOrder::Forward,
        ArtOrder::Backward,
    ];

    /// `"front"`, `"back"`, `"forward"` or `"backward"`.
    pub const fn name(self) -> &'static str {
        match self {
            ArtOrder::Front => "front",
            ArtOrder::Back => "back",
            ArtOrder::Forward => "forward",
            ArtOrder::Backward => "backward",
        }
    }

    /// The Undo label: "Bring to front".
    pub const fn label(self) -> &'static str {
        match self {
            ArtOrder::Front => "Bring to front",
            ArtOrder::Back => "Send to back",
            ArtOrder::Forward => "Bring forward",
            ArtOrder::Backward => "Send backward",
        }
    }

    /// `order` (a page's item ids, bottom first) with the ids in `moved`
    /// moved as this says. Ids in `moved` that are not in `order` are
    /// ignored.
    pub fn apply(self, order: &[ArtId], moved: &[ArtId]) -> Vec<ArtId> {
        let is_moved = |id: &ArtId| moved.contains(id);
        let mut next = order.to_vec();
        match self {
            ArtOrder::Front | ArtOrder::Back => {
                let (picked, rest): (Vec<ArtId>, Vec<ArtId>) =
                    order.iter().copied().partition(|id| is_moved(id));
                next = if self == ArtOrder::Front {
                    [rest, picked].concat()
                } else {
                    [picked, rest].concat()
                };
            }
            // From the top down, so a run of moved nodes moves as a block.
            ArtOrder::Forward => {
                for i in (0..next.len().saturating_sub(1)).rev() {
                    if is_moved(&next[i]) && !is_moved(&next[i + 1]) {
                        next.swap(i, i + 1);
                    }
                }
            }
            ArtOrder::Backward => {
                for i in 1..next.len() {
                    if is_moved(&next[i]) && !is_moved(&next[i - 1]) {
                        next.swap(i, i - 1);
                    }
                }
            }
        }
        next
    }
}

impl std::str::FromStr for ArtOrder {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let s = s.trim().to_ascii_lowercase();
        ArtOrder::ALL
            .into_iter()
            .find(|o| o.name() == s)
            .ok_or_else(|| {
                format!(
                    "unknown stacking order {s:?}; one of {}",
                    ArtOrder::ALL.map(ArtOrder::name).join(", ")
                )
            })
    }
}

fn page_not_found(id: PageId) -> CommandError {
    CommandError::Other(format!("page not found: {id}"))
}

/// The sibling list `parent` holds on `page` (the page's items for `None`).
fn siblings<'a>(
    page: &'a mut Page,
    parent: Option<ArtId>,
) -> Result<&'a mut Vec<ArtNode>, CommandError> {
    let name = page.name.clone();
    page.siblings_mut(parent)
        .ok_or_else(|| CommandError::Other(format!("the group is not on page “{name}”")))
}

/// Put `parent`'s children on `page` (the page's items for `None`) in the
/// order of `ids`, a permutation of them.
fn permute(page: &mut Page, parent: Option<ArtId>, ids: &[ArtId]) -> Result<(), CommandError> {
    let name = page.name.clone();
    let list = siblings(page, parent)?;
    if ids.len() != list.len() {
        return Err(CommandError::Other(format!(
            "page “{name}” has {} items there, not {}",
            list.len(),
            ids.len()
        )));
    }
    let mut items: Vec<Option<_>> = std::mem::take(list).into_iter().map(Some).collect();
    let mut next = Vec::with_capacity(items.len());
    for id in ids {
        match items
            .iter()
            .position(|n| n.as_ref().is_some_and(|n| n.id == *id))
        {
            Some(i) => next.push(items[i].take().expect("found above")),
            None => {
                // Put back what is left, in its order, so nothing is lost.
                next.extend(items.into_iter().flatten());
                *list = next;
                return Err(CommandError::Other(format!(
                    "artwork {id} is not on page “{name}”"
                )));
            }
        }
    }
    *list = next;
    Ok(())
}

/// Move nodes of one page in its stacking order ([`ArtOrder`]): among the
/// page's items, or among the children of the group they are in (#855).
/// Refused when a node is not on the page, the nodes are not siblings, or
/// one is locked or in a locked group; revert puts back the previous order.
#[derive(Debug)]
pub struct ReorderArt {
    pub page: PageId,
    pub ids: Vec<ArtId>,
    pub order: ArtOrder,
    /// The group the nodes are in and their siblings' ids, bottom first,
    /// before `apply`.
    previous: Option<(Option<ArtId>, Vec<ArtId>)>,
}

impl ReorderArt {
    pub fn new(page: PageId, ids: Vec<ArtId>, order: ArtOrder) -> Self {
        ReorderArt {
            page,
            ids,
            order,
            previous: None,
        }
    }
}

impl Command for ReorderArt {
    fn changes(&self) -> ChangeSet {
        ChangeSet::document(ChangeFacet::Page)
    }

    fn label(&self) -> String {
        self.order.label().into()
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let page_name = project
            .page(self.page)
            .ok_or_else(|| page_not_found(self.page))?
            .name
            .clone();
        let mut parent = None;
        for (i, id) in self.ids.iter().enumerate() {
            let at = project
                .art_location(*id)
                .filter(|at| at.page == self.page)
                .ok_or_else(|| {
                    CommandError::Other(format!("artwork {id} is not on page “{page_name}”"))
                })?;
            if i == 0 {
                parent = at.parent();
            } else if at.parent() != parent {
                return Err(CommandError::Other(
                    "the artwork to reorder must share one parent".into(),
                ));
            }
            if let Some(node) = project.effective_lock(*id) {
                return Err(CommandError::Other(format!(
                    "artwork “{}” is locked",
                    node.name
                )));
            }
        }
        let page = project
            .page_mut(self.page)
            .ok_or_else(|| page_not_found(self.page))?;
        let current: Vec<ArtId> = siblings(page, parent)?.iter().map(|n| n.id).collect();
        let next = self.order.apply(&current, &self.ids);
        permute(page, parent, &next)?;
        self.previous = Some((parent, current));
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let (parent, previous) = self
            .previous
            .take()
            .ok_or_else(|| CommandError::Other("nothing to restore".into()))?;
        let page = project
            .page_mut(self.page)
            .ok_or_else(|| page_not_found(self.page))?;
        permute(page, parent, &previous)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::art::{ArtKind, ArtNode};
    use crate::command::History;

    fn ids(n: usize) -> Vec<ArtId> {
        (0..n).map(|_| ArtId::new()).collect()
    }

    #[test]
    fn orders_keep_the_moved_nodes_relative_order() {
        let [a, b, c, d, e] = ids(5).try_into().unwrap();
        let order = [a, b, c, d, e];
        assert_eq!(ArtOrder::Front.apply(&order, &[d, b]), [a, c, e, b, d]);
        assert_eq!(ArtOrder::Back.apply(&order, &[d, b]), [b, d, a, c, e]);
        assert_eq!(ArtOrder::Forward.apply(&order, &[b, d]), [a, c, b, e, d]);
        assert_eq!(ArtOrder::Backward.apply(&order, &[b, d]), [b, a, d, c, e]);
        // A block moves together, and a node already at the end stays.
        assert_eq!(ArtOrder::Forward.apply(&order, &[a, b]), [c, a, b, d, e]);
        assert_eq!(ArtOrder::Forward.apply(&order, &[e]), order);
        assert_eq!(ArtOrder::Backward.apply(&order, &[a, c]), [a, c, b, d, e]);
        assert_eq!(ArtOrder::Front.apply(&order, &[d, e]), order);
        assert_eq!("Forward".parse(), Ok(ArtOrder::Forward));
        assert!(
            "up".parse::<ArtOrder>()
                .unwrap_err()
                .contains("front, back")
        );
    }

    #[test]
    fn reorder_applies_and_reverts_exactly_and_refuses_locked_or_foreign_nodes() {
        let mut p = Project::new("Order");
        let mut page = Page::new("One", [100.0, 100.0]);
        for i in 0..4 {
            page.items.push(ArtNode::new(
                format!("n{i}"),
                ArtKind::Rect {
                    w: 1.0,
                    h: 1.0,
                    corner: 0.0,
                },
            ));
        }
        let page_id = page.id;
        let item = |p: &Project, i: usize| p.pages[0].items[i].id;
        p.pages.push(page);
        let original = p.pages[0].clone();
        let first = item(&p, 0);
        let mut h = History::new();
        h.execute(
            &mut p,
            Box::new(ReorderArt::new(page_id, vec![first], ArtOrder::Front)),
        )
        .unwrap();
        assert_eq!(item(&p, 3), first);
        assert_eq!(h.undo_label(), Some("Bring to front"));
        h.undo(&mut p).unwrap();
        assert_eq!(p.pages[0], original);
        h.redo(&mut p).unwrap();
        assert_eq!(item(&p, 3), first);
        h.undo(&mut p).unwrap();
        // A locked node, or one not on the page, refuses the whole step.
        p.pages[0].items[1].locked = true;
        let locked = item(&p, 1);
        let before = p.clone();
        for ids in [vec![first, locked], vec![first, ArtId::new()]] {
            let mut cmd = ReorderArt::new(page_id, ids, ArtOrder::Back);
            assert!(cmd.apply(&mut p).is_err());
            assert_eq!(p, before);
        }
        assert!(
            ReorderArt::new(PageId::new(), vec![first], ArtOrder::Back)
                .apply(&mut p)
                .is_err()
        );
    }
}
