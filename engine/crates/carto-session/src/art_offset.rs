//! Offset path and outline stroke (#889): move a path's or rectangle's
//! outline by a distance, or turn one of its strokes into a filled
//! compound path, each previewable on a revision snapshot and committed as
//! one undo step through `carto_core::command::CombineArt`. One engine
//! model for the CLI (`carto art offset`, `carto art outline-stroke`), the
//! FFI (`Engine.art_offset_*`, `art_outline_stroke_*`,
//! `art_path_preview_cancel`) and the `art.offset.*`,
//! `art.outline_stroke.*` and `art.path_preview.cancel` rows; the geometry
//! is `carto_core::art::offset`'s.
//!
//! Semantics:
//!
//! - **Offset** works on rectangles and paths whose subpaths are all
//!   closed, by `distance_pt` in the node's parent's space (page points at
//!   a page's top level), outward when positive; corners going outward
//!   take `join` (miter falls back to bevel past `miter_limit` times the
//!   band's width `2·|distance|`, SVG's ratio). The result replaces the
//!   node in place and keeps its id, name, appearance, visibility and
//!   transform (its geometry is mapped into the node's space), like the
//!   booleans; undo puts the original back exactly: the operand is kept by
//!   the history, not beside the result.
//! - **Outline stroke** turns stroke slot `slot_id` into a path, under
//!   `evenodd`, with one fill slot carrying that stroke's paint, opacity,
//!   blend mode and overprint, in the node's space with its transform (so a
//!   scaled node outlines as it draws). When the node has other enabled
//!   slots it stays, without that stroke, and the outline goes directly
//!   above it with a new id; otherwise the outline replaces it and keeps
//!   its id.
//! - **Preview, apply and cancel**: a preview computes the result on the
//!   current revision and keeps it (at most [`MAX_PATH_PREVIEWS`], the
//!   oldest dropped) under a `preview_id`; the work splits into
//!   `prepare` (captures the revision and the node), [`PathEditWork::run`]
//!   (pure, `Send`: a host may run it off the main thread) and
//!   [`Session::art_path_preview_finish`] (refused as `stale_revision` when
//!   the document moved meanwhile). Apply with that `preview_id` commits
//!   exactly the previewed nodes, and is refused as `stale_revision`
//!   (expected the preview's revision, actual the document's) once the
//!   document has moved; apply without one computes and commits in one
//!   step. Cancel drops a preview.
//!
//! Refused, with nothing changed: a missing node or slot
//! (`missing_target`), a locked node or one in a locked group (denied), a
//! group's clip, text, map frames, groups and images (`type` at
//! `/art_id`), an open subpath to offset (`range` at `/art_id`, pointing to
//! outline stroke), a distance of 0, not finite or beyond the artwork
//! extent and a miter limit outside 1 to 100 (`range`), an offset that
//! collapses the shape (`empty_result` at `/distance_pt`: "offset of −50
//! pt collapses …"), a fill slot (`type` at `/slot_id`), a stroke 0 wide or
//! disabled or a dash pattern that cuts it into more than
//! `carto_core::art::offset::MAX_OUTLINE_DASHES` dashes (`range` at
//! `/slot_id`), and a result that cannot be refitted
//! within 0.05 pt (`numeric_precision`).

use std::collections::VecDeque;

use carto_core::art::boolean;
use carto_core::art::offset::{self, OffsetOptions, PathOpError, StrokeStyle};
use carto_core::art::{
    Appearance, AppearanceSlot, ArtId, ArtKind, ArtNode, IDENTITY, SlotId, SlotKind,
};
use carto_core::command::CombineArt;
use serde::{Deserialize, Serialize};

use crate::{ArtRecord, Session, SessionError, ValidationProblem};

/// The most previews kept at once; a new one drops the oldest.
pub const MAX_PATH_PREVIEWS: usize = 16;

