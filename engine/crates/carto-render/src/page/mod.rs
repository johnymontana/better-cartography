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
//! A group of artwork (#855) is one [`Group`] under the group's transform
//! holding its visible children's groups, compiled the same way, so a map
//! frame or a text inside a group draws as it does on the page, and a
//! hidden group hides everything in it.
//!
//! A clipping group (#879, [`mask`]) is that group with its clip child's
//! outline as its [`Group::clip`], the clip child itself left out; every
//! backend isolates and clips such a group (`Group::clip`). A masked group
//! (#882) is that group with its mask child compiled as the
//! [`Group::mask`]'s items, the child itself left out.
//!
//! A map frame (#844, [`frame`]) is one group too: its fill, the project's
//! layers drawn by the scene builder for the frame's own centre and scale
//! and clipped to its box, then its neatline. The scene is built in points,
//! so the list is the same at every DPI.
//!
//! A placed image (#874, [`image`]) is one group too: its fill, its asset's
//! pixels with the crop on its box, clipped to the box, then its stroke.
//!
//! The list's [`DisplayList::warnings`] name what was drawn differently from
//! what was asked, in page order: text whose font is not installed and is
//! set in the fallback face instead (#845,
//! [`crate::art_text::substitution_warning`]), area or path text that is
//! overset (#851, [`crate::art_text::overset_warning`]), a map frame's
//! scene warnings, named after their frame, CMYK whose ICC profile does
//! not resolve, shown by the naive conversion instead (#860), and an image
//! whose asset is missing or does not decode (#874).
//!
//! CMYK, and a spot ink's CMYK alternate, is drawn through its ICC profile
//! (#860, [`crate::color_profile::ColorManager`]): the document's working
//! CMYK profile from the package's assets, or a profile of its own. Without
//! a working CMYK profile it keeps #854's naive placeholder. Each paint
//! keeps its CMYK or spot value and overprint flag beside the colour it is
//! displayed in (`Paint::tagged`, `Paint::overprint`), so the PDF writer
//! prints process colour and Separations (#868).
//!
//! A scale bar (#853, [`scale_bar`]) is one group too, measured on the map
//! frame it is linked to each time the page is compiled; one that cannot
//! be measured is a warning and draws nothing.
//!
//! A legend (#856, [`legend`]) is one group too: its heading, and each
//! entry's sample and label, listed from its linked map frame's layers and
//! styles each time the page is compiled; entries that do not fit are a
//! warning, never dropped silently.
//!
//! A north arrow (#865, [`north_arrow`]) is one group too, turned to true or
//! grid north of the map frame it is linked to, measured each time the page
//! is compiled; one that cannot be measured is a warning and draws nothing.
//!
//! Area and path text (#851) are one group too, holding the one text item
//! [`crate::art_text::text_item_on_page`] sets: an area text's visible
//! lines, a path text along its path artwork.
//!
//! A node with enabled effects (#885, [`crate::effects`]) is its group
//! wrapped in one more, untransformed group that carries them, so a drop
//! shadow's offset and every blur are in the space the node is placed in
//! (page points at the top level) whatever the node's own transform, and a
//! clipping group's shadow falls outside its clip.

use std::cell::RefCell;
use std::fmt;

use carto_core::Project;
use carto_core::art::transform::{Affine, compose};
use carto_core::art::{ArtId, ArtKind, ArtNode, IDENTITY, Page, PageId};
use carto_core::display_list::{DisplayList, Group, ImageItem, Item};

use crate::SceneOptions;

