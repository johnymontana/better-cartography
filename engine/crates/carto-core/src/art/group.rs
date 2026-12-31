//! Groups of artwork (#855): [`ArtKind::Group`] holds child nodes whose
//! transforms map into the group's own space, so a child's page transform is
//! `group · child` (ADR 0015: a nested node's page transform is
//! parent · … · node).
//!
//! # Rules
//!
//! - Groups nest at most [`MAX_GROUP_DEPTH`] deep: a leaf is depth 0, a group
//!   1 more than its deepest child.
//! - Every artwork id is unique across the page tree, children included, and
//!   a page holds at most [`MAX_ITEMS_PER_PAGE`] nodes counting children.
//! - Every nested node's page transform (`parent · … · node`) obeys the
//!   bounds a top-level node's transform does (finite, not singular, each
//!   entry within ±[`MAX_ART_EXTENT_PT`]), so the display list's nested
//!   `f32` transforms stay finite. A map frame inside a group stays rigid on
//!   the page: its page transform moves and turns it, never scales it (ADR
//!   0015, #895).
//! - A group has no fill or stroke slot of its own (its items carry their
//!   appearance stacks, #866); its bounds are the union of its children's through its
//!   transform (an empty group's is its origin).
//! - A locked group locks everything in it: [`Project::effective_lock`] names
//!   the node that refuses an edit, the group when an ancestor is locked.
//!   Hidden groups hide their children.
//!
//! The commands that build and take apart groups are
//! `carto_core::command::{GroupArt, UngroupArt, ReparentArt}`.

use std::collections::HashSet;

use super::transform::{Affine, compose};
use super::{
    ArtError, ArtField, ArtId, ArtKind, ArtNode, IDENTITY, MAX_ITEMS_PER_PAGE, Page, PageId,
    check_transform, frame,
};
use crate::project::Project;

/// The deepest groups nest: 64 groups inside one another.
pub const MAX_GROUP_DEPTH: usize = 64;

/// How deep `node`'s groups nest: 0 for a leaf, one more than its deepest
/// child for a group.
pub fn group_depth(node: &ArtNode) -> usize {
    match &node.kind {
        ArtKind::Group { children, .. } => 1 + children.iter().map(group_depth).max().unwrap_or(0),
        _ => 0,
    }
}

/// `node` and every node inside it, depth first, parents before children.
pub fn walk<'a>(node: &'a ArtNode, each: &mut impl FnMut(&'a ArtNode)) {
    each(node);
    if let ArtKind::Group { children, .. } = &node.kind {
        for child in children {
            walk(child, each);
        }
    }
}

/// How many nodes `nodes` hold, children included.
pub fn count(nodes: &[ArtNode]) -> usize {
    let mut n = 0;
    for node in nodes {
        walk(node, &mut |_| n += 1);
    }
    n
}

/// Every node in `nodes`' trees, depth first, parents before children.
pub fn all_nodes(nodes: &[ArtNode]) -> Vec<&ArtNode> {
    let mut out = Vec::new();
    for node in nodes {
        walk(node, &mut |n| out.push(n));
    }
    out
}

/// The nodes in `nodes`' trees that are drawn: visible, and in no hidden
/// group; depth first, parents before children.
pub fn visible_nodes(nodes: &[ArtNode]) -> Vec<&ArtNode> {
    fn visit<'a>(nodes: &'a [ArtNode], out: &mut Vec<&'a ArtNode>) {
        for node in nodes.iter().filter(|n| n.visible) {
            out.push(node);
            if let ArtKind::Group { children, .. } = &node.kind {
                visit(children, out);
            }
        }
    }
    let mut out = Vec::new();
    visit(nodes, &mut out);
    out
}

/// The first node in `node`'s tree (itself included) that is locked.
pub fn find_locked(node: &ArtNode) -> Option<&ArtNode> {
    let mut found = None;
    walk(node, &mut |n| {
        if found.is_none() && n.locked {
            found = Some(n);
        }
    });
    found
}

/// Add every id in `nodes`' trees to `ids`; the first id already there, if
/// any.
pub(super) fn collect_ids(nodes: &[ArtNode], ids: &mut HashSet<ArtId>) -> Option<ArtId> {
    let mut duplicate = None;
    for node in nodes {
        walk(node, &mut |n| {
            if !ids.insert(n.id) && duplicate.is_none() {
                duplicate = Some(n.id);
            }
        });
    }
    duplicate
}

/// A group's children checked: each valid, nested at most
/// [`MAX_GROUP_DEPTH`] deep, ids unique, at most [`MAX_ITEMS_PER_PAGE`]
/// nodes.
pub(super) fn validate(children: &[ArtNode]) -> Result<(), ArtError> {
    let children_field = |message: String| Err(ArtError::new(ArtField::Children, message));
    let depth = 1 + children.iter().map(group_depth).max().unwrap_or(0);
    if depth > MAX_GROUP_DEPTH {
        return children_field(format!(
            "groups nest {depth} deep; at most {MAX_GROUP_DEPTH} groups may be inside one another"
        ));
    }
    if count(children) > MAX_ITEMS_PER_PAGE {
        return children_field(format!(
            "a group holds more than {MAX_ITEMS_PER_PAGE} artwork items"
        ));
    }
    for child in children {
        child.validate()?;
    }
    if let Some(id) = collect_ids(children, &mut HashSet::new()) {
        return children_field(format!("artwork id {id} is used twice"));
    }
    Ok(())
}