fn problem(path: &str, code: &str, message: impl Into<String>) -> SessionError {
    SessionError::Validation(vec![ValidationProblem {
        path: path.into(),
        code: code.into(),
        message: message.into(),
    }])
}

fn refused(e: PathOpError) -> SessionError {
    problem(&format!("/{}", e.input.argument()), e.code, e.message)
}

/// Which path edit a preview holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PathEditKind {
    Offset,
    OutlineStroke,
}

/// What was asked of which node: matched when a preview is applied.
#[derive(Debug, Clone, PartialEq)]
enum Request {
    Offset(OffsetOptions),
    OutlineStroke(SlotId),
}

impl Request {
    fn kind(&self) -> PathEditKind {
        match self {
            Request::Offset(_) => PathEditKind::Offset,
            Request::OutlineStroke(_) => PathEditKind::OutlineStroke,
        }
    }
}

/// A computed path edit not yet committed, as `art.offset.preview` and
/// `art.outline_stroke.preview` return it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ArtPathPreview {
    /// Names the preview to apply or cancel.
    pub preview_id: String,
    pub operation: PathEditKind,
    /// The node it edits.
    pub art_id: ArtId,
    /// The document revision it was computed on: applying it is refused as
    /// `stale_revision` once the document has moved.
    pub revision: u64,
    /// The nodes that would take the node's place, bottom first: one path
    /// with the node's id for an offset; for an outline stroke the
    /// outline, under which the node without that stroke stays when it has
    /// other enabled slots.
    pub nodes: Vec<ArtNode>,
    /// The largest measured distance of the result from the exact one, in
    /// points (at most 0.05).
    pub error_pt: f64,
}

/// A path edit captured from the session: the node as it is and the
/// revision. [`run`](Self::run) computes it without the session.
#[derive(Debug, Clone)]
pub struct PathEditWork {
    request: Request,
    node: ArtNode,
    revision: u64,
}

/// A computed path edit: the nodes that replace the node, the undo label
/// and the measured error.
#[derive(Debug, Clone)]
pub struct PathEditDone {
    request: Request,
    node: ArtNode,
    revision: u64,
    result: Vec<ArtNode>,
    label: String,
    error_pt: f64,
}

/// A stored preview.
#[derive(Debug, Clone)]
struct Stored {
    record: ArtPathPreview,
    request: Request,
    node: ArtNode,
    label: String,
}

/// The session's previews, newest last, at most [`MAX_PATH_PREVIEWS`]:
/// in memory only, never in `project.json`.
#[derive(Debug, Default)]
pub(crate) struct PathPreviews {
    entries: VecDeque<Stored>,
}

impl PathPreviews {
    fn insert(&mut self, stored: Stored) {
        if self.entries.len() >= MAX_PATH_PREVIEWS {
            self.entries.pop_front();
        }
        self.entries.push_back(stored);
    }

    fn take(&mut self, preview_id: &str) -> Option<Stored> {
        let at = self
            .entries
            .iter()
            .position(|s| s.record.preview_id == preview_id.trim())?;
        self.entries.remove(at)
    }
}

/// `d` as a label writes it: `2 pt`, `−2 pt`.
fn distance_text(d: f64) -> String {
    if d < 0.0 {
        format!("−{} pt", -d)
    } else {
        format!("{d} pt")
    }
}

/// `node` with path `kind`, given in its parent's space, mapped into the
/// node's own space so its transform, strokes and dashes draw as they
/// did. When the mapped geometry does not fit the node's bounds (a tiny
/// scale over far geometry), the node keeps `kind` under the identity
/// transform and its strokes are scaled by the transform's mean scale,
/// `√|det|` (exact for a similarity), instead. Checked.
fn placed(node: &ArtNode, kind: ArtKind, appearance: &Appearance) -> Result<ArtNode, SessionError> {
    if let Some(local) = boolean::into_space_of(kind.clone(), &node.transform) {
        let kept = ArtNode {
            kind: local,
            appearance: appearance.clone(),
            ..node.clone()
        };
        if kept.validate().is_ok() {
            return Ok(kept);
        }
    }
    let [a, b, c, d, _, _] = node.transform;
    let flat = ArtNode {
        kind,
        transform: IDENTITY,
        appearance: appearance.with_strokes_scaled((a * d - b * c).abs().sqrt()),
        ..node.clone()
    };
    flat.validate()
        .map_err(|e| problem("/art_id", "range", e.message))?;
    Ok(flat)
}