pub mod frame;
// Graticules and projected grids of a map frame (#872).
pub mod grid;
pub mod image;
pub mod legend;
pub mod mask;
pub use mask::ink_box_unclipped;
pub mod north_arrow;
pub mod scale_bar;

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
    /// A map frame's scene could not be built (#844): the frame and the
    /// scene builder's error.
    Map {
        id: ArtId,
        name: String,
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
            PageCompileError::Map { id, name, message } => {
                write!(
                    f,
                    "map frame “{name}” ({id}) could not draw its map: {message}"
                )
            }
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
/// first. Map frames draw from `db` (#844). Terrain-only maps need no
/// database because page export supplies the terrain images separately.
/// Other maps without data keep their fill and neatline and warn.
/// This is [`compile_page_with`] and
/// [`SceneOptions::default`].
pub fn compile_page(
    project: &Project,
    db: Option<&carto_data::Database>,
    page: PageId,
    opts: &PageCompileOptions,
) -> Result<DisplayList, PageCompileError> {
    compile_page_with(project, db, page, opts, &SceneOptions::default())
}

/// [`compile_page`] whose map frames build their scenes with `scene`: the
/// package's assets (SVG markers, and the pixels of placed images, #874)
/// and disk caches, as a map export does.
pub fn compile_page_with(
    project: &Project,
    db: Option<&carto_data::Database>,
    page: PageId,
    opts: &PageCompileOptions,
    scene: &SceneOptions,
) -> Result<DisplayList, PageCompileError> {
    compile_page_observing(project, db, page, opts, scene, Inputs::default())
}

/// Inspect label placement and effect bounds even on a draft terrain page.
/// Placeholder images cover the frame rectangles in the requested media box.
/// This list is for diagnostics only. Export still requires printable artwork.
pub fn compile_page_for_preflight(
    project: &Project,
    db: Option<&carto_data::Database>,
    page: PageId,
    opts: &PageCompileOptions,
    scene: &SceneOptions,
) -> Result<DisplayList, PageCompileError> {
    compile_page_observing(
        project,
        db,
        page,
        opts,
        scene,
        Inputs {
            terrain: Some(&TerrainImages::new()),
            ..Inputs::default()
        },
    )
}

/// Draw selected roots alone, resolving path text and frame links against
/// the whole source page. The roots already have page-space transforms.
pub fn compile_selection_with(
    project: &Project,
    db: Option<&carto_data::Database>,
    page: PageId,
    roots: &[ArtNode],
    scene: &SceneOptions,
) -> Result<DisplayList, PageCompileError> {
    compile_page_observing(
        project,
        db,
        page,
        &PageCompileOptions::default(),
        scene,
        Inputs {
            roots: Some(roots),
            ..Inputs::default()
        },
    )
}

type ArtworkSpots = std::collections::BTreeMap<ArtId, Vec<carto_core::color::ColorValue>>;

/// Spot inks of each visible artwork object, including generated grid lines,
/// legend samples and styled text. All output comes from captured project
/// state and packaged assets; this pass never opens an external map source.
pub fn artwork_spot_inks(
    project: &Project,
    page: PageId,
    assets: &carto_core::Assets,
) -> Result<ArtworkSpots, PageCompileError> {
    let spots = RefCell::new(ArtworkSpots::new());
    let scene = SceneOptions {
        assets: assets.clone(),
        offline: true,
        ..SceneOptions::default()
    };
    compile_page_observing(
        project,
        None,
        page,
        &PageCompileOptions::default(),
        &scene,
        Inputs {
            spots: Some(&spots),
            ..Inputs::default()
        },
    )?;
    Ok(spots.into_inner())
}

/// Reviewed draft images for exactly one page. The ordinary export compiler
/// must never substitute them for a publication render.
#[derive(Debug, Clone, PartialEq)]
pub struct TerrainArtwork {
    pub image: ImageItem,
    pub overlays: std::sync::Arc<[Item]>,
}
pub type TerrainImages = std::collections::BTreeMap<ArtId, TerrainArtwork>;

#[derive(Default)]
struct Inputs<'a> {
    spots: Option<&'a RefCell<ArtworkSpots>>,
    roots: Option<&'a [ArtNode]>,
    terrain: Option<&'a TerrainImages>,
}

pub fn compile_page_canvas(
    project: &Project,
    db: Option<&carto_data::Database>,
    page: PageId,
    scene: &SceneOptions,
    terrain: &TerrainImages,
) -> Result<DisplayList, PageCompileError> {
    compile_page_observing(
        project,
        db,
        page,
        &PageCompileOptions::default(),
        scene,
        Inputs {
            terrain: Some(terrain),
            ..Inputs::default()
        },
    )
}

