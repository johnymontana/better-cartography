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
//!
//! # Masked groups (#882)
//!
//! A group whose `mask` ([`GroupMask`]) names one of its children draws its
//! other children through that child's luminance (white keeps, black
//! hides; Illustrator's opacity mask) or alpha, inverted on request:
//!
//! - The mask child is any kind but a map frame or a scale bar (#853),
//!   which draw from the project's layers or a frame's scale, directly in
//!   the group: a
//!   text (an inverted text mask knocks the letters out), a path or
//!   rectangle with any paint, or a group (a masked group in it masks with
//!   its own mask: masks nest).
//! - It is not drawn while it masks, hidden or not, and keeps its place,
//!   transform and appearance, so releasing the mask draws it again as it
//!   was. It stays editable, and cannot leave the group, or be its clip,
//!   until the mask is released ([`Project::check_not_clipping`]).
//! - A mask clips (Illustrator's “Clip”, the default): what it does not
//!   cover is hidden, or kept when it is inverted. A luminance mask that
//!   does not clip is drawn over white, so what it does not cover is kept
//!   (hidden when inverted); an alpha mask always clips, since over an
//!   opaque backdrop it would keep everything.
//! - Clip and mask levels share [`MAX_CLIP_DEPTH`]: each is a layer.
//! - A masked group's bounds are its children's, the mask child's
//!   included, and it is hit wherever a drawn child is: the mask fades
//!   what it draws, not where it can be picked.
//!
//! [`SetGroupMask`](crate::command::SetGroupMask) sets, changes and clears
//! a mask; the page compiler puts it on the display list's `Group::mask`.

use super::transform::{Affine, compose};
use super::{ArtError, ArtField, ArtId, ArtKind, ArtNode, FillRule, apply_transform, path, rect};
pub use crate::display_list::MaskKind;
use crate::display_list::{self, PathCmd};
use crate::project::Project;
use serde::{Deserialize, Serialize};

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
    matches!(
        node.kind,
        ArtKind::Ellipse { .. }
            | ArtKind::Polygon { .. }
            | ArtKind::Star { .. }
            | ArtKind::Rect { .. }
            | ArtKind::Path { .. }
    )
}

/// How deep clipping and masked groups nest in `node`: 0 when there is
/// none; for a group, its children's deepest plus one for its clip and one
/// for its mask (#882), since each is a layer the renderers draw.
pub fn clip_depth(node: &ArtNode) -> usize {
    match &node.kind {
        ArtKind::Group {
            children,
            clip,
            mask,
        } => {
            usize::from(clip.is_some())
                + usize::from(mask.is_some())
                + children.iter().map(clip_depth).max().unwrap_or(0)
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
            "clipping and masked groups nest {depth} deep; at most {MAX_CLIP_DEPTH} may be \
             inside one another"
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
        ArtKind::Ellipse { .. } | ArtKind::Polygon { .. } | ArtKind::Star { .. } => {
            path::to_ir_path(
                &[super::shape::outline(&node.kind)],
                super::FillRule::Nonzero,
            )
        }
        ArtKind::Line { .. } => return None,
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
        | ArtKind::TerrainFrame { .. }
        | ArtKind::Group { .. }
        | ArtKind::Image { .. }
        | ArtKind::ScaleBar { .. }
        | ArtKind::Legend { .. }
        | ArtKind::NorthArrow { .. }
        | ArtKind::SymbolInstance { .. }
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

/// A group's soft mask (#882): the child `by` (directly in the group, not
/// a map frame) whose `kind` of value, inverted when `invert` is set,
/// modulates the group's other children. `by` is not drawn while it masks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct GroupMask {
    /// The id of the child that masks.
    pub by: ArtId,
    /// Its luminance (the default) or its alpha.
    #[serde(default)]
    pub kind: MaskKind,
    /// Take `1 − value`: hide what it covers.
    #[serde(default)]
    pub invert: bool,
    /// Clip to the mask (the default, Illustrator's “Clip”): what it does
    /// not cover is hidden. Unset, a luminance mask is drawn over white,
    /// so what it does not cover is kept. Written only when unset, so a
    /// clipping mask's JSON has no `clip` key.
    #[serde(
        default = "super::clip_by_default",
        skip_serializing_if = "is_clipping"
    )]
    #[schemars(extend("default" = true))]
    pub clip: bool,
}

fn is_clipping(clip: &bool) -> bool {
    *clip
}

impl GroupMask {
    /// A clipping mask by `by` of `kind`, inverted when `invert`.
    pub fn new(by: ArtId, kind: MaskKind, invert: bool) -> Self {
        GroupMask {
            by,
            kind,
            invert,
            clip: true,
        }
    }
}

/// The mask of `node` (a group); `None` for another kind or a group
/// without one.
pub fn mask_of(node: &ArtNode) -> Option<&GroupMask> {
    match &node.kind {
        ArtKind::Group { mask, .. } => mask.as_ref(),
        _ => None,
    }
}

/// The child of a group's `children` its `mask` names, when it is there.
pub fn mask_child<'a>(children: &'a [ArtNode], mask: Option<&GroupMask>) -> Option<&'a ArtNode> {
    let by = mask?.by;
    children.iter().find(|c| c.id == by)
}

