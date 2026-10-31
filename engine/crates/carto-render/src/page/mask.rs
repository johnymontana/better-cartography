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

use carto_core::art::mask::{clip_child, clip_outline};
use carto_core::art::{ArtId, ArtNode};
use carto_core::display_list::Path;

/// The clip of a group whose children are `children` and whose clip is
/// `clip`: the clip child's outline in the group's space; `None` for a
/// group without a clip.
pub fn group_clip(children: &[ArtNode], clip: Option<ArtId>) -> Option<Path> {
    clip_child(children, clip).and_then(clip_outline)
}

#[cfg(test)]
mod tests;