fn compile_page_observing(
    project: &Project,
    db: Option<&carto_data::Database>,
    page: PageId,
    opts: &PageCompileOptions,
    scene: &SceneOptions,
    Inputs {
        spots,
        roots,
        terrain,
    }: Inputs<'_>,
) -> Result<DisplayList, PageCompileError> {
    let page = project
        .page(page)
        .ok_or(PageCompileError::PageNotFound(page))?;
    let mut warnings = Vec::new();
    // CMYK as its ICC profile displays it (#860), its value kept (#868).
    let colors = RefCell::new(crate::color_profile::ColorManager::new(
        project,
        &scene.assets,
    ));
    let grid_labels = RefCell::new(Vec::new());
    // The programmatic API also accepts projects built outside the reader.
    // Check graph depth and expanded node limits before resolving references.
    if !project.symbols.is_empty()
        && let Some(first) = page.items.first()
    {
        project
            .validate_library()
            .map_err(|message| PageCompileError::Art {
                id: first.id,
                name: first.name.clone(),
                field: "symbol",
                message,
            })?;
    }
    let mut root = Group::named(page.name.clone());
    if opts.include_bleed && page.bleed_pt > 0.0 {
        let b = page.bleed_pt as f32;
        root.transform = [1.0, 0.0, 0.0, 1.0, b, b];
    }
    for node in roots.unwrap_or(&page.items).iter().filter(|n| n.visible) {
        // Each top-level node is checked whole, its children with it.
        validate(node)?;
        let context = Context {
            project,
            db,
            scene,
            items: &page.items,
            colors: &colors,
            grid_labels: &grid_labels,
            terrain,
            spots,
        };
        if let Some(group) = compile_node(node, &IDENTITY, &context, &mut warnings)?
            && spots.is_none()
        {
            root.push(Item::Group(group));
        }
    }
    // The colour warnings first, as when they were found before the rest.
    let mut all = colors.into_inner().into_warnings();
    all.extend(warnings);
    Ok(DisplayList {
        root,
        warnings: all,
    })
}

/// What compiling one node needs besides the node.
struct Context<'a, 'c> {
    terrain: Option<&'a TerrainImages>,
    grid_labels: &'a RefCell<Vec<carto_labels::Obstacle>>,
    spots: Option<&'a RefCell<ArtworkSpots>>,
    project: &'a Project,
    db: Option<&'a carto_data::Database>,
    scene: &'a SceneOptions,
    /// The page's items, where a path text finds its path (#851) anywhere
    /// in the page's tree.
    items: &'a [ArtNode],
    /// Colour management of each drawn node's paints (#860, #868).
    colors: &'a RefCell<crate::color_profile::ColorManager<'c>>,
}

/// [`compile_drawing`] of one node under its enabled effects (#885): the
/// drawing wrapped in a group carrying them ([`crate::effects::with_effects`]),
/// so they apply in the space the node is placed in.
fn compile_node(
    node: &ArtNode,
    parent: &Affine,
    context: &Context<'_, '_>,
    warnings: &mut Vec<String>,
) -> Result<Option<Group>, PageCompileError> {
    Ok(compile_drawing(node, parent, context, warnings)?
        .map(|group| crate::effects::with_effects(node, group)))
}

/// The group of one visible, validated node (a map frame with its map, a
/// group of artwork with its visible children's groups, #855) placed in a
/// space whose transform to the page is `parent` (the identity at the top
/// level); `None` when it paints nothing.
fn compile_drawing(
    node: &ArtNode,
    parent: &Affine,
    context: &Context<'_, '_>,
    warnings: &mut Vec<String>,
) -> Result<Option<Group>, PageCompileError> {
    let mut group = compile_kind(node, parent, context, warnings)?;
    // A group's children manage their own paints.
    if !matches!(node.kind, ArtKind::Group { .. })
        && let Some(g) = &mut group
    {
        if !matches!(node.kind, ArtKind::SymbolInstance { .. }) {
            context.colors.borrow_mut().manage(g, node);
        }
        if let Some(by_id) = context.spots {
            let inks = crate::pdf::drawn_spot_inks(g);
            if !inks.is_empty() {
                by_id.borrow_mut().insert(node.id, inks);
            }
        }
    }
    Ok(group)
}

