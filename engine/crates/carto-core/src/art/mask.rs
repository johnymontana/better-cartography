//! Clipping groups (#879): a group whose `clip` names one of its children
//! draws its other children only inside that child's outline, as
//! Illustrator's clipping mask and SVG's `clip-path` do.
//!
//! # Rules
//!
//! - The clip names a child directly in the group (not one inside a group
//!   in it) that is a rectangle or a path: its outline, in the group's
//!   space through the child's own transform, is the clip. A path clips
//!   with its closed subpaths by its fill rule, as its fill paints; an open
//!   subpath is a line, never an area, so a path without a closed subpath
//!   clips everything away. A file whose clip names anything else is
//!   refused when it is read, never rewritten.
//! - The clip child is not drawn while it clips, whether or not it is
//!   hidden; its appearance is kept, so releasing the clip draws it again
//!   as it was. It stays editable: it can be moved, reshaped and recoloured.
//! - Clipping groups nest at most [`MAX_CLIP_DEPTH`] deep (a clipping group
//!   inside a clipping group inside …), so the isolated layers the
//!   renderers draw a clip into stay bounded.
//! - A clipping group's bounds are its clip's; what it draws is inside
//!   them. A hit test outside the clip finds nothing in it
//!   ([`super::hit`]).
//!
//! The command that sets and clears a clip is
//! `carto_core::command::SetGroupClip`; `carto_render::page::mask`
//! compiles a clipping group to the display list's `Group::clip`.

use super::transform::{Affine, compose};
use super::{ArtError, ArtField, ArtId, ArtKind, ArtNode, FillRule, apply_transform, path, rect};
use crate::display_list::{self, PathCmd};
use crate::project::Project;

/// The deepest clipping groups nest: 16 clipping groups inside one another.
pub const MAX_CLIP_DEPTH: usize = 16;

/// The child of a group's `children` its `clip` names, when it is there.
pub fn clip_child(children: &[ArtNode], clip: Option<ArtId>) -> Option<&ArtNode> {
    let clip = clip?;
    children.iter().find(|c| c.id == clip)
}

/// The id of the child `node` (a group) is clipped by; `None` for another
/// kind or a group without a clip.
pub fn clip_of(node: &ArtNode) -> Option<ArtId> {
    match &node.kind {
        ArtKind::Group { clip, .. } => *clip,
        _ => None,
    }
}

/// Whether `node` can clip a group: a rectangle or a path.
pub fn can_clip(node: &ArtNode) -> bool {
    matches!(node.kind, ArtKind::Rect { .. } | ArtKind::Path { .. })
}

/// How deep clipping groups nest in `node`: 0 when there is none, one more
/// than its children's deepest for a clipping group.
pub fn clip_depth(node: &ArtNode) -> usize {
    match &node.kind {
        ArtKind::Group { children, clip } => {
            usize::from(clip.is_some()) + children.iter().map(clip_depth).max().unwrap_or(0)
        }
        _ => 0,
    }
}

/// A group's clip checked: it names a rectangle or path directly in
/// `children`, and clipping groups nest at most [`MAX_CLIP_DEPTH`] deep.
/// Reported as [`ArtField::Clip`].
pub(super) fn validate(children: &[ArtNode], clip: Option<ArtId>) -> Result<(), ArtError> {
    let fail = |message: String| Err(ArtError::new(ArtField::Clip, message));
    let Some(id) = clip else {
        return Ok(());
    };
    match clip_child(children, clip) {
        None => {
            return fail(format!(
                "the group is clipped by artwork {id}, which is not directly in it"
            ));
        }
        Some(by) if !can_clip(by) => {
            return fail(format!(
                "the group is clipped by “{}”, a {}; only a rectangle or a path clips",
                by.name,
                by.kind.noun()
            ));
        }
        Some(_) => {}
    }
    let depth = 1 + children.iter().map(clip_depth).max().unwrap_or(0);
    if depth > MAX_CLIP_DEPTH {
        return fail(format!(
            "clipping groups nest {depth} deep; at most {MAX_CLIP_DEPTH} may be inside one another"
        ));
    }
    Ok(())
}

