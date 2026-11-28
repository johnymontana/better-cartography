//! Node editing of page paths (#861): move a node's anchor or a handle,
//! set its mode, insert and delete nodes, and split, join, close, open and
//! reverse subpaths. Each edit is one undo step through `SetArt` (the
//! path's new subpaths), as `Session::set_path_nodes` is; the geometry is
//! `carto_core::art::path_edit`'s, in the path's own space. One engine
//! model for the CLI (`carto art node move|mode|insert|delete`, `carto art
//! path split|join|close|open|reverse`), the FFI (`Engine.art_path_node_*`,
//! `Engine.art_path_split`, …), the Layout canvas's anchor tool and the
//! `art.path_node.*` and `art.subpath.*` rows.
//!
//! Nodes are named by their ids (`PathNode::id`), never by position, and a
//! node an edit creates takes the path's largest id plus one. A move takes
//! page points, as `PathRecord::page_nodes` reports them: the path's
//! transform to the page (its groups' and its own) is inverted, so a moved
//! or rotated path is edited where it is drawn.
//!
//! Refused, with nothing changed: a missing path (`ArtNotFound`), a node of
//! another kind (`/art_id`, `type`), a locked path or one in a locked group
//! (`Locked`), a node id the path does not have (`/node_id` or
//! `/other_node_id`, `missing_target`), an edit that does not apply to the
//! node (`range`: deleting one of a subpath's last two nodes, inserting
//! after an open subpath's last node, splitting at an open end, joining
//! nodes that are not open ends, `t` outside (0, 1)) and a result that is
//! not a valid path (`/subpaths`). An edit that changes nothing records no
//! step and returns `false`.

use carto_core::art::path_edit::{self, NodePart, PathEditError};
use carto_core::art::transform::invert;
use carto_core::art::{ArtKind, IDENTITY, NodeMode, Subpath, apply_transform};
use carto_core::command::{ArtPatch, SetArt};

use crate::{Session, SessionError, ValidationProblem};

fn problem(path: &str, code: &str, message: impl Into<String>) -> SessionError {
    SessionError::Validation(vec![ValidationProblem {
        path: path.into(),
        code: code.into(),
        message: message.into(),
    }])
}

fn edit_refused(e: PathEditError) -> SessionError {
    problem(&format!("/{}", e.at), e.code, e.message)
}

impl Session {
    /// Run `edit` on a copy of path `art_id`'s subpaths and commit the
    /// result as one undo step; `(edit's value, false)` and no step when
    /// the subpaths come out the same.
    fn edit_path_nodes<T>(
        &mut self,
        art_id: &str,
        edit: impl FnOnce(&mut Vec<Subpath>) -> Result<T, PathEditError>,
    ) -> Result<(T, bool), SessionError> {
        self.terrain_writable()?;
        let record = self.path_get(art_id)?;
        let node = record.record.node;
        self.check_art_unlocked(node.id)?;
        let ArtKind::Path { subpaths, .. } = &node.kind else {
            return Err(problem("/art_id", "type", "not a path"));
        };
        let mut next = subpaths.clone();
        let value = edit(&mut next).map_err(edit_refused)?;
        if next == *subpaths {
            return Ok((value, false));
        }
        let patch = ArtPatch {
            subpaths: Some(next),
            ..ArtPatch::default()
        };
        patch
            .apply_to(&node, &self.project.swatches)
            .map_err(|e| problem(&format!("/{}", e.field.name()), "range", e.message))?;
        self.execute_art_command(Box::new(SetArt::new(node.id, patch)))?;
        Ok((value, true))
    }

    /// Move `part` of node `node_id` of path `art_id` to `x_pt`, `y_pt` on
    /// the page (either kept where it is when omitted, at least one given),
    /// as one undo step: an anchor carries its handles, a handle keeps its
    /// node's mode (`carto_core::art::path_edit`). `false`, and no step,
    /// when the point is already there.
    pub fn path_node_move(
        &mut self,
        art_id: &str,
        node_id: u32,
        part: NodePart,
        x_pt: Option<f64>,
        y_pt: Option<f64>,
    ) -> Result<bool, SessionError> {
        if x_pt.is_none() && y_pt.is_none() {
            return Err(problem(
                "/x_pt",
                "missing_required",
                "give the new x_pt, y_pt or both",
            ));
        }
        for (name, value) in [("x_pt", x_pt), ("y_pt", y_pt)] {
            if value.is_some_and(|v| !v.is_finite()) {
                return Err(problem(
                    &format!("/{name}"),
                    "range",
                    format!("{name} must be a finite number of points"),
                ));
            }
        }
        let record = self.path_get(art_id)?;
        let world = self
            .project
            .world_transform(record.record.node.id)
            .unwrap_or(IDENTITY);
        let ArtKind::Path { subpaths, .. } = &record.record.node.kind else {
            return Err(problem("/art_id", "type", "not a path"));
        };
        let Some((s, i)) = path_edit::locate(subpaths, node_id) else {
            return Err(problem(
                "/node_id",
                "missing_target",
                format!("the path has no node {node_id}"),
            ));
        };
        let node = &subpaths[s].nodes[i];
        let local = match part {
            NodePart::Anchor => node.p,
            NodePart::In => node.in_point(),
            NodePart::Out => node.out_point(),
        };
        let current = apply_transform(&world, local);
        let target = [x_pt.unwrap_or(current[0]), y_pt.unwrap_or(current[1])];
        if target == current {
            self.check_art_unlocked(record.record.node.id)?;
            return Ok(false);
        }
        let inverse = invert(&world).ok_or_else(|| {
            problem(
                "/art_id",
                "range",
                "the path's transform to the page is singular; it has no inverse",
            )
        })?;
        let to = apply_transform(&inverse, target);
        let (_, changed) = self.edit_path_nodes(art_id, |subpaths| {
            path_edit::move_part(subpaths, node_id, part, to)
        })?;
        Ok(changed)
    }