impl PathEditWork {
    /// Compute the edit (see the module documentation): pure, without the
    /// session, so a host may run it on any thread.
    pub fn run(self) -> Result<PathEditDone, SessionError> {
        let node = &self.node;
        let (result, label, error_pt) = match &self.request {
            Request::Offset(options) => {
                let r = offset::offset(node, options).map_err(refused)?;
                let label = format!(
                    "Offset “{}” by {}",
                    node.name,
                    distance_text(options.distance_pt)
                );
                (
                    vec![placed(node, r.kind(), &node.appearance)?],
                    label,
                    r.error_pt,
                )
            }
            Request::OutlineStroke(slot_id) => {
                let slot = node
                    .appearance
                    .slot(*slot_id)
                    .ok_or_else(|| missing_slot(&slot_id.to_string()))?;
                let style = stroke_of(slot)?;
                let r = if slot.kind.uses_stroke_detail() {
                    offset::outline_detailed_slot(node, slot)
                } else {
                    offset::outline_stroke(node, &style)
                }
                .map_err(refused)?;
                let mut fill =
                    AppearanceSlot::new(SlotId::LEGACY_FILL, SlotKind::Fill, slot.paint.clone());
                fill.opacity = slot.opacity;
                fill.blend = slot.blend;
                fill.overprint = slot.overprint;
                let others: Vec<AppearanceSlot> = node
                    .appearance
                    .slots()
                    .iter()
                    .filter(|s| s.id != *slot_id)
                    .cloned()
                    .collect();
                let mut outline = placed(node, r.kind(), &Appearance::from_slots(vec![fill]))?;
                let label = format!("Outline stroke of “{}”", node.name);
                let result = if others.iter().any(|s| s.enabled) {
                    let kept = ArtNode {
                        appearance: Appearance::from_slots(others),
                        ..node.clone()
                    };
                    // Above the node, a node of its own: “<name> outline”
                    // (the node's name when that is too long).
                    outline.id = ArtId::new();
                    let named = ArtNode {
                        name: format!("{} outline", node.name),
                        ..outline.clone()
                    };
                    if named.validate().is_ok() {
                        outline = named;
                    }
                    vec![kept, outline]
                } else {
                    vec![outline]
                };
                for n in &result {
                    n.validate()
                        .map_err(|e| problem("/art_id", "range", e.message))?;
                }
                (result, label, r.error_pt)
            }
        };
        Ok(PathEditDone {
            request: self.request,
            node: self.node,
            revision: self.revision,
            result,
            label,
            error_pt,
        })
    }
}

fn missing_slot(slot_id: &str) -> SessionError {
    problem(
        "/slot_id",
        "missing_target",
        format!("the appearance has no slot with the id {slot_id}"),
    )
}

/// The line stroke slot `slot` draws: a fill is `type`, a stroke 0 wide or
/// disabled is `range`, at `/slot_id`.
fn stroke_of(slot: &AppearanceSlot) -> Result<StrokeStyle, SessionError> {
    let Some(style) = StrokeStyle::of_slot(slot) else {
        return Err(problem(
            "/slot_id",
            "type",
            "the slot is a fill; outline a stroke slot",
        ));
    };
    if !slot.kind.uses_stroke_detail() && (style.width_pt <= 0. || style.width_pt.is_nan()) {
        return Err(problem(
            "/slot_id",
            "range",
            "the stroke is 0 pt wide and paints nothing to outline",
        ));
    }
    if !slot.enabled {
        return Err(problem(
            "/slot_id",
            "range",
            "the stroke is disabled and paints nothing to outline; enable it first",
        ));
    }
    Ok(style)
}

