//! Page compilation (#840): a page's artwork as the shared display list, the
//! one place art meets rendering. Every backend then draws a page exactly as
//! it draws a map: the CPU raster for PNG, the SVG writer, Metal for the
//! canvas (#841), PDF later.
//!
//! The list is in page points, y down (ADR 0015). Without bleed its origin
//! is the trim box's top-left corner and it spans the trim box; with bleed
//! the whole page is moved by the bleed so that the origin is the media
//! box's top-left corner, and pixel = (page point + bleed) × dpi / 72 as the
//! ADR's output rule says. Each visible node is one [`Group`] carrying the
//! node's transform ([`Group::transform`]) and the items its kind converts
//! itself to ([`ArtKind::to_items`](carto_core::art::ArtKind::to_items)),
//! bottom first. Hidden nodes and nodes that paint nothing are left out.
//!
//! The list's warnings name what was drawn differently from what was asked:
//! text whose font is not installed and is set in the fallback face instead
//! (#845, [`crate::art_text::substitution_warning`]).

use std::fmt;

use carto_core::Project;
use carto_core::art::{ArtId, ArtNode, Page, PageId};
use carto_core::display_list::{DisplayList, Group, Item};

/// How [`compile_page`] lays a page out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PageCompileOptions {
    /// Lay out the media box (the trim box grown by the bleed on every
    /// side) instead of the trim box.
    pub include_bleed: bool,
}

/// Why a page could not be compiled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PageCompileError {
    /// The project has no page of this id.
    PageNotFound(PageId),
    /// A visible node is not drawable: its values are outside what the
    /// display list's `f32` points hold (ADR 0015 bounds them, so a project
    /// that passed validation never has one). Names the node and the
    /// refused field (`carto_core::art::ArtField::name`).
    Art {
        id: ArtId,
        name: String,
        field: &'static str,
        message: String,
    },
}

impl fmt::Display for PageCompileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PageCompileError::PageNotFound(id) => write!(f, "no page has the id {id}"),
            PageCompileError::Art {
                id,
                name,
                field,
                message,
            } => write!(
                f,
                "artwork “{name}” ({id}) cannot be drawn: {field}: {message}"
            ),
        }
    }
}

impl std::error::Error for PageCompileError {}

/// `[min_x, min_y, max_x, max_y]` in page points of what an output of the
/// page covers: the trim box `(0, 0)–size_pt`, or with `include_bleed` the
/// media box `(−bleed, −bleed)–(size_pt + bleed)`.
pub fn output_box(page: &Page, include_bleed: bool) -> [f64; 4] {
    let b = if include_bleed { page.bleed_pt } else { 0.0 };
    let [w, h] = page.size_pt;
    [-b, -b, w + b, h + b]
}

/// `[width, height]` in points of [`output_box`]: the display list's page.
pub fn output_size(page: &Page, include_bleed: bool) -> [f64; 2] {
    let [x0, y0, x1, y1] = output_box(page, include_bleed);
    [x1 - x0, y1 - y0]
}

/// The display list of page `page` of `project`, laid out as `opts` says
/// (see the module documentation): one group per visible node, bottom
/// first. `db` is the map data map frames will draw (#844); a page of
/// artwork alone does not read it.
pub fn compile_page(
    project: &Project,
    db: Option<&carto_data::Database>,
    page: PageId,
    opts: &PageCompileOptions,
) -> Result<DisplayList, PageCompileError> {
    let _ = db;
    let page = project
        .page(page)
        .ok_or(PageCompileError::PageNotFound(page))?;
    let mut root = Group::named(page.name.clone());
    if opts.include_bleed && page.bleed_pt > 0.0 {
        let b = page.bleed_pt as f32;
        root.transform = [1.0, 0.0, 0.0, 1.0, b, b];
    }
    for node in page.items.iter().filter(|n| n.visible) {
        if let Some(group) = node_group(node)? {
            root.push(Item::Group(group));
        }
    }
    // Point text (#845): a substituted font is reported, never silent.
    let warnings = (page.items.iter().filter(|n| n.visible))
        .filter_map(crate::art_text::substitution_warning)
        .collect();
    Ok(DisplayList { root, warnings })
}

/// The group of one node: its items under its transform; `None` when it
/// paints nothing. The node is validated first, which bounds every value
/// the conversion to `f32` takes (its transform entries and its transformed
/// corners within ±`MAX_ART_EXTENT_PT`).
fn node_group(node: &ArtNode) -> Result<Option<Group>, PageCompileError> {
    node.validate().map_err(|e| PageCompileError::Art {
        id: node.id,
        name: node.name.clone(),
        field: e.field.name(),
        message: e.message,
    })?;
    let items = node.kind.to_items(&node.appearance);
    if items.is_empty() {
        return Ok(None);
    }
    Ok(Some(Group {
        name: Some(node.name.clone()),
        transform: node.transform.map(|v| v as f32),
        items,
        ..Group::default()
    }))
}

#[cfg(test)]
mod tests;
