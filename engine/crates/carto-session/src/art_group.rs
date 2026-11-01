//! Groups of page artwork (#855): group sibling nodes, take a group apart,
//! and move a node into a group, out of one or among its siblings, each as
//! one undo step through `carto_core::command::{GroupArt, UngroupArt,
//! ReparentArt}`; and hit-test the children of one group, as the Layout
//! canvas's isolation does. One engine model for the canvas and the Items
//! on This Page list, the CLI (`carto art group|ungroup|reparent`), the FFI
//! (`Engine.art_group`, `art_ungroup`, `art_reparent`, `art_hit_scoped`)
//! and the `art.tree.group`, `art.tree.ungroup` and `art.tree.move` rows.
//!
//! Every edit keeps each node where it is on the page (ADR 0015: a nested
//! node's page transform is `parent · … · node`), and refuses, with nothing
//! changed, a node that is missing, locked or in a locked group (the
//! message names the locked node, the group when it is the group), a
//! cycle, nesting past `MAX_GROUP_DEPTH` and a move to another page.

use carto_core::art::hit::{ArtHit, hit_group, hit_scope};
use carto_core::art::{ArtId, ArtKind, IDENTITY, MAX_GROUP_DEPTH};
use carto_core::command::{GroupArt, ReparentArt, UngroupArt};

use crate::art::shaped_local_bounds;
use crate::{ArtHits, ArtRecord, Session, SessionError, ValidationProblem};

fn problem(path: &str, code: &str, message: impl Into<String>) -> SessionError {
    SessionError::Validation(vec![ValidationProblem {
        path: path.into(),
        code: code.into(),
        message: message.into(),
    }])
}

fn range(path: &str, message: impl Into<String>) -> SessionError {
    problem(path, "range", message)
}

impl Session {
    fn art_id(&self, id: &str) -> Result<ArtId, SessionError> {
        Ok(self.art_get(id)?.node.id)
    }

