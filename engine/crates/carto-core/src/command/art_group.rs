//! Grouping page artwork (#855): put sibling nodes into a new group, take a
//! group apart, and move a node into a group, out of one or among its
//! siblings, each as one undo step that keeps every node where it is on
//! the page (ADR 0015: a nested node's page transform is
//! `parent · … · node`).
//!
//! - [`GroupArt`] puts nodes that share one parent into a new group with
//!   the identity transform, at the place of the topmost of them, keeping
//!   their order; their transforms are unchanged.
//! - [`UngroupArt`] puts a group's children in its place, each child's
//!   transform becoming `group · child`; the children of a hidden group stay
//!   hidden.
//! - [`ReparentArt`] moves a node into a group or to the page's top level,
//!   at an index among its new siblings, its transform becoming
//!   `newParent⁻¹ · oldWorld`.
//!
//! Each refuses, with the project unchanged, a missing node, a node or
//! destination that is locked or inside a locked group, a group nested more
//! than [`MAX_GROUP_DEPTH`] deep, and a result that is not a valid page;
//! [`ReparentArt`] also a destination that is not a group, inside the node
//! itself or on another page. [`GroupArt`] and [`ReparentArt`] refuse to
//! take a clipping group's clip child out of it (#879), or a masked group's
//! mask child (#882). Each stores the
//! sibling list it changed (the nearest list holding every change) before
//! `apply` and puts it back on `revert`, so undo restores the tree exactly.
//!
//! [`MAX_GROUP_DEPTH`]: crate::art::MAX_GROUP_DEPTH

use super::{ChangeFacet, ChangeSet, Command, CommandError};
use crate::art::group::find_locked;
use crate::art::transform::{compose, invert};
use crate::art::{Appearance, ArtId, ArtKind, ArtNode, IDENTITY, Page, PageId};
use crate::project::Project;

fn other(message: impl Into<String>) -> CommandError {
    CommandError::Other(message.into())
}

fn art_not_found(id: ArtId) -> CommandError {
    other(format!("artwork not found: {id}"))
}

fn locked(node: &ArtNode) -> CommandError {
    other(format!("artwork “{}” is locked", node.name))
}

/// Refuse when `id`, or a group it is in, is locked.
fn check_unlocked(project: &Project, id: ArtId) -> Result<(), CommandError> {
    match project.effective_lock(id) {
        Some(node) => Err(locked(node)),
        None => Ok(()),
    }
}

/// The sibling list `parent` holds on `page`, stored before an edit and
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
            .ok_or_else(|| other("the group to change is gone"))?
            .clone();
        Ok(Snapshot {
            page,
            parent,
            items,
        })
    }

    /// Put the stored list back.
    fn restore(self, project: &mut Project) -> Result<(), CommandError> {
        let list = project
            .page_mut(self.page)
            .and_then(|p| p.siblings_mut(self.parent))
            .ok_or_else(|| other("the group to restore is gone"))?;
        *list = self.items;
        Ok(())
    }
}

/// Check the page `page` after an edit; on failure put `snapshot` back and
/// report why.
fn validate_or_restore(
    project: &mut Project,
    page: PageId,
    snapshot: &Snapshot,
) -> Result<(), CommandError> {
    let result = project
        .page(page)
        .ok_or_else(|| other(format!("page not found: {page}")))
        .and_then(|p| Page::validate(p).map_err(|e| other(e.message)));
    if let Err(error) = result {
        snapshot.clone().restore(project)?;
        return Err(error);
    }
    Ok(())
}

/// Place a snapshot directly above its frame, optionally suppressing the
/// originals in that frame only. Both changes share one page history step.
#[derive(Debug)]
pub struct FreezeArt {
    pub frame: ArtId,
    pub group: ArtNode,
    pub hide: Vec<crate::LayerId>,
    before: Option<crate::art::FrameView>,
}

impl FreezeArt {
    pub fn new(frame: ArtId, group: ArtNode, hide: Vec<crate::LayerId>) -> Self {
        Self {
            frame,
            group,
            hide,
            before: None,
        }
    }
}

