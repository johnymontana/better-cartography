//! Compound paths and path booleans (#873): unite, subtract, intersect or
//! exclude paths and rectangles, combine them into one compound path with
//! an explicit fill rule, and release a compound path into one path per
//! subpath, each one undo step through `carto_core::command::CombineArt`.
//! One engine model for the CLI (`carto art boolean`, `carto art compound
//! make|release`), the FFI (`Engine.art_boolean`, `art_compound_make`,
//! `art_compound_release`) and the `art.boolean.apply`,
//! `art.compound.group` and `art.compound.ungroup` rows; the geometry is
//! `carto_core::art::boolean`'s.
//!
//! Semantics:
//!
//! - The operands share one parent (the top level of one page, or one
//!   group), as grouping requires; each is taken into that parent's space
//!   through its transform. The result has the identity transform, the
//!   topmost operand's name and appearance (copied), and goes at the
//!   topmost operand's place.
//! - `subtract` is the bottom-most operand minus the union of all the
//!   others; `exclude` folds an exclusive or bottom up; `union` and
//!   `intersect` take any number. A boolean's result is always `evenodd`,
//!   so its holes are holes; a compound path takes the rule it is given.
//! - Releasing a compound path puts one path per subpath in its place, in
//!   order, each with the compound's transform, rule and appearance.
//! - Operands are kept through undo: one step puts them back exactly.
//!
//! Refused, with nothing changed, at `/art_ids` (`/art_id` for release):
//! fewer than two operands, operands with different parents, open
//! subpaths in a boolean (`range`); text, map frames and groups (`type`);
//! an empty or degenerate result (`empty_result`); a result the refit
//! cannot hold within 0.05 pt (`numeric_precision`). A missing node is
//! `missing_target`, a locked one (or one in a locked group) is denied, and
//! the clip of a clipping group is refused until the clip is released.

use carto_core::art::boolean::{self, BooleanError, BooleanOp};
use carto_core::art::{ArtId, ArtNode, FillRule, IDENTITY};
use carto_core::command::CombineArt;

use crate::{ArtRecord, Session, SessionError, ValidationProblem};

fn problem(path: &str, code: &str, message: impl Into<String>) -> SessionError {
    SessionError::Validation(vec![ValidationProblem {
        path: path.into(),
        code: code.into(),
        message: message.into(),
    }])
}

fn refused(path: &str, e: BooleanError) -> SessionError {
    problem(path, e.kind.code(), e.message)
}

impl Session {
    /// The operand nodes `art_ids` name, bottom first, each once: all
    /// present, unlocked, not a group's clip, and sharing one parent; at
    /// least two of them.
    fn combine_operands(
        &self,
        art_ids: &[String],
        what: &str,
    ) -> Result<Vec<ArtNode>, SessionError> {
        let mut found: Vec<(usize, ArtId)> = Vec::with_capacity(art_ids.len());
        let mut parent = None;
        for art_id in art_ids {
            let id = self.art_get(art_id)?.node.id;
            self.check_art_unlocked(id)?;
            self.check_not_clipping(id, "/art_ids")?;
            let at = self
                .project
                .art_location(id)
                .ok_or_else(|| SessionError::ArtNotFound(art_id.clone()))?;
            let place = (at.page, at.parent());
            if *parent.get_or_insert(place) != place {
                return Err(problem(
                    "/art_ids",
                    "range",
                    format!(
                        "the artwork to {what} must share one parent: all at the top level of \
                         one page, or all in one group"
                    ),
                ));
            }
            if !found.iter().any(|(_, f)| *f == id) {
                found.push((at.index, id));
            }
        }
        if found.len() < 2 {
            return Err(problem(
                "/art_ids",
                "range",
                format!("give at least two paths or rectangles to {what}"),
            ));
        }
        found.sort_by_key(|(index, _)| *index);
        found
            .into_iter()
            .map(|(_, id)| {
                self.project
                    .art(id)
                    .cloned()
                    .ok_or_else(|| SessionError::ArtNotFound(id.to_string()))
            })
            .collect()
    }