impl Session {
    /// The node `art_id` names, as it is now: present, unlocked and not a
    /// group's clip.
    fn path_edit_node(&self, art_id: &str) -> Result<ArtNode, SessionError> {
        let id = self.art_get(art_id)?.node.id;
        self.check_art_unlocked(id)?;
        self.check_not_clipping(id, "/art_id")?;
        self.project
            .art(id)
            .cloned()
            .ok_or_else(|| SessionError::ArtNotFound(art_id.to_string()))
    }

    /// Capture an offset of `art_id` by `options` on the current revision
    /// (see the module documentation); [`PathEditWork::run`] computes it.
    /// Refused here: a missing, locked or clip node, and a bad distance or
    /// miter limit.
    pub fn art_offset_prepare(
        &self,
        art_id: &str,
        options: OffsetOptions,
    ) -> Result<PathEditWork, SessionError> {
        let node = self.path_edit_node(art_id)?;
        offset::check_offset_options(&options).map_err(refused)?;
        Ok(PathEditWork {
            request: Request::Offset(options),
            node,
            revision: self.revision(),
        })
    }

    /// Capture outlining stroke slot `slot_id` of `art_id` on the current
    /// revision; [`PathEditWork::run`] computes it. Refused here: a
    /// missing, locked or clip node, and a missing slot, a fill, or a
    /// stroke 0 wide or disabled.
    pub fn art_outline_stroke_prepare(
        &self,
        art_id: &str,
        slot_id: &str,
    ) -> Result<PathEditWork, SessionError> {
        let node = self.path_edit_node(art_id)?;
        let slot = slot_id
            .trim()
            .parse::<SlotId>()
            .map_err(|_| missing_slot(slot_id))?;
        let found = node
            .appearance
            .slot(slot)
            .ok_or_else(|| missing_slot(slot_id))?;
        stroke_of(found)?;
        Ok(PathEditWork {
            request: Request::OutlineStroke(slot),
            node,
            revision: self.revision(),
        })
    }

    /// Keep a computed edit as a preview and return it: refused as
    /// `stale_revision` when the document moved since it was prepared.
    pub fn art_path_preview_finish(
        &mut self,
        done: PathEditDone,
    ) -> Result<ArtPathPreview, SessionError> {
        let actual = self.revision();
        if done.revision != actual {
            return Err(SessionError::StaleRevision {
                expected: done.revision,
                actual,
            });
        }
        let record = ArtPathPreview {
            preview_id: uuid::Uuid::new_v4().to_string(),
            operation: done.request.kind(),
            art_id: done.node.id,
            revision: done.revision,
            nodes: done.result,
            error_pt: done.error_pt,
        };
        self.art_path_previews.insert(Stored {
            record: record.clone(),
            request: done.request,
            node: done.node,
            label: done.label,
        });
        Ok(record)
    }

    /// Preview offsetting `art_id` by `options`: the nodes it would make,
    /// kept under the returned `preview_id`. Nothing changes.
    pub fn art_offset_preview(
        &mut self,
        art_id: &str,
        options: OffsetOptions,
    ) -> Result<ArtPathPreview, SessionError> {
        let done = self.art_offset_prepare(art_id, options)?.run()?;
        self.art_path_preview_finish(done)
    }

    /// Preview outlining stroke slot `slot_id` of `art_id`, kept under the
    /// returned `preview_id`. Nothing changes.
    pub fn art_outline_stroke_preview(
        &mut self,
        art_id: &str,
        slot_id: &str,
    ) -> Result<ArtPathPreview, SessionError> {
        let done = self.art_outline_stroke_prepare(art_id, slot_id)?.run()?;
        self.art_path_preview_finish(done)
    }