impl Command for FreezeArt {
    fn changes(&self) -> ChangeSet {
        ChangeSet::document(ChangeFacet::Page)
    }

    fn label(&self) -> String {
        "Freeze layers to artwork".into()
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        check_unlocked(project, self.frame)?;
        let place = project
            .art_location(self.frame)
            .ok_or_else(|| art_not_found(self.frame))?;
        let page = project.page_mut(place.page).expect("located page");
        let siblings = page.siblings_mut(place.parent()).expect("located siblings");
        let ArtKind::Frame { view, .. } = &mut siblings[place.index].kind else {
            return Err(other("freeze needs a map frame"));
        };
        self.before = Some(view.clone());
        for layer in &self.hide {
            view.overrides.entry(*layer).or_default().visible = Some(false);
        }
        siblings.insert(place.index + 1, self.group.clone());
        if let Err(error) = page.validate() {
            self.revert(project)?;
            return Err(other(error.message));
        }
        project.refresh_schema_version();
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let place = project
            .art_location(self.frame)
            .ok_or_else(|| art_not_found(self.frame))?;
        let siblings = project
            .page_mut(place.page)
            .expect("located page")
            .siblings_mut(place.parent())
            .expect("located siblings");
        if siblings.get(place.index + 1).map(|n| n.id) != Some(self.group.id) {
            return Err(art_not_found(self.group.id));
        }
        let ArtKind::Frame { view, .. } = &mut siblings[place.index].kind else {
            return Err(other("freeze needs a map frame"));
        };
        *view = self
            .before
            .take()
            .ok_or_else(|| other("no frame state to restore"))?;
        siblings.remove(place.index + 1);
        project.refresh_schema_version();
        Ok(())
    }
}

/// Put sibling nodes into a new group (see the module documentation).
#[derive(Debug)]
pub struct GroupArt {
    /// The nodes, in any order; they keep their stacking order.
    pub ids: Vec<ArtId>,
    /// The new group's id and name.
    pub group_id: ArtId,
    pub name: String,
    before: Option<Snapshot>,
}

impl GroupArt {
    pub fn new(ids: Vec<ArtId>, name: impl Into<String>) -> Self {
        GroupArt {
            ids,
            group_id: ArtId::new(),
            name: name.into(),
            before: None,
        }
    }
}

impl Command for GroupArt {
    fn changes(&self) -> ChangeSet {
        ChangeSet::document(ChangeFacet::Page)
    }

    fn label(&self) -> String {
        format!("Group “{}”", self.name)
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let first = *self
            .ids
            .first()
            .ok_or_else(|| other("give at least one artwork item to group"))?;
        let place = project
            .art_location(first)
            .ok_or_else(|| art_not_found(first))?;
        if project.art(self.group_id).is_some() {
            return Err(other(format!(
                "artwork id {} is already used",
                self.group_id
            )));
        }
        for id in &self.ids {
            let at = project
                .art_location(*id)
                .ok_or_else(|| art_not_found(*id))?;
            if at.page != place.page || at.parents != place.parents {
                return Err(other(
                    "the artwork to group must share one parent: all at the top level of one \
                     page, or all in one group",
                ));
            }
            check_unlocked(project, *id)?;
            // Grouped, a clip child would leave the group it clips (#879).
            project.check_not_clipping(*id).map_err(other)?;
        }
        let snapshot = Snapshot::take(project, place.page, place.parent())?;
        let siblings = project
            .page_mut(place.page)
            .and_then(|p| p.siblings_mut(place.parent()))
            .ok_or_else(|| other("the group to change is gone"))?;
        type Indexed = Vec<(usize, ArtNode)>;
        let (members, rest): (Indexed, Indexed) = std::mem::take(siblings)
            .into_iter()
            .enumerate()
            .partition(|(_, n)| self.ids.contains(&n.id));
        let topmost = members.last().map_or(0, |(i, _)| *i);
        let at = topmost + 1 - members.len();
        let mut group = ArtNode::new(
            self.name.clone(),
            ArtKind::Group {
                children: members.into_iter().map(|(_, n)| n).collect(),
                clip: None,
                mask: None,
            },
        );
        group.id = self.group_id;
        group.transform = IDENTITY;
        group.appearance = Appearance::none();
        let mut next: Vec<ArtNode> = rest.into_iter().map(|(_, n)| n).collect();
        next.insert(at.min(next.len()), group);
        *siblings = next;
        validate_or_restore(project, place.page, &snapshot)?;
        self.before = Some(snapshot);
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        self.before
            .take()
            .ok_or_else(|| other("nothing to restore"))?
            .restore(project)
    }
}