/// [`compile_drawing`] before colour management.
fn compile_kind(
    node: &ArtNode,
    parent: &Affine,
    context: &Context<'_, '_>,
    warnings: &mut Vec<String>,
) -> Result<Option<Group>, PageCompileError> {
    Ok(match &node.kind {
        ArtKind::SymbolInstance {
            symbol, overrides, ..
        } => {
            let fail = |message| PageCompileError::Art {
                id: node.id,
                name: node.name.clone(),
                field: "symbol",
                message,
            };
            let source = context
                .project
                .symbol(*symbol)
                .ok_or_else(|| fail("Missing definition.".into()))?;
            let children = source.resolve(overrides, false).map_err(fail)?;
            let mut resolved = node.clone();
            resolved.kind = ArtKind::Group {
                children,
                clip: None,
                mask: None,
            };
            // Child paints are already managed. Attribute any spot inks
            // once to the placed instance instead of its shared children.
            let local = Context {
                spots: None,
                ..*context
            };
            compile_kind(&resolved, parent, &local, warnings)?
        }
        ArtKind::TerrainFrame { w, h, .. } => {
            use carto_core::art::frame::{background_items, neatline_items};
            let mut items = background_items(*w, *h, &node.appearance);
            if let Some(images) = context.terrain {
                let prepared = images.get(&node.id);
                let mut image = if let Some(art) = prepared {
                    art.image.clone()
                } else {
                    warnings.push(format!(
                        "Terrain frame “{}” is waiting for a preview.",
                        node.name
                    ));
                    ImageItem {
                        width: 1,
                        height: 1,
                        rgba: vec![225, 230, 232, 255].into(),
                        dest: [0.; 4],
                    }
                };
                image.dest = [0., 0., *w as f32, *h as f32];
                let mut artwork = vec![Item::Image(image)];
                if let Some(art) = prepared {
                    artwork.extend_from_slice(&art.overlays);
                }
                items.push(Item::Group(Group {
                    clip: Some(frame::box_path(*w, *h)),
                    items: artwork,
                    ..Group::default()
                }));
            } else if context.spots.is_none() {
                return Err(PageCompileError::Art { id:node.id,name:node.name.clone(),field:"terrain frame",
                    message:"This frame has only a screen preview. Hide it or choose a page without terrain frames for export.".into()});
            }
            items.extend(neatline_items(*w, *h, &node.appearance));
            Some(Group {
                id: Some(format!("terrain-frame-{}", node.id)),
                name: Some(node.name.clone()),
                transform: node.transform.map(|v| v as f32),
                items,
                ..Group::default()
            })
        }
        ArtKind::Frame { w, h, view, clip } => {
            let f = frame::FrameNode {
                node,
                w: *w,
                h: *h,
                view,
                clip: *clip,
                page_deg: frame::page_rotation_deg(&compose(parent, &node.transform)),
            };
            Some(frame::frame_group(
                &f,
                context.project,
                context.db,
                context.scene,
                context.grid_labels,
                warnings,
            )?)
        }
        ArtKind::Group {
            children,
            clip,
            mask: soft,
        } => {
            let placed = compose(parent, &node.transform);
            let mut items = Vec::new();
            // A clipping group's clip child draws nothing (#879, `mask`),
            // nor a masked group's mask child, which is its mask (#882).
            for child in children
                .iter()
                .filter(|c| carto_core::art::mask::draws_in_group(c, *clip, soft.as_ref()))
            {
                if let Some(group) = compile_node(child, &placed, context, warnings)? {
                    items.push(Item::Group(group));
                }
            }
            if items.is_empty() {
                return Ok(None);
            }
            let soft = mask::group_mask(children, soft.as_ref(), |by| {
                compile_node(by, &placed, context, warnings)
            })?;
            Some(Group {
                name: Some(node.name.clone()),
                transform: node.transform.map(|v| v as f32),
                clip: mask::group_clip(children, *clip),
                mask: soft,
                items,
                ..Group::default()
            })
        }
        // Text is set by `art_text` at its page transform (a path text
        // finds its path on the page, #851), and drawn in its own space
        // under its own transform.
        ArtKind::Text { frame, .. } => {
            let mut at_page = node.clone();
            at_page.transform = compose(parent, &node.transform);
            // A substituted font is reported, never silent (#845).
            warnings.extend(crate::art_text::substitution_warning(
                &at_page,
                context.items,
            ));
            if frame.is_point() && !carto_core::art::text::is_styled(&node.kind) {
                node_group(node)
            } else {
                // Area and path text (#851) need the shaper to break their
                // lines, and styled text (#867) its paragraph layout; what
                // does not fit is reported, never dropped silently.
                warnings.extend(crate::art_text::overset_warning(&at_page, context.items));
                let items: Vec<Item> = crate::art_text::text_items_on_page(&at_page, context.items)
                    .into_iter()
                    .map(Item::Text)
                    .collect();
                (!items.is_empty()).then(|| Group {
                    name: Some(node.name.clone()),
                    transform: node.transform.map(|v| v as f32),
                    items,
                    ..Group::default()
                })
            }
        }
        // An attribution block (#884) is the point text of its credits:
        // drawn as point text is, its substituted font reported the same way.
        ArtKind::Attribution { .. } => {
            let mut at_page = node.clone();
            at_page.transform = compose(parent, &node.transform);
            warnings.extend(crate::art_text::substitution_warning(
                &at_page,
                context.items,
            ));
            node_group(node)
        }
        // A placed image (#874): its asset's pixels between its fill and
        // stroke, clipped to its box.
        // An image's pixels are process RGBA. Inspect its actual background
        // and border paints without decoding a potentially large raster.
        ArtKind::Image { .. } if context.spots.is_some() => node_group(node),
        ArtKind::Image {
            asset,
            px,
            crop_px,
            w,
            h,
            ..
        } => {
            let f = image::ImageNode {
                node,
                asset,
                px: *px,
                crop_px: *crop_px,
                w: *w,
                h: *h,
            };
            Some(image::image_group(&f, &context.scene.assets, warnings))
        }
        // A scale bar (#853) is measured on its linked map frame, which is
        // on its page, in a group or not.
        ArtKind::ScaleBar { .. } => {
            scale_bar::scale_bar_group(context.project, node, context.items, warnings)
        }
        // A legend (#856) lists its linked map frame's rules, each with a
        // sample drawn by the scene's symbol drawer.
        ArtKind::Legend { .. } => legend::legend_group(
            context.project,
            node,
            context.items,
            &context.scene.assets,
            warnings,
        ),
        // A north arrow (#865) is turned to its linked map frame's north,
        // less its own rotation on the page.
        ArtKind::NorthArrow { .. } => {
            north_arrow::north_arrow_group(context.project, node, parent, context.items, warnings)
        }
        ArtKind::Ellipse { .. }
        | ArtKind::Polygon { .. }
        | ArtKind::Star { .. }
        | ArtKind::Line { .. }
        | ArtKind::Rect { .. }
        | ArtKind::Path { .. } => {
            let placed = compose(parent, &node.transform);
            shape_group(node, &placed, &context.scene.assets, warnings)
        }
    })
}