    /// The node that replaces `operands`: `kind` with the identity
    /// transform and the topmost operand's name and appearance, checked.
    fn combined_node(
        operands: &[ArtNode],
        kind: carto_core::art::ArtKind,
    ) -> Result<ArtNode, SessionError> {
        let top = operands.last().expect("at least two operands");
        let mut node = ArtNode::new(top.name.clone(), kind);
        node.transform = IDENTITY;
        node.appearance = top.appearance.clone();
        node.visible = top.visible;
        node.validate()
            .map_err(|e| problem("/art_ids", "range", e.message))?;
        Ok(node)
    }

    /// Unite, subtract, intersect or exclude the paths and rectangles
    /// `art_ids` (see the module documentation) as one undo step ("Subtract
    /// “Circle”"): they are replaced by one path, `evenodd`, in their
    /// parent's space, with the topmost one's name and appearance at its
    /// place. Returns the new path's record. Refused, with nothing changed,
    /// as the module documentation says.
    pub fn art_boolean(
        &mut self,
        op: BooleanOp,
        art_ids: &[String],
    ) -> Result<ArtRecord, SessionError> {
        let operands = self.combine_operands(art_ids, op.name())?;
        let shapes = operands
            .iter()
            .map(boolean::operand)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| refused("/art_ids", e))?;
        let result = boolean::boolean(op, &shapes).map_err(|e| refused("/art_ids", e))?;
        let node = Self::combined_node(&operands, result.kind())?;
        let id = node.id;
        let label = format!("{} “{}”", op.verb(), node.name);
        self.execute_art_command(Box::new(CombineArt::new(operands, vec![node], label)))?;
        self.art_record(id)
    }

    /// Combine the paths and rectangles `art_ids` into one compound path
    /// under `fill_rule`, as one undo step ("Make compound path “Ring”"):
    /// their subpaths, bottom operand first, in their parent's space, with
    /// the topmost one's name and appearance at its place. Returns the
    /// compound's record. Refused, with nothing changed, as the module
    /// documentation says.
    pub fn art_compound_make(
        &mut self,
        art_ids: &[String],
        fill_rule: FillRule,
    ) -> Result<ArtRecord, SessionError> {
        let operands = self.combine_operands(art_ids, "combine")?;
        let shapes = operands
            .iter()
            .map(boolean::operand)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| refused("/art_ids", e))?;
        let kind = boolean::compound(&shapes, fill_rule).map_err(|e| refused("/art_ids", e))?;
        let node = Self::combined_node(&operands, kind)?;
        let id = node.id;
        let label = format!("Make compound path “{}”", node.name);
        self.execute_art_command(Box::new(CombineArt::new(operands, vec![node], label)))?;
        self.art_record(id)
    }

    /// Release compound path `art_id` into one path per subpath, in order,
    /// in its place, each with its transform, fill rule and appearance, as
    /// one undo step ("Release compound path “Ring”"). Returns their
    /// records, bottom first. Refused, with nothing changed, when the node
    /// is missing, locked or in a locked group, a group's clip, not a path
    /// (`type`) or a path of one subpath (`range`).
    pub fn art_compound_release(&mut self, art_id: &str) -> Result<Vec<ArtRecord>, SessionError> {
        let id = self.art_get(art_id)?.node.id;
        self.check_art_unlocked(id)?;
        self.check_not_clipping(id, "/art_id")?;
        let compound = self
            .project
            .art(id)
            .cloned()
            .ok_or_else(|| SessionError::ArtNotFound(art_id.to_string()))?;
        let pieces: Vec<ArtNode> = boolean::release(&compound)
            .map_err(|e| refused("/art_id", e))?
            .into_iter()
            .map(|kind| {
                let mut node = ArtNode::new(compound.name.clone(), kind);
                node.transform = compound.transform;
                node.appearance = compound.appearance.clone();
                node.visible = compound.visible;
                node
            })
            .collect();
        let ids: Vec<ArtId> = pieces.iter().map(|n| n.id).collect();
        let label = format!("Release compound path “{}”", compound.name);
        self.execute_art_command(Box::new(CombineArt::new(vec![compound], pieces, label)))?;
        ids.into_iter().map(|id| self.art_record(id)).collect()
    }
}

#[cfg(test)]
pub(crate) mod tests;
