//! Clipping groups on the page (#879): a group of artwork whose `clip`
//! names one of its children compiles to a display-list `Group` whose
//! [`clip`](carto_core::display_list::Group::clip) is that child's outline in the group's own space
//! ([`carto_core::art::mask::clip_outline`]), the child itself not drawn.
//! The clip is under the group's transform, as SVG's `clip-path` on a
//! transformed `<g>` is, so the raster, SVG, PDF and Metal backends all
//! clip it from this one display list: SVG writes a `<clipPath>`, the Skia
//! backends clip a layer of the group's own and PDF draws it as an
//! isolated form clipped by `W n`. A clip without area (a path without a
//! closed subpath) clips everything away.

use carto_core::art::mask::{clip_child, clip_outline, mask_child};
use carto_core::art::{ArtId, ArtNode, GroupMask};
use carto_core::display_list::{Group, Item, Mask, Path};

/// The clip of a group whose children are `children` and whose clip is
/// `clip`: the clip child's outline in the group's space; `None` for a
/// group without a clip.
pub fn group_clip(children: &[ArtNode], clip: Option<ArtId>) -> Option<Path> {
    clip_child(children, clip).and_then(clip_outline)
}

/// The mask of a group whose children are `children` and whose mask is
/// `mask` (#882): its mask child compiled by `compile`, as it would draw
/// in the group (a map frame cannot mask, a text is set as on the page, a
/// group with its own clip and mask), as the [`Mask`]'s one item; no item
/// when it draws nothing. `None` for a group without a mask.
///
/// Raster and Metal draw the group's content into a layer, then the mask
/// into a second layer composited onto it with `DstIn` through a colour
/// filter (luminance, inverted on request); SVG writes a `<mask>`; the PDF
/// writer emits a transparency-group soft mask.
pub fn group_mask<E>(
    children: &[ArtNode],
    mask: Option<&GroupMask>,
    compile: impl FnOnce(&ArtNode) -> Result<Option<Group>, E>,
) -> Result<Option<Mask>, E> {
    let (Some(m), Some(by)) = (mask, mask_child(children, mask)) else {
        return Ok(None);
    };
    let items = compile(by)?.map(Item::Group).into_iter().collect();
    Ok(Some(Mask {
        kind: m.kind,
        invert: m.invert,
        clip: m.clip,
        items,
    }))
}

/// Whether an artwork ink box in page points is wholly inside every
/// enclosing vector clip. Test against the same transformed, rounded or
/// compound outline the page compiler draws, including holes. A soft mask
/// can hide ink within its geometric bounds and requires visual review.
pub fn ink_box_unclipped(
    project: &carto_core::Project,
    id: carto_core::art::ArtId,
    bounds: [f64; 4],
) -> bool {
    use carto_core::art::{ArtKind, IDENTITY, transform::compose};
    use skia_safe::{Path as SkPath, PathOp, Rect};
    let Some(chain) = project.art_chain(id) else {
        return false;
    };
    let mut world = IDENTITY;
    let [l, t, r, b] = bounds.map(|v| v as f32);
    let ink = SkPath::rect(Rect::new(l, t, r, b), None);
    for ancestor in chain {
        world = compose(&world, &ancestor.transform);
        let ArtKind::Group {
            children,
            clip,
            mask,
        } = &ancestor.kind
        else {
            continue;
        };
        if mask.is_some() {
            return false;
        }
        if let Some(by) = carto_core::art::mask::clip_child(children, *clip) {
            let Some(path) = carto_core::art::mask::clip_outline(by) else {
                return false;
            };
            let clip = crate::raster::sk_path(&path)
                .with_transform(&crate::raster::sk_matrix(&world.map(|v| v as f32)));
            if !ink
                .op(&clip, PathOp::Difference)
                .is_some_and(|outside| outside.is_empty())
            {
                return false;
            }
        }
    }
    true
}

#[cfg(test)]
mod tests;