/// Put a group's children in its place (see the module documentation).
#[derive(Debug)]
pub struct UngroupArt {
    pub id: ArtId,
    name: String,
    before: Option<Snapshot>,
}

impl UngroupArt {
    pub fn new(id: ArtId) -> Self {
        UngroupArt {
            id,
            name: String::new(),
            before: None,
        }
    }
}

impl Command for UngroupArt {
    fn changes(&self) -> ChangeSet {
        ChangeSet::document(ChangeFacet::Page)
    }

    fn label(&self) -> String {
        format!("Ungroup “{}”", self.name)
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let place = project
            .art_location(self.id)
            .ok_or_else(|| art_not_found(self.id))?;
        check_unlocked(project, self.id)?;
        let group = project.art(self.id).ok_or_else(|| art_not_found(self.id))?;
        let ArtKind::Group { children, .. } = &group.kind else {
            return Err(other(format!(
                "artwork “{}” is a {}, not a group",
                group.name,
                group.kind.noun()
            )));
        };
        // Each child's transform changes: a locked one refuses.
        if let Some(child) = children.iter().find(|c| c.locked) {
            return Err(locked(child));
        }
        self.name = group.name.clone();
        let snapshot = Snapshot::take(project, place.page, place.parent())?;
        let siblings = project
            .page_mut(place.page)
            .and_then(|p| p.siblings_mut(place.parent()))
            .ok_or_else(|| other("the group to change is gone"))?;
        let group = siblings.remove(place.index);
        let ArtKind::Group { children, .. } = group.kind else {
            unreachable!("checked above");
        };
        let baked = children.into_iter().map(|mut child| {
            child.transform = compose(&group.transform, &child.transform);
            child.visible &= group.visible;
            child
        });
        siblings.splice(place.index..place.index, baked);
        validate_or_restore(project, place.page, &snapshot)?;
        self.before = Some(snapshot);
        project.refresh_schema_version();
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

/// Move a node into a group, to the top level or among its siblings (see
/// the module documentation).
#[derive(Debug)]
pub struct ReparentArt {
    pub id: ArtId,
    /// The group to move into; the page's top level when `None`.
    pub parent: Option<ArtId>,
    /// The position among the new siblings (without the node), bottom
    /// first; clamped to the end, and the end (on top) when `None`.
    pub index: Option<usize>,
    name: String,
    before: Option<Snapshot>,
}

impl ReparentArt {
    pub fn new(id: ArtId, parent: Option<ArtId>, index: Option<usize>) -> Self {
        ReparentArt {
            id,
            parent,
            index,
            name: String::new(),
            before: None,
        }
    }
}

impl Command for ReparentArt {
    fn changes(&self) -> ChangeSet {
        ChangeSet::document(ChangeFacet::Page)
    }

    fn label(&self) -> String {
        format!("Move “{}”", self.name)
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let from = project
            .art_location(self.id)
            .ok_or_else(|| art_not_found(self.id))?;
        // Leaving a locked group edits it, as moving a locked node does.
        check_unlocked(project, self.id)?;
        // A group's clip child stays in it until the clip is released (#879).
        if self.parent != from.parent() {
            project.check_not_clipping(self.id).map_err(other)?;
        }
        let node = project.art(self.id).ok_or_else(|| art_not_found(self.id))?;
        self.name = node.name.clone();
        let old_world = project
            .world_transform(self.id)
            .ok_or_else(|| art_not_found(self.id))?;
        // Where it goes: the target's chain, which must not hold the node.
        let (target_chain, target_world) = match self.parent {
            None => (Vec::new(), IDENTITY),
            Some(target) => {
                let to = project
                    .art_location(target)
                    .ok_or_else(|| art_not_found(target))?;
                if to.page != from.page {
                    return Err(other(
                        "artwork moves into a group on its own page only; move it to the \
                         other page's top level first",
                    ));
                }
                if target == self.id || to.parents.contains(&self.id) {
                    return Err(other(format!(
                        "“{}” cannot go into itself or a group inside it",
                        node.name
                    )));
                }
                let group = project.art(target).ok_or_else(|| art_not_found(target))?;
                if !matches!(group.kind, ArtKind::Group { .. }) {
                    return Err(other(format!(
                        "artwork “{}” is a {}, not a group",
                        group.name,
                        group.kind.noun()
                    )));
                }
                check_unlocked(project, target)?;
                let mut chain = to.parents;
                chain.push(target);
                let world = project
                    .world_transform(target)
                    .ok_or_else(|| art_not_found(target))?;
                (chain, world)
            }
        };
        let inverse = invert(&target_world)
            .ok_or_else(|| other("the destination group's transform cannot be inverted"))?;
        // The nearest list holding both the old and the new place.
        let common = from
            .parents
            .iter()
            .zip(&target_chain)
            .take_while(|(a, b)| a == b)
            .map(|(a, _)| *a)
            .last();
        let snapshot = Snapshot::take(project, from.page, common)?;
        let page = project
            .page_mut(from.page)
            .ok_or_else(|| other("the page is gone"))?;
        let mut node = page
            .siblings_mut(from.parent())
            .ok_or_else(|| other("the group to change is gone"))?
            .remove(from.index);
        node.transform = compose(&inverse, &old_world);
        let Some(siblings) = page.siblings_mut(self.parent) else {
            snapshot.restore(project)?;
            return Err(other("the destination group is gone"));
        };
        let index = self.index.unwrap_or(siblings.len()).min(siblings.len());
        siblings.insert(index, node);
        validate_or_restore(project, from.page, &snapshot)?;
        self.before = Some(snapshot);
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        self.before
            .take()
            .ok_or_else(|| other("nothing to restore"))?
            .restore(project)
    }
}

/// The first locked node in `nodes`' trees: removing them would remove it.
pub fn locked_in(nodes: &[ArtNode]) -> Option<&ArtNode> {
    nodes.iter().find_map(find_locked)
}

/// Replace a reviewed profile's children atomically, or remove just the data
/// link. Preserve the group's identity, position in the tree and transform.
#[derive(Debug)]
pub struct UpdateRouteProfile {
    pub before: Box<ArtNode>,
    pub after: Box<ArtNode>,
}

impl Command for UpdateRouteProfile {
    fn changes(&self) -> ChangeSet {
        ChangeSet::document(ChangeFacet::Page)
    }
    fn label(&self) -> String {
        if self.after.route_profile.is_some() {
            "Update Route Profile".into()
        } else {
            "Detach Route Profile".into()
        }
    }
    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let id = self.before.id;
        check_unlocked(project, id)?;
        if let Some(node) = find_locked(&self.before) {
            return Err(locked(node));
        }
        if self.before.route_profile.is_none()
            || project.art(id) != Some(self.before.as_ref())
            || id != self.after.id
            || self.before.transform != self.after.transform
            || !matches!(self.after.kind, ArtKind::Group { .. })
        {
            return Err(other("The route profile changed. Review it again."));
        }
        let location = project.art_location(id).ok_or_else(|| art_not_found(id))?;
        let page = project
            .page_mut(location.page)
            .ok_or_else(|| art_not_found(id))?;
        *page.art_mut(id).ok_or_else(|| art_not_found(id))? = (*self.after).clone();
        if let Err(e) = page.validate() {
            *page.art_mut(id).ok_or_else(|| art_not_found(id))? = (*self.before).clone();
            return Err(other(e.message));
        }
        project.refresh_schema_version();
        Ok(())
    }
    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let id = self.before.id;
        *project.art_mut(id).ok_or_else(|| art_not_found(id))? = (*self.before).clone();
        project.refresh_schema_version();
        Ok(())
    }
}

#[cfg(test)]
mod tests;