/// Each node inside a group whose transform is `parent` checked in the
/// group's parent's space: its composed transform within the bounds a
/// node's own transform has, a map frame's (#895), a scale bar's
/// (#853) or a north arrow's (#865) rigid.
pub(super) fn check_nested(children: &[ArtNode], parent: &Affine) -> Result<(), ArtError> {
    for child in children {
        let world = compose(parent, &child.transform);
        check_transform(&child.name, &world).map_err(|e| ArtError {
            message: format!("artwork “{}” inside the group: {}", child.name, e.message),
            ..e
        })?;
        match &child.kind {
            ArtKind::TerrainFrame { .. } => {
                super::furniture::check_rigid("terrain frame", "size_pt", &world).map_err(|e| {
                    ArtError {
                        message: format!(
                            "terrain frame “{}” inside the group: {}",
                            child.name, e.message
                        ),
                        ..e
                    }
                })?
            }
            ArtKind::Frame { .. } => frame::validate_transform(&world).map_err(|e| ArtError {
                message: format!(
                    "map frame “{}” inside the group: {} (a group holding a map frame may move \
                     and turn but not scale or reflect it)",
                    child.name, e.message
                ),
                ..e
            })?,
            // A scale bar stays rigid in a group too (#853): a scaled bar
            // would not measure what its labels say.
            ArtKind::ScaleBar { .. } => {
                super::furniture::validate_transform(&world).map_err(|e| ArtError {
                    message: format!("scale bar “{}” inside the group: {}", child.name, e.message),
                    ..e
                })?
            }
            // A legend stays rigid in a group too (#856).
            ArtKind::Legend { .. } => {
                super::legend::validate_transform(&world).map_err(|e| ArtError {
                    message: format!("legend “{}” inside the group: {}", child.name, e.message),
                    ..e
                })?
            }
            // A north arrow too (#865): it is resized by its size_pt.
            ArtKind::NorthArrow { .. } => {
                super::furniture::check_rigid("north arrow", "size_pt", &world).map_err(|e| {
                    ArtError {
                        message: format!(
                            "north arrow “{}” inside the group: {}",
                            child.name, e.message
                        ),
                        ..e
                    }
                })?
            }
            ArtKind::Group { children, .. } => check_nested(children, &world)?,
            ArtKind::Ellipse { .. }
            | ArtKind::Polygon { .. }
            | ArtKind::Star { .. }
            | ArtKind::Line { .. }
            | ArtKind::Rect { .. }
            | ArtKind::Path { .. }
            | ArtKind::Text { .. }
            | ArtKind::Image { .. }
            | ArtKind::SymbolInstance { .. }
            | ArtKind::Attribution { .. } => {}
        }
    }
    Ok(())
}

/// `[min_x, min_y, max_x, max_y]` of `children` through `t` (the group's
/// transform after its parents'): the union of theirs, or `t`'s origin for
/// an empty group.
pub(crate) fn bounds(children: &[ArtNode], t: &Affine) -> [f64; 4] {
    if children.is_empty() {
        return [t[4], t[5], t[4], t[5]];
    }
    children.iter().map(|c| c.bounds_in(t)).fold(EMPTY, union)
}

const EMPTY: [f64; 4] = [
    f64::INFINITY,
    f64::INFINITY,
    f64::NEG_INFINITY,
    f64::NEG_INFINITY,
];

fn union(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[2].max(b[2]),
        a[3].max(b[3]),
    ]
}

/// Artwork `id` anywhere in `nodes`' trees, with its transform to the space
/// `nodes` are in (`parent · … · node`): the page transform when `nodes`
/// are a page's items. How a path text finds its path (#851) in a group.
pub fn find_placed(nodes: &[ArtNode], id: ArtId) -> Option<(&ArtNode, Affine)> {
    find_in(nodes, id, &IDENTITY)
}

fn find_in<'a>(nodes: &'a [ArtNode], id: ArtId, parent: &Affine) -> Option<(&'a ArtNode, Affine)> {
    for node in nodes {
        let t = compose(parent, &node.transform);
        if node.id == id {
            return Some((node, t));
        }
        if let ArtKind::Group { children, .. } = &node.kind
            && let Some(found) = find_in(children, id, &t)
        {
            return Some(found);
        }
    }
    None
}

/// Where a node is in its page's tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtLocation {
    pub page: PageId,
    /// The groups it is in, outermost first; empty at the page's top level.
    pub parents: Vec<ArtId>,
    /// Its position among its siblings, bottom first.
    pub index: usize,
}