    /// Set node `node_id`'s mode (`corner`, `smooth`, `symmetric`) as one
    /// undo step, making its handles keep it; `false`, and no step, when
    /// nothing changes.
    pub fn path_node_set_mode(
        &mut self,
        art_id: &str,
        node_id: u32,
        mode: NodeMode,
    ) -> Result<bool, SessionError> {
        let (_, changed) = self.edit_path_nodes(art_id, |subpaths| {
            path_edit::set_mode(subpaths, node_id, mode)
        })?;
        Ok(changed)
    }

    /// Insert a node at `t` (strictly between 0 and 1) of the segment that
    /// starts at node `node_id`, without changing the drawn geometry, as one
    /// undo step; the new node's id.
    pub fn path_node_insert(
        &mut self,
        art_id: &str,
        node_id: u32,
        t: f64,
    ) -> Result<u32, SessionError> {
        let (id, _) =
            self.edit_path_nodes(art_id, |subpaths| path_edit::insert(subpaths, node_id, t))?;
        Ok(id)
    }

    /// Delete node `node_id` as one undo step; refused when its subpath
    /// would keep fewer than two nodes.
    pub fn path_node_delete(&mut self, art_id: &str, node_id: u32) -> Result<bool, SessionError> {
        let (_, changed) =
            self.edit_path_nodes(art_id, |subpaths| path_edit::delete(subpaths, node_id))?;
        Ok(changed)
    }

    /// Split the path at node `node_id` as one undo step: an open subpath
    /// becomes two that meet there, a closed one opens there. The id of the
    /// node's copy, which starts the second subpath or ends the opened one.
    pub fn path_split(&mut self, art_id: &str, node_id: u32) -> Result<u32, SessionError> {
        let (id, _) =
            self.edit_path_nodes(art_id, |subpaths| path_edit::split(subpaths, node_id))?;
        Ok(id)
    }

    /// Join end nodes `node_id` and `other_node_id` of open subpaths as one
    /// undo step: merged when they are the same point, else joined by a
    /// segment; the two ends of one subpath close it.
    pub fn path_join(
        &mut self,
        art_id: &str,
        node_id: u32,
        other_node_id: u32,
    ) -> Result<bool, SessionError> {
        let (_, changed) = self.edit_path_nodes(art_id, |subpaths| {
            path_edit::join(subpaths, node_id, other_node_id)
        })?;
        Ok(changed)
    }

    /// Close the open subpath holding node `node_id` as one undo step;
    /// `false`, and no step, when it is closed.
    pub fn path_close(&mut self, art_id: &str, node_id: u32) -> Result<bool, SessionError> {
        let (_, changed) =
            self.edit_path_nodes(art_id, |subpaths| path_edit::close(subpaths, node_id))?;
        Ok(changed)
    }

    /// Open the closed subpath holding node `node_id` as one undo step;
    /// `false`, and no step, when it is open.
    pub fn path_open(&mut self, art_id: &str, node_id: u32) -> Result<bool, SessionError> {
        let (_, changed) =
            self.edit_path_nodes(art_id, |subpaths| path_edit::open(subpaths, node_id))?;
        Ok(changed)
    }

    /// Reverse the subpath holding node `node_id`, or every subpath, as one
    /// undo step.
    pub fn path_reverse(
        &mut self,
        art_id: &str,
        node_id: Option<u32>,
    ) -> Result<bool, SessionError> {
        let (_, changed) =
            self.edit_path_nodes(art_id, |subpaths| path_edit::reverse(subpaths, node_id))?;
        Ok(changed)
    }
}

#[cfg(test)]
mod tests;