/// `node` checked, which bounds every value the conversion to `f32` takes
/// (its transform entries and its transformed corners within
/// ±`MAX_ART_EXTENT_PT`).
fn validate(node: &ArtNode) -> Result<(), PageCompileError> {
    node.validate().map_err(|e| PageCompileError::Art {
        id: node.id,
        name: node.name.clone(),
        field: e.field.name(),
        message: e.message,
    })
}

/// The group of one validated node: its items under its transform; `None`
/// when it paints nothing.
fn shape_group(
    node: &ArtNode,
    placed: &Affine,
    assets: &carto_core::Assets,
    warnings: &mut Vec<String>,
) -> Option<Group> {
    use carto_core::art::surface_paint::GradientSpace;
    use carto_core::display_list::{GradientUnits, PaintTransform, Pattern, PatternOrigin};
    let inverse = carto_core::art::transform::invert(placed);
    let items = node
        .kind
        .to_items_with_paints(&node.appearance, &mut |slot| {
            let mut paint = slot.ir_paint();
            if let (Some(g), Some(gradient)) = (slot.paint.gradient(), &mut paint.gradient) {
                let local = match g.units {
                    GradientSpace::Page => inverse,
                    GradientSpace::Object => Some(node.object_paint_to_local()),
                };
                if let Some(m) = local {
                    gradient.units =
                        GradientUnits::TransformedPoints(PaintTransform::new(m.map(|v| v as f32)));
                }
            }
            if let Some(pattern) = slot.paint.pattern() {
                let Some(asset) = assets.get(&pattern.asset) else {
                    warnings.push(format!("pattern asset {} is missing", pattern.asset));
                    return paint;
                };
                match crate::pattern::artwork_tile(&pattern.asset, asset, pattern.scale) {
                    Ok((image, [sx, sy])) => {
                        let (sin, cos) = pattern.rotation_deg.to_radians().sin_cos();
                        let [x, y] = pattern.origin_pt;
                        let placement = [sx * cos, sx * sin, -sy * sin, sy * cos, x, y];
                        if let Some(inv) = inverse {
                            let local = compose(&inv, &placement);
                            paint.color = carto_core::Color::WHITE;
                            paint.pattern = Some(Pattern {
                                image: std::sync::Arc::new(image),
                                scale: 1.,
                                origin: PatternOrigin::Placed(PaintTransform::new(
                                    local.map(|v| v as f32),
                                )),
                            });
                        }
                    }
                    Err(error) => {
                        warnings.push(format!("pattern asset {}: {error}", pattern.asset))
                    }
                }
            }
            paint
        });
    drawing_group(node, items)
}

fn node_group(node: &ArtNode) -> Option<Group> {
    drawing_group(node, node.kind.to_items(&node.appearance))
}

fn drawing_group(node: &ArtNode, items: Vec<Item>) -> Option<Group> {
    if items.is_empty() {
        return None;
    }
    Some(Group {
        name: Some(node.name.clone()),
        transform: node.transform.map(|v| v as f32),
        items,
        ..Group::default()
    })
}

#[cfg(test)]
mod tests;