impl ArtLocation {
    /// The group it is directly in; `None` at the top level.
    pub fn parent(&self) -> Option<ArtId> {
        self.parents.last().copied()
    }
}

/// The index path to `id` in `nodes`: the index at each level, outermost
/// first.
fn path_to(nodes: &[ArtNode], id: ArtId, path: &mut Vec<usize>) -> bool {
    for (i, node) in nodes.iter().enumerate() {
        path.push(i);
        if node.id == id {
            return true;
        }
        if let ArtKind::Group { children, .. } = &node.kind
            && path_to(children, id, path)
        {
            return true;
        }
        path.pop();
    }
    false
}

impl Page {
    /// The index path to artwork `id`: its index among the page's items,
    /// then among that group's children, and so on.
    pub fn art_path(&self, id: ArtId) -> Option<Vec<usize>> {
        let mut path = Vec::new();
        path_to(&self.items, id, &mut path).then_some(path)
    }

    /// The nodes along `path`, outermost first (the last is the node).
    pub fn nodes_along(&self, path: &[usize]) -> Option<Vec<&ArtNode>> {
        let mut nodes = Vec::with_capacity(path.len());
        let mut level = &self.items;
        for &i in path {
            let node = level.get(i)?;
            nodes.push(node);
            if let ArtKind::Group { children, .. } = &node.kind {
                level = children;
            }
        }
        Some(nodes)
    }

    /// Artwork `id`, anywhere in the page's tree.
    pub fn art(&self, id: ArtId) -> Option<&ArtNode> {
        let path = self.art_path(id)?;
        self.nodes_along(&path)?.pop()
    }

    pub fn art_mut(&mut self, id: ArtId) -> Option<&mut ArtNode> {
        let path = self.art_path(id)?;
        let (last, outer) = path.split_last()?;
        let mut level = &mut self.items;
        for &i in outer {
            level = match &mut level.get_mut(i)?.kind {
                ArtKind::Group { children, .. } => children,
                _ => return None,
            };
        }
        level.get_mut(*last)
    }

    /// The list `parent`'s children are in: the page's items for `None`,
    /// a group's children; `None` when `parent` is not a group of the page.
    pub fn siblings_mut(&mut self, parent: Option<ArtId>) -> Option<&mut Vec<ArtNode>> {
        match parent {
            None => Some(&mut self.items),
            Some(id) => match &mut self.art_mut(id)?.kind {
                ArtKind::Group { children, .. } => Some(children),
                _ => None,
            },
        }
    }

    /// The list `parent`'s children are in (see [`siblings_mut`](Self::siblings_mut)).
    pub fn siblings(&self, parent: Option<ArtId>) -> Option<&Vec<ArtNode>> {
        match parent {
            None => Some(&self.items),
            Some(id) => match &self.art(id)?.kind {
                ArtKind::Group { children, .. } => Some(children),
                _ => None,
            },
        }
    }
}

impl Project {
    /// Where artwork `id` is: its page, the groups it is in and its index
    /// among its siblings.
    pub fn art_location(&self, id: ArtId) -> Option<ArtLocation> {
        self.pages.iter().find_map(|page| {
            let path = page.art_path(id)?;
            let nodes = page.nodes_along(&path)?;
            Some(ArtLocation {
                page: page.id,
                parents: nodes[..nodes.len() - 1].iter().map(|n| n.id).collect(),
                index: *path.last()?,
            })
        })
    }

    /// The nodes from the top level down to `id`, outermost first (the last
    /// is the node itself).
    pub fn art_chain(&self, id: ArtId) -> Option<Vec<&ArtNode>> {
        self.pages.iter().find_map(|page| {
            let path = page.art_path(id)?;
            page.nodes_along(&path)
        })
    }

    /// The transform from artwork `id`'s space to the page: its groups'
    /// and its own, composed (`parent · … · node`).
    pub fn world_transform(&self, id: ArtId) -> Option<Affine> {
        Some(
            self.art_chain(id)?
                .iter()
                .fold(IDENTITY, |t, n| compose(&t, &n.transform)),
        )
    }

    /// The transform from the space artwork `id` is placed in to the page:
    /// its groups' composed, the identity at the top level.
    pub fn parent_transform(&self, id: ArtId) -> Option<Affine> {
        let chain = self.art_chain(id)?;
        Some(
            chain[..chain.len() - 1]
                .iter()
                .fold(IDENTITY, |t, n| compose(&t, &n.transform)),
        )
    }

    /// The node that keeps artwork `id` from being edited: itself when it is
    /// locked, else the nearest group it is in that is locked; `None` when
    /// it can be edited (or does not exist).
    pub fn effective_lock(&self, id: ArtId) -> Option<&ArtNode> {
        self.art_chain(id)?.into_iter().rev().find(|n| n.locked)
    }

    /// Whether artwork `id` and every group it is in are visible.
    pub fn effectively_visible(&self, id: ArtId) -> bool {
        self.art_chain(id)
            .is_some_and(|chain| chain.iter().all(|n| n.visible))
    }
}

#[cfg(test)]
mod tests;