/// Whether `node` can mask a group: anything but a map frame, a scale bar
/// (#853) or a group holding one, which draw from the project's layers
/// and a scene or from a linked frame's scale, not as a mask's pixels.
pub fn can_mask(node: &ArtNode) -> bool {
    let mut furniture = false;
    super::group::walk(node, &mut |n| {
        furniture |= matches!(
            n.kind,
            ArtKind::Frame { .. } | ArtKind::TerrainFrame { .. } | ArtKind::ScaleBar { .. }
        )
    });
    !furniture
}

/// Whether `child` of a group clipped by `clip` and masked by `mask` draws
/// with the group's content: visible, and neither its clip nor its mask.
pub fn draws_in_group(child: &ArtNode, clip: Option<ArtId>, mask: Option<&GroupMask>) -> bool {
    child.visible && Some(child.id) != clip && Some(child.id) != mask.map(|m| m.by)
}

/// A group's mask checked (#882): it names a child directly in `children`
/// that is not a map frame and not the group's `clip`, and clipping and
/// masked groups nest at most [`MAX_CLIP_DEPTH`] deep. A `by` naming the
/// group itself, an ancestor or anything outside it is not directly in it,
/// so a mask can never contain the group it masks. Reported as
/// [`ArtField::Mask`].
pub(super) fn validate_mask(
    children: &[ArtNode],
    clip: Option<ArtId>,
    mask: Option<&GroupMask>,
) -> Result<(), ArtError> {
    let fail = |message: String| Err(ArtError::new(ArtField::Mask, message));
    let Some(m) = mask else {
        return Ok(());
    };
    match mask_child(children, mask) {
        None => {
            return fail(format!(
                "the group is masked by artwork {}, which is not directly in it",
                m.by
            ));
        }
        Some(by) if !can_mask(by) => {
            return fail(format!(
                "Cannot use “{}” ({}) here. A terrain frame, a scale bar or a map frame cannot mask artwork, even inside a group.",
                by.name,
                by.kind.noun()
            ));
        }
        Some(by) if clip == Some(by.id) => {
            return fail(format!(
                "“{}” clips the group; one item cannot both clip and mask it",
                by.name
            ));
        }
        Some(_) if m.kind == MaskKind::Alpha && !m.clip => {
            return fail(
                "an alpha mask always clips: over an opaque backdrop it would keep everything"
                    .to_string(),
            );
        }
        Some(_) => {}
    }
    let depth =
        usize::from(clip.is_some()) + 1 + children.iter().map(clip_depth).max().unwrap_or(0);
    if depth > MAX_CLIP_DEPTH {
        return fail(format!(
            "clipping and masked groups nest {depth} deep; at most {MAX_CLIP_DEPTH} may be \
             inside one another"
        ));
    }
    Ok(())
}

/// The display-list mask of a group whose children are `children` and
/// whose mask is `mask`: the mask child drawn in the group's space, under
/// its own transform, as it would draw unmasked; `None` for a group without
/// a mask. A mask child that draws nothing masks everything away (or, when
/// inverted, nothing). Call it on a node that passed
/// [`ArtNode::validate`].
pub fn mask_items(children: &[ArtNode], mask: Option<&GroupMask>) -> Option<display_list::Mask> {
    let m = mask?;
    let by = mask_child(children, mask)?;
    let drawn = by.kind.to_items(&by.appearance);
    let items = if drawn.is_empty() {
        Vec::new()
    } else {
        vec![display_list::Item::Group(display_list::Group {
            name: Some(by.name.clone()),
            transform: by.transform.map(|v| v as f32),
            items: drawn,
            ..display_list::Group::default()
        })]
    };
    Some(display_list::Mask {
        kind: m.kind,
        invert: m.invert,
        clip: m.clip,
        items,
    })
}

impl Project {
    /// The group artwork `id` masks (#882), when it is the mask child of the
    /// group it is directly in.
    pub fn masked_group(&self, id: ArtId) -> Option<&ArtNode> {
        let chain = self.art_chain(id)?;
        let parent = chain.len().checked_sub(2).map(|i| chain[i])?;
        (mask_of(parent).map(|m| m.by) == Some(id)).then_some(parent)
    }

    /// The group artwork `id` clips (#879), when it is the clip child of
    /// the group it is directly in.
    pub fn clipping_group(&self, id: ArtId) -> Option<&ArtNode> {
        let chain = self.art_chain(id)?;
        let parent = chain.len().checked_sub(2).map(|i| chain[i])?;
        (clip_of(parent) == Some(id)).then_some(parent)
    }

    /// Refuse taking artwork `id` out of the group it clips (#879) or masks
    /// (#882): its removal, or a move out of the group, would leave the
    /// group's clip or mask naming nothing. The message names the group.
    pub fn check_not_clipping(&self, id: ArtId) -> Result<(), String> {
        let Some(node) = self.art(id) else {
            return Ok(());
        };
        if let Some(group) = self.clipping_group(id) {
            return Err(format!(
                "“{}” is the clipping path of “{}”; release the clip first",
                node.name, group.name
            ));
        }
        if let Some(group) = self.masked_group(id) {
            return Err(format!(
                "“{}” is the mask of “{}”; release the mask first",
                node.name, group.name
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