    /// Put sibling nodes into a new group named `name` ("Group <n>" when
    /// `None`) with the identity transform, at the place of the topmost of
    /// them, as one undo step ("Group “Group 1”"); the group's record.
    /// Refused, with nothing changed, when an id is missing, locked or in a
    /// locked group, the nodes do not share one parent, or the group would
    /// nest more than `MAX_GROUP_DEPTH` deep.
    pub fn art_group(
        &mut self,
        art_ids: &[String],
        name: Option<&str>,
    ) -> Result<ArtRecord, SessionError> {
        if art_ids.is_empty() {
            return Err(range("/art_ids", "give at least one artwork item to group"));
        }
        let mut ids = Vec::with_capacity(art_ids.len());
        let mut parent = None;
        for (i, art_id) in art_ids.iter().enumerate() {
            let id = self.art_id(art_id)?;
            self.check_art_unlocked(id)?;
            self.check_not_clipping(id, "/art_ids")?;
            let at = self
                .project
                .art_location(id)
                .ok_or_else(|| SessionError::ArtNotFound(art_id.clone()))?;
            let place = (at.page, at.parent());
            match parent {
                None if i == 0 => parent = Some(place),
                Some(p) if p != place => {
                    return Err(range(
                        "/art_ids",
                        "the artwork to group must share one parent: all at the top level of \
                         one page, or all in one group",
                    ));
                }
                _ => {}
            }
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        let depth = 1
            + ids
                .iter()
                .filter_map(|id| self.project.art(*id))
                .map(carto_core::art::group::group_depth)
                .max()
                .unwrap_or(0)
            + self
                .project
                .art_location(ids[0])
                .map_or(0, |at| at.parents.len());
        if depth > MAX_GROUP_DEPTH {
            return Err(range(
                "/art_ids",
                format!(
                    "the group would nest {depth} deep; at most {MAX_GROUP_DEPTH} groups may be \
                     inside one another"
                ),
            ));
        }
        let name = match name.map(str::trim) {
            Some(name) => name.to_string(),
            None => format!("Group {}", self.count_groups() + 1),
        };
        if !carto_core::art::is_valid_name(&name) {
            return Err(range(
                "/name",
                format!("group name {name:?} must be 1–256 bytes of printable text"),
            ));
        }
        let command = GroupArt::new(ids, name);
        let id = command.group_id;
        self.execute_art_command(Box::new(command))?;
        self.art_record(id)
    }

    fn count_groups(&self) -> usize {
        let mut n = 0;
        for page in &self.project.pages {
            for node in &page.items {
                carto_core::art::group::walk(node, &mut |n2| {
                    if matches!(n2.kind, ArtKind::Group { .. }) {
                        n += 1;
                    }
                });
            }
        }
        n
    }

    /// Put a group's children in its place, each keeping where it is on the
    /// page, as one undo step ("Ungroup “Group 1”"); their records, bottom
    /// first. Refused, with nothing changed, when the node is missing, not a
    /// group, locked or in a locked group, or holds a locked child.
    pub fn art_ungroup(&mut self, art_id: &str) -> Result<Vec<ArtRecord>, SessionError> {
        let id = self.art_id(art_id)?;
        self.check_art_unlocked(id)?;
        let node = self.project.art(id).expect("checked above");
        let ArtKind::Group { children, .. } = &node.kind else {
            return Err(range(
                "/art_id",
                format!(
                    "artwork “{}” is a {}, not a group",
                    node.name,
                    node.kind.noun()
                ),
            ));
        };
        if let Some(child) = children.iter().find(|c| c.locked) {
            return Err(SessionError::Locked(format!(
                "artwork “{}” is locked",
                child.name
            )));
        }
        let child_ids: Vec<ArtId> = children.iter().map(|c| c.id).collect();
        self.execute_art_command(Box::new(UngroupArt::new(id)))?;
        child_ids.iter().map(|id| self.art_record(*id)).collect()
    }

    /// Move a node into group `parent_id`, or to its page's top level when
    /// `None`, at `index` among its new siblings (bottom first, counted
    /// without it; on top when `None`, clamped to the end), keeping where it
    /// is on the page, as one undo step ("Move “Box”"); its record. No step
    /// when it is already there. Refused, with nothing changed, when a node
    /// is missing, the node or the destination is locked or in a locked
    /// group, the destination is not a group, is the node or inside it, is
    /// on another page, or would nest groups more than `MAX_GROUP_DEPTH`
    /// deep.
    pub fn art_reparent(
        &mut self,
        art_id: &str,
        parent_id: Option<&str>,
        index: Option<usize>,
    ) -> Result<ArtRecord, SessionError> {
        let id = self.art_id(art_id)?;
        self.check_art_unlocked(id)?;
        let from = self
            .project
            .art_location(id)
            .ok_or_else(|| SessionError::ArtNotFound(art_id.to_string()))?;
        let parent = parent_id.map(|p| self.art_id(p)).transpose()?;
        // A clip child stays in the group it clips (#879).
        if parent != from.parent() {
            self.check_not_clipping(id, "/art_id")?;
        }
        let mut depth_below = 0;
        if let Some(target) = parent {
            let to = self.project.art_location(target).expect("found above");
            let group = self.project.art(target).expect("found above");
            if to.page != from.page {
                return Err(range(
                    "/parent_id",
                    "artwork moves into a group on its own page only",
                ));
            }
            if target == id || to.parents.contains(&id) {
                return Err(range(
                    "/parent_id",
                    format!(
                        "“{}” cannot go into itself or a group inside it",
                        self.project.art(id).expect("found above").name
                    ),
                ));
            }
            if !matches!(group.kind, ArtKind::Group { .. }) {
                return Err(range(
                    "/parent_id",
                    format!(
                        "artwork “{}” is a {}, not a group",
                        group.name,
                        group.kind.noun()
                    ),
                ));
            }
            self.check_art_unlocked(target)?;
            depth_below = to.parents.len() + 1;
        }
        let depth = depth_below
            + self
                .project
                .art(id)
                .map_or(0, carto_core::art::group::group_depth);
        if depth > MAX_GROUP_DEPTH {
            return Err(range(
                "/parent_id",
                format!(
                    "the move would nest groups {depth} deep; at most {MAX_GROUP_DEPTH} groups \
                     may be inside one another"
                ),
            ));
        }
        // Already there: no step.
        let siblings = self
            .project
            .page(from.page)
            .and_then(|p| p.siblings(parent))
            .map_or(0, Vec::len);
        let same_parent = from.parent() == parent;
        let count = if same_parent { siblings - 1 } else { siblings };
        let target_index = index.unwrap_or(count).min(count);
        if same_parent && target_index == from.index {
            return self.art_record(id);
        }
        self.execute_art_command(Box::new(ReparentArt::new(id, parent, Some(target_index))))?;
        self.art_record(id)
    }

    /// [`art_hit`](Self::art_hit) scoped to the children of group `within`
    /// (the page's top level when `None`), reporting their ids, and with
    /// `include_locked` reporting locked nodes too (#855): what the canvas
    /// tests in isolation, and a press on a locked node that the canvas
    /// then lets the engine refuse with its reason.
    pub fn art_hit_scoped(
        &self,
        page_id: &str,
        point_pt: [f64; 2],
        tolerance: f64,
        within: Option<&str>,
        include_locked: bool,
    ) -> Result<ArtHits, SessionError> {
        let page_id = self.existing_page(page_id)?;
        if !point_pt.iter().all(|v| v.is_finite()) {
            return Err(range("/point_pt", "the point must be finite"));
        }
        if !(tolerance.is_finite() && tolerance >= 0.0) {
            return Err(range(
                "/tolerance_pt",
                format!("the tolerance must be finite and not negative, not {tolerance}"),
            ));
        }
        let page = self.project.page(page_id).expect("checked above");
        // A legend's box is laid out from its frame's layers (#856).
        let text_box = |n: &carto_core::art::ArtNode| match n.kind {
            ArtKind::Legend { .. } => crate::art::legend_local_box(&self.project, n, &page.items),
            _ => shaped_local_bounds(&self.at_page(n.id, n), &page.items),
        };
        let hits: Vec<ArtHit> = match within {
            None => hit_scope(
                &page.items,
                &IDENTITY,
                point_pt,
                tolerance,
                include_locked,
                text_box,
            ),
            Some(within) => {
                let id = self.art_id(within)?;
                if self.project.art_location(id).map(|at| at.page) != Some(page_id) {
                    return Err(range("/within", "the group is not on this page"));
                }
                let group = page.art(id).expect("on this page");
                if !matches!(group.kind, ArtKind::Group { .. }) {
                    return Err(range(
                        "/within",
                        format!("artwork “{}” is not a group", group.name),
                    ));
                }
                let world = self.project.world_transform(id).unwrap_or(IDENTITY);
                // In a clipping group a child is hit only inside the clip,
                // and the clip child on its outline (#879).
                hit_group(group, &world, point_pt, tolerance, include_locked, text_box)
            }
        };
        Ok(ArtHits { hits })
    }
}

#[cfg(test)]
mod tests;