    /// Commit `done` as one undo step; the result nodes' records, bottom
    /// first.
    fn commit_path_edit(
        &mut self,
        node: ArtNode,
        result: Vec<ArtNode>,
        label: String,
    ) -> Result<Vec<ArtRecord>, SessionError> {
        let ids: Vec<ArtId> = result.iter().map(|n| n.id).collect();
        self.execute_art_command(Box::new(CombineArt::new(vec![node], result, label)))?;
        ids.into_iter().map(|id| self.art_record(id)).collect()
    }

    /// Commit preview `preview_id`, made for `request` on `art_id`: the
    /// preview is used up whatever happens.
    fn apply_path_preview(
        &mut self,
        preview_id: &str,
        art_id: &str,
        request: &Request,
    ) -> Result<Vec<ArtRecord>, SessionError> {
        let stored = self.art_path_previews.take(preview_id).ok_or_else(|| {
            problem(
                "/preview_id",
                "missing_target",
                format!(
                    "no preview {preview_id}: it was applied, cancelled or replaced, or never made"
                ),
            )
        })?;
        let id = self.art_get(art_id)?.node.id;
        if stored.record.art_id != id || stored.request != *request {
            // Not this preview's edit: keep it for the call that matches.
            let message = format!(
                "preview {preview_id} is of another edit; apply it with the arguments it was \
                 made with, or leave out preview_id"
            );
            self.art_path_previews.insert(stored);
            return Err(problem("/preview_id", "range", message));
        }
        let actual = self.revision();
        if stored.record.revision != actual {
            return Err(SessionError::StaleRevision {
                expected: stored.record.revision,
                actual,
            });
        }
        self.commit_path_edit(stored.node, stored.record.nodes, stored.label)
    }

    /// Offset `art_id` by `options` as one undo step ("Offset “Circle” by
    /// 2 pt"): with `preview_id`, exactly that preview's result (refused as
    /// `stale_revision` once the document moved); without, computed now.
    /// Returns the path's record. Refused, with nothing changed, as the
    /// module documentation says.
    pub fn art_offset_apply(
        &mut self,
        art_id: &str,
        options: OffsetOptions,
        preview_id: Option<&str>,
    ) -> Result<Vec<ArtRecord>, SessionError> {
        if let Some(preview_id) = preview_id {
            return self.apply_path_preview(preview_id, art_id, &Request::Offset(options));
        }
        let done = self.art_offset_prepare(art_id, options)?.run()?;
        self.commit_path_edit(done.node, done.result, done.label)
    }

    /// Outline stroke slot `slot_id` of `art_id` as one undo step
    /// ("Outline stroke of “Road”"): with `preview_id`, exactly that
    /// preview's result; without, computed now. Returns the records of the
    /// nodes in the node's place, bottom first (the outline last).
    pub fn art_outline_stroke_apply(
        &mut self,
        art_id: &str,
        slot_id: &str,
        preview_id: Option<&str>,
    ) -> Result<Vec<ArtRecord>, SessionError> {
        if let Some(preview_id) = preview_id {
            let slot = slot_id
                .trim()
                .parse::<SlotId>()
                .map_err(|_| missing_slot(slot_id))?;
            return self.apply_path_preview(preview_id, art_id, &Request::OutlineStroke(slot));
        }
        let done = self.art_outline_stroke_prepare(art_id, slot_id)?.run()?;
        self.commit_path_edit(done.node, done.result, done.label)
    }

    /// Drop preview `preview_id`; `false` when there is none (applied,
    /// cancelled, replaced or never made). Nothing else changes.
    pub fn art_path_preview_cancel(&mut self, preview_id: &str) -> bool {
        self.art_path_previews.take(preview_id).is_some()
    }
}

#[cfg(test)]
mod tests;