/// The clip `node` (a rectangle or path child of a clipping group) draws,
/// in the group's space: its outline with the child's transform applied to
/// every point (an affine map takes a Bézier to the Bézier of its mapped
/// control points), so it goes on the group's display-list `Group::clip`.
/// A rectangle is its rounded box as it draws; a path its closed subpaths
/// with its fill rule. `None` for a kind that does not clip. Call it on a
/// node that passed [`ArtNode::validate`].
pub fn clip_outline(node: &ArtNode) -> Option<display_list::Path> {
    let own = match &node.kind {
        ArtKind::Rect { w, h, corner } => {
            rect::outline(*w as f32, *h as f32, corner.min(w.min(*h) / 2.0) as f32)
        }
        ArtKind::Path {
            subpaths,
            fill_rule,
        } => {
            let closed: Vec<_> = subpaths.iter().filter(|s| s.closed).cloned().collect();
            path::to_ir_path(&closed, *fill_rule)
        }
        // A scale bar (#853) or a north arrow (#865) is not a clip shape.
        ArtKind::Text { .. }
        | ArtKind::Frame { .. }
        | ArtKind::Group { .. }
        | ArtKind::Image { .. }
        | ArtKind::ScaleBar { .. }
        | ArtKind::Legend { .. }
        | ArtKind::NorthArrow { .. }
        | ArtKind::Attribution { .. } => return None,
    };
    Some(map_path(&own, &node.transform))
}

/// `path` with every point mapped through `t`.
fn map_path(path: &display_list::Path, t: &Affine) -> display_list::Path {
    let m = |p: [f32; 2]| {
        let [x, y] = apply_transform(t, [f64::from(p[0]), f64::from(p[1])]);
        [x as f32, y as f32]
    };
    display_list::Path {
        commands: path
            .commands
            .iter()
            .map(|c| match *c {
                PathCmd::MoveTo(p) => PathCmd::MoveTo(m(p)),
                PathCmd::LineTo(p) => PathCmd::LineTo(m(p)),
                PathCmd::QuadTo(c1, p) => PathCmd::QuadTo(m(c1), m(p)),
                PathCmd::CubicTo(c1, c2, p) => PathCmd::CubicTo(m(c1), m(c2), m(p)),
                PathCmd::Close => PathCmd::Close,
            })
            .collect(),
        fill_rule: path.fill_rule,
    }
}

/// The fill rule a clip child's outline is inside by: a path's own, a
/// rectangle's nonzero.
pub fn clip_fill_rule(node: &ArtNode) -> FillRule {
    match &node.kind {
        ArtKind::Path { fill_rule, .. } => *fill_rule,
        _ => FillRule::Nonzero,
    }
}

/// `[min_x, min_y, max_x, max_y]` of everything in `node` through `t`,
/// clips ignored: what [`ArtNode::validate`] bounds, since a child outside
/// its group's clip is still in the file.
pub(super) fn content_bounds_through(node: &ArtNode, t: &Affine) -> [f64; 4] {
    match &node.kind {
        ArtKind::Group { children, .. } if !children.is_empty() => children
            .iter()
            .map(|c| content_bounds_through(c, &compose(t, &c.transform)))
            .reduce(|a, b| {
                [
                    a[0].min(b[0]),
                    a[1].min(b[1]),
                    a[2].max(b[2]),
                    a[3].max(b[3]),
                ]
            })
            .unwrap_or_else(|| node.bounds_through(t)),
        _ => node.bounds_through(t),
    }
}

impl Project {
    /// The group artwork `id` clips (#879), when it is the clip child of
    /// the group it is directly in.
    pub fn clipping_group(&self, id: ArtId) -> Option<&ArtNode> {
        let chain = self.art_chain(id)?;
        let parent = chain.len().checked_sub(2).map(|i| chain[i])?;
        (clip_of(parent) == Some(id)).then_some(parent)
    }

    /// Refuse taking artwork `id` out of the group it clips (#879): its
    /// removal, or a move out of the group, would leave the group's clip
    /// naming nothing. The message names the group.
    pub fn check_not_clipping(&self, id: ArtId) -> Result<(), String> {
        match (self.art(id), self.clipping_group(id)) {
            (Some(node), Some(group)) => Err(format!(
                "“{}” is the clipping path of “{}”; release the clip first",
                node.name, group.name
            )),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests;
