//! Terrain in a page export (#863): each map frame's terrain layers
//! rendered into the compiled page as images.
//!
//! A frame's scene leaves a terrain layer's group empty and warns that it
//! "requires a prepared terrain scene source" (`carto_render::scene`):
//! terrain is rendered by the session's terrain pipeline, not the scene
//! builder. A page export renders it here, once, into the display list
//! every format draws, so the PNG, the SVG and the PDF of a page show the
//! same terrain image. It follows the map export
//! (`map_export::capture`): the layer's durable terrain document is
//! captured at Final quality, prepared with local sources only (no network
//! request), published, opened as a worker, and rendered into one
//! [`TerrainOutputGrid`] per frame.
//!
//! The grid is a pixel lattice over the frame's viewport
//! (`page::frame::frame_viewport`, whole points from the box's top-left
//! corner, or for a turned frame, #895, the whole points that cover the
//! turned box, the image then turned with the map's group as pixels) at
//! [`PAGE_TERRAIN_DPI`]: its sides the viewport's in pixels,
//! rounded up, each axis sampled at the viewport's extent over its pixels.
//! Only the window of it that covers the terrain's processing grid (its
//! extent in the map CRS, one pixel more on every side) is rendered, so
//! the image is no larger than the terrain on the page and a world map
//! does not sample the projection where the terrain is not. A window of
//! more than [`MAX_FRAME_TERRAIN_PIXELS`] (the terrain renderer's limit)
//! is rendered at the highest resolution within it, with a warning naming
//! it. The image replaces the layer group's (empty) items, so the group's
//! opacity and blend mode and the frame's clip apply to it, and the
//! warning goes; a terrain outside the frame draws nothing there, and
//! needs no warning.
//!
//! Terrain is drawn in the map's CRS: a frame with a CRS of its own (#850)
//! leaves its terrain layers empty, and a frame at whose scale the
//! renderer cannot resolve the terrain's footprint (a fold of the
//! projection at a world scale) leaves it empty there, each with a warning
//! saying why. Any other failure of the terrain, such as a missing source,
//! fails the export.
//!
//! This runs while the page is prepared, under the engine lock, as the
//! frames' scenes are built (`page_export`): Stop cannot interrupt it, and
//! nothing commits late.

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use carto_core::art::{ArtKind, ArtNode, Page};
use carto_core::display_list::{DisplayList, Group, ImageItem, Item};
use carto_core::geo::Bbox;
use carto_core::terrain::TerrainQuality;
use carto_core::{LayerId, LayerKind};
use carto_render::Viewport;
use carto_render::page::frame::frame_viewport;
use carto_render::terrain_scene::TerrainOutputGrid;
use carto_terrain::executor::{Backend, TerrainExecutor};
use carto_terrain::{TerrainReadControl, TerrainReadError};

use crate::terrain_render::{TerrainRenderCapturePolicy, TerrainRenderWorker};
use crate::{Session, SessionError};

/// The resolution, in dots per inch of the page, at which a map frame's
/// terrain is rendered for export.
pub use carto_core::print_preset::PAGE_TERRAIN_DPI;
/// The most pixels one frame's terrain image has: the terrain renderer's
/// limit for one output grid.
pub const MAX_FRAME_TERRAIN_PIXELS: u64 = 16_777_216;
/// The memory the terrain of one page export may hold, its images
/// included.
const TERRAIN_BUDGET: u64 = 1 << 30;

/// One immutable comparison only. Layout proposals may edit the page
/// and its artwork but never the layers or input data. Match every grid
/// parameter, including the destination and sub-pixel sampling origin.
/// Apply must use a new read, even for a byte-identical project.
#[derive(Default)]
pub(crate) struct ComparisonTerrain {
    images: Vec<(LayerId, TerrainOutputGrid, ImageItem)>,
    bytes: usize,
}

impl ComparisonTerrain {
    fn find(&self, layer: LayerId, grid: TerrainOutputGrid) -> Option<ImageItem> {
        self.images
            .iter()
            .find(|(id, g, _)| *id == layer && *g == grid)
            .map(|(_, _, image)| image.clone())
    }

    fn keep(&mut self, layer: LayerId, grid: TerrainOutputGrid, image: &ImageItem) {
        // Keep only a bounded set of already leased, immutable pixels.
        let bytes = self.bytes.saturating_add(image.rgba.len());
        if bytes <= 64 << 20 && self.images.len() < 64 {
            self.images.push((layer, grid, image.clone()));
            self.bytes = bytes;
        }
    }

    #[cfg(test)]
    pub(crate) fn identities(&self) -> Vec<u64> {
        self.images
            .iter()
            .map(|(_, _, image)| image.rgba.cache_identity())
            .collect()
    }
}

impl Session {
    /// Render the terrain of every map frame of `page` into `dl`, the page
    /// compiled (see the module documentation).
    pub(crate) fn hydrate_page_terrain(
        &self,
        page: &Page,
        dl: &mut DisplayList,
    ) -> Result<(), SessionError> {
        self.hydrate_page_terrain_controlled(page, dl, None, None)
    }

    /// A proof shares the caller’s cancellation and native memory budget.
    /// Export keeps its own lazy budget when no control is supplied.
    pub(crate) fn hydrate_page_terrain_controlled(
        &self,
        page: &Page,
        dl: &mut DisplayList,
        mut control: Option<TerrainReadControl>,
        mut comparison: Option<&mut ComparisonTerrain>,
    ) -> Result<(), SessionError> {
        // The drawn frames, in drawing order, those in groups (#855) too.
        let mut frames = carto_core::art::group::visible_nodes(&page.items)
            .into_iter()
            .filter(|n| matches!(n.kind, ArtKind::Frame { .. }));
        let mut framed = Vec::new();
        framed_maps(&mut dl.root, &mut framed);
        let mut maps: Vec<(&ArtNode, &mut Group)> = Vec::new();
        for (name, map) in framed {
            // The next frame of that name: one before it drew no map.
            let Some(node) = frames.by_ref().find(|n| n.name == name) else {
                break;
            };
            maps.push((node, map));
        }
        let mut workers: HashMap<LayerId, TerrainRenderWorker> = HashMap::new();
        let mut executor = None;
        for (node, map) in maps {
            if let Some(control) = &control {
                control.check_cancelled()?;
            }
            let mut groups = Vec::new();
            terrain_groups(self, map, &mut groups);
            let ArtKind::Frame { w, h, view, .. } = &node.kind else {
                unreachable!("only frames are matched");
            };
            for group in groups {
                let layer = self.project.layer(group.layer).expect("a terrain layer");
                let say = |what: String| format!("map frame “{}”: {what}", node.name);
                let unprepared = say(format!(
                    "layer “{}” requires a prepared terrain scene source",
                    layer.name
                ));
                remove_warning(&mut dl.warnings, &unprepared);
                let not_drawn = |why: &str| {
                    say(format!(
                        "terrain layer “{}” is not drawn: {why}",
                        layer.name
                    ))
                };
                if view
                    .crs
                    .as_ref()
                    .is_some_and(|crs| *crs != self.project.crs)
                {
                    push_warning(
                        &mut dl.warnings,
                        not_drawn(
                            "terrain draws in the map's CRS, and the frame has a CRS of its own",
                        ),
                    );
                    continue;
                }
                let LayerKind::Terrain { document } = &layer.kind else {
                    unreachable!("terrain_groups finds terrain layers");
                };
                let crs = self.project.crs.to_auth_string();
                let extent = document
                    .processing
                    .as_ref()
                    .ok_or_else(|| {
                        SessionError::Other(format!(
                            "terrain “{}” has no resolved processing grid",
                            layer.name
                        ))
                    })
                    .and_then(|p| {
                        carto_data::terrain::processing_grid_extent(&p.grid, &crs).map_err(|e| {
                            SessionError::Other(format!("terrain “{}”: {e}", layer.name))
                        })
                    })?;
                let vp =
                    frame_viewport(view, *w, *h, carto_data::geographic_degrees_per_unit(&crs));
                let Some((grid, dpi)) = terrain_grid(&vp, &extent)? else {
                    // Outside the frame: nothing of it is shown there.
                    continue;
                };
                if let Some(image) = comparison.as_ref().and_then(|c| c.find(group.layer, grid)) {
                    set_items(map, &group.id, Item::Image(image));
                    continue;
                }
                if control.is_none() {
                    control = Some(TerrainReadControl::new(TERRAIN_BUDGET)?);
                }
                let Some(control) = &control else {
                    unreachable!("set above");
                };
                let worker = match workers.entry(group.layer) {
                    Entry::Occupied(e) => e.into_mut(),
                    Entry::Vacant(e) => e.insert(self.terrain_worker(group.layer, control)?),
                };
                let executor =
                    executor.get_or_insert_with(|| TerrainExecutor::new(Backend::Auto, 64 << 20));
                let image = match worker.render(executor, grid) {
                    Ok(image) => image,
                    Err(TerrainReadError::UnsupportedFootprint(why)) => {
                        push_warning(
                            &mut dl.warnings,
                            not_drawn(&format!("at the frame's scale, {why}")),
                        );
                        continue;
                    }
                    Err(e) => return Err(e.into()),
                };
                if dpi < PAGE_TERRAIN_DPI {
                    push_warning(
                        &mut dl.warnings,
                        say(format!(
                            "terrain layer “{}” was rendered at {dpi:.0} dpi, not \
                             {PAGE_TERRAIN_DPI:.0}, to stay within {MAX_FRAME_TERRAIN_PIXELS} \
                             pixels",
                            layer.name
                        )),
                    );
                }
                for reason in image.stats.fallback_reasons.as_slice() {
                    push_warning(&mut dl.warnings, say(reason.clone()));
                }
                let item = ImageItem {
                    width: grid.width,
                    height: grid.height,
                    rgba: image.pixels,
                    dest: grid.dest.map(|v| v as f32),
                };
                if dpi == PAGE_TERRAIN_DPI
                    && image.stats.fallback_reasons.as_slice().is_empty()
                    && let Some(cache) = comparison.as_deref_mut()
                {
                    cache.keep(group.layer, grid, &item);
                }
                set_items(map, &group.id, Item::Image(item));
            }
        }
        Ok(())
    }

    /// A worker that renders terrain layer `layer` as it is saved, at
    /// Final quality, from local sources only.
    fn terrain_worker(
        &self,
        layer: LayerId,
        control: &TerrainReadControl,
    ) -> Result<TerrainRenderWorker, SessionError> {
        let capture = self
            .capture_terrain_render_with_policy(
                &layer.to_string(),
                TerrainQuality::Final,
                TerrainRenderCapturePolicy::Durable,
                control,
            )?
            .with_url_resolver(crate::terrain::local_only_url_resolver());
        let prepared = capture.prepare(self.db.as_ref(), control)?;
        let render = self.finish_terrain_render(prepared)?;
        Ok(render.into_worker(control)?)
    }
}

/// The frames under `g` that drew a map, a group of artwork's (#855)
/// included: (the frame group's name, its `"map"` group), in drawing order.
fn framed_maps<'a>(g: &'a mut Group, out: &mut Vec<(String, &'a mut Group)>) {
    for item in &mut g.items {
        let Item::Group(child) = item else { continue };
        let name = child.name.clone().unwrap_or_default();
        let is_frame = child
            .items
            .iter()
            .any(|i| matches!(i, Item::Group(m) if m.name.as_deref() == Some("map")));
        if !is_frame {
            framed_maps(child, out);
            continue;
        }
        if let Some(map) = child.items.iter_mut().find_map(|i| match i {
            Item::Group(map) if map.name.as_deref() == Some("map") => Some(map),
            _ => None,
        }) {
            out.push((name, map));
        }
    }
}

/// A terrain layer's group in a frame's map.
struct TerrainGroup {
    id: String,
    layer: LayerId,
}

/// The terrain layer groups under `g`, in drawing order.
fn terrain_groups(session: &Session, g: &Group, out: &mut Vec<TerrainGroup>) {
    for item in &g.items {
        let Item::Group(child) = item else { continue };
        let layer = (child.id.as_deref())
            .and_then(|id| id.parse().ok())
            .map(LayerId)
            .filter(|id| {
                session
                    .project
                    .layer(*id)
                    .is_some_and(|l| matches!(l.kind, LayerKind::Terrain { .. }))
            });
        match layer {
            Some(layer) => out.push(TerrainGroup {
                id: child.id.clone().unwrap_or_default(),
                layer,
            }),
            None => terrain_groups(session, child, out),
        }
    }
}

/// Make `item` the only item of the group of id `id` under `g`; the item
/// back when there is no such group.
fn set_items(g: &mut Group, id: &str, item: Item) -> Option<Item> {
    let mut item = Some(item);
    for child in &mut g.items {
        let Item::Group(child) = child else { continue };
        if child.id.as_deref() == Some(id) {
            child.items = vec![item.take()?];
            return None;
        }
        item = set_items(child, id, item.take()?);
        item.as_ref()?;
    }
    item
}

/// The sides in pixels of the lattice over `vp` at `dpi`: the viewport's,
/// rounded up.
fn lattice(vp: &Viewport, dpi: f64) -> [f64; 2] {
    let scale = dpi / 72.0;
    [
        (f64::from(vp.width_px) * scale).ceil().max(1.0),
        (f64::from(vp.height_px) * scale).ceil().max(1.0),
    ]
}

/// `[x0, y0, x1, y1]`, the pixels of the `size` lattice over `vp` that
/// cover `bounds` (map CRS) with one pixel more on every side; `None` when
/// it is outside the viewport.
fn window(vp: &Viewport, size: [f64; 2], bounds: &Bbox) -> Option<[f64; 4]> {
    let e = &vp.extent;
    let step = [e.width() / size[0], e.height() / size[1]];
    let x0 = ((bounds.min_x - e.min_x) / step[0]).floor() - 1.0;
    let x1 = ((bounds.max_x - e.min_x) / step[0]).ceil() + 1.0;
    let y0 = ((e.max_y - bounds.max_y) / step[1]).floor() - 1.0;
    let y1 = ((e.max_y - bounds.min_y) / step[1]).ceil() + 1.0;
    let [x0, y0] = [x0.max(0.0), y0.max(0.0)];
    let [x1, y1] = [x1.min(size[0]), y1.min(size[1])];
    (x0.is_finite() && y0.is_finite() && x0 < x1 && y0 < y1).then_some([x0, y0, x1, y1])
}

/// The grid a frame's terrain of extent `bounds` is rendered into (see the
/// module documentation), and its resolution in dpi; `None` when the
/// terrain is outside the viewport.
fn terrain_grid(
    vp: &Viewport,
    bounds: &Bbox,
) -> Result<Option<(TerrainOutputGrid, f64)>, SessionError> {
    let mut dpi = PAGE_TERRAIN_DPI;
    // At most a few steps: each scales the window's pixels to the limit,
    // and only the rounding of its sides can overshoot it.
    for _ in 0..8 {
        let size = lattice(vp, dpi);
        let Some([x0, y0, x1, y1]) = window(vp, size, bounds) else {
            return Ok(None);
        };
        let pixels = (x1 - x0) * (y1 - y0);
        if pixels > MAX_FRAME_TERRAIN_PIXELS as f64 {
            dpi *= (MAX_FRAME_TERRAIN_PIXELS as f64 / pixels).sqrt() * 0.999;
            continue;
        }
        let e = &vp.extent;
        let points = [
            f64::from(vp.width_px) / size[0],
            f64::from(vp.height_px) / size[1],
        ];
        let grid = TerrainOutputGrid {
            width: (x1 - x0) as u32,
            height: (y1 - y0) as u32,
            origin: [e.min_x, e.max_y],
            step: [e.width() / size[0], e.height() / size[1]],
            offset: [x0 as u32, y0 as u32],
            dest: [
                x0 * points[0],
                y0 * points[1],
                (x1 - x0) * points[0],
                (y1 - y0) * points[1],
            ],
        };
        grid.validate()?;
        return Ok(Some((grid, dpi)));
    }
    Err(SessionError::Other(
        "the terrain image of a map frame could not be sized within the renderer's limit".into(),
    ))
}

fn remove_warning(warnings: &mut Vec<String>, warning: &str) {
    if let Some(i) = warnings.iter().position(|w| w == warning) {
        warnings.remove(i);
    }
}

fn push_warning(warnings: &mut Vec<String>, warning: String) {
    if !warnings.contains(&warning) {
        warnings.push(warning);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `w` × `h` point viewport, 10 map units a point, from (0, 0).
    fn viewport(w: u32, h: u32) -> Viewport {
        Viewport {
            extent: Bbox::new(0.0, 0.0, f64::from(w) * 10.0, f64::from(h) * 10.0),
            width_px: w,
            height_px: h,
        }
    }

    /// A frame's terrain is rendered at 300 dpi on the viewport's lattice,
    /// only where it is: the window over its extent, one pixel more on
    /// every side, clamped to the viewport; nothing outside it.
    #[test]
    fn a_frame_terrain_grid_is_the_window_over_the_terrain_at_300_dpi() {
        let vp = viewport(144, 72);
        // The whole viewport: 600 × 300 pixels, 2.4 map units each.
        let all = Bbox::new(-100.0, -100.0, 2000.0, 1000.0);
        let (grid, dpi) = terrain_grid(&vp, &all).unwrap().unwrap();
        assert_eq!((grid.width, grid.height, dpi), (600, 300, 300.0));
        assert_eq!((grid.offset, grid.origin), ([0, 0], [0.0, 720.0]));
        assert_eq!(grid.step, [2.4, 2.4]);
        assert_eq!(grid.dest, [0.0, 0.0, 144.0, 72.0]);
        // 24–48 map units across and 696–720 up: pixels 10–20 and 0–10,
        // grown by one.
        let (grid, _) = terrain_grid(&vp, &Bbox::new(24.0, 696.0, 48.0, 720.0))
            .unwrap()
            .unwrap();
        assert_eq!((grid.offset, grid.width, grid.height), ([9, 0], 12, 11));
        assert_eq!(grid.dest, [9.0 * 0.24, 0.0, 12.0 * 0.24, 11.0 * 0.24]);
        assert_eq!(
            terrain_grid(&vp, &Bbox::new(5000.0, 0.0, 6000.0, 10.0)).unwrap(),
            None
        );
        // 101 pt is 420.83 pixels: the lattice grows to whole pixels and
        // its samples spread over the viewport.
        let (grid, _) = terrain_grid(&viewport(101, 50), &all).unwrap().unwrap();
        assert_eq!((grid.width, grid.height), (421, 209));
        assert_eq!(grid.dest, [0.0, 0.0, 101.0, 50.0]);
    }

    /// A terrain over an A2 main map (1106 × 1276 pt) at 300 dpi would be
    /// 24.5 megapixels: it gets the highest resolution within the limit.
    #[test]
    fn a_large_terrain_window_is_rendered_within_the_renderer_limit() {
        let vp = viewport(1106, 1276);
        let all = Bbox::new(-1.0, -1.0, 1e6, 1e6);
        let (grid, dpi) = terrain_grid(&vp, &all).unwrap().unwrap();
        assert!(u64::from(grid.width) * u64::from(grid.height) <= MAX_FRAME_TERRAIN_PIXELS);
        assert!((240.0..250.0).contains(&dpi), "{dpi}");
        assert_eq!(grid.dest, [0.0, 0.0, 1106.0, 1276.0]);
    }

    /// #895: a turned frame's terrain layer group is under the frame's
    /// turned map group; hydration finds it there, so its image, laid on
    /// the covering viewport's lattice (`frame_viewport`), is turned with
    /// the rest of the map as pixels: the lit relief is never recomputed
    /// for the turn and its light stays relative to grid north.
    #[test]
    fn a_turned_frame_hydrates_its_terrain_inside_the_turn() {
        use carto_core::art::{FrameView, PageSize};
        use carto_core::terrain::{LegacyTerrainPipeline, TerrainDocument};
        let Ok(db) = carto_data::Database::open_in_memory() else {
            eprintln!("skipped: spatial extension unavailable");
            return;
        };
        let mut s = Session::new("Turned relief");
        s.project.crs = carto_core::Crs::WEB_MERCATOR;
        let relief = carto_core::Layer::new(
            "Relief",
            LayerKind::Terrain {
                document: TerrainDocument::from_legacy(
                    carto_core::RasterSource::File {
                        path: "dem.tif".into(),
                        managed: None,
                    },
                    LegacyTerrainPipeline::default(),
                ),
            },
        );
        let relief_id = relief.id;
        s.project.layers.push(relief);
        let mut page = Page::new("A4", PageSize::A4.size_pt(false));
        let view = FrameView {
            rotation_deg: 30.0,
            ..FrameView::fixed([0.0, 0.0], 1_000_000.0)
        };
        let mut node = ArtNode::new(
            "Map",
            ArtKind::Frame {
                w: 288.0,
                h: 216.0,
                view: view.clone(),
                clip: true,
            },
        );
        node.transform[4] = 50.0;
        page.items.push(node);
        let page_id = page.id;
        s.project.pages.push(page);
        let compile = |db| {
            carto_render::page::compile_page(
                &s.project,
                db,
                page_id,
                &carto_render::page::PageCompileOptions::default(),
            )
            .unwrap()
        };
        let mut dl = compile(None);
        assert_eq!(
            dl,
            compile(Some(&db)),
            "terrain-only frames need no database"
        );
        let mut framed = Vec::new();
        framed_maps(&mut dl.root, &mut framed);
        let [(name, map)] = framed.as_mut_slice() else {
            panic!("one framed map")
        };
        assert_eq!(name, "Map");
        let mut groups = Vec::new();
        terrain_groups(&s, map, &mut groups);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].layer, relief_id);
        let vp = frame_viewport(&view, 288.0, 216.0, None);
        let (grid, _) = terrain_grid(&vp, &vp.extent).unwrap().unwrap();
        assert_eq!(grid.dest, [0.0, 0.0, 358.0, 332.0], "the covering viewport");
        let image = Item::Image(ImageItem {
            width: 1,
            height: 1,
            rgba: vec![0u8; 4].into(),
            dest: grid.dest.map(|v| v as f32),
        });
        assert_eq!(set_items(map, &groups[0].id, image.clone()), None);
        let Some(Item::Group(turned)) = map.items.first() else {
            panic!("{:?}", map.items)
        };
        assert_eq!(turned.name.as_deref(), Some(carto_render::TURNED_MAP_GROUP));
        assert_eq!(
            turned.transform,
            carto_render::page::frame::frame_turn(&view, 288.0, 216.0, &vp).map(|v| v as f32)
        );
        let Some(Item::Group(layer)) = turned.items.first() else {
            panic!()
        };
        assert_eq!(layer.items, [image]);
    }

    #[test]
    fn set_items_replaces_the_items_of_the_nested_group_of_the_id() {
        let mut inner = Group {
            id: Some("b".into()),
            ..Group::default()
        };
        inner.push(Item::Group(Group::default()));
        let mut outer = Group {
            id: Some("a".into()),
            ..Group::default()
        };
        outer.push(Item::Group(inner));
        let mut map = Group::named("map");
        map.push(Item::Group(outer));
        let image = Item::Image(ImageItem {
            width: 1,
            height: 1,
            rgba: vec![0u8; 4].into(),
            dest: [0.0, 0.0, 1.0, 1.0],
        });
        assert_eq!(set_items(&mut map, "b", image.clone()), None);
        let Item::Group(outer) = &map.items[0] else {
            panic!("the layer group")
        };
        let Item::Group(inner) = &outer.items[0] else {
            panic!("the child layer group")
        };
        assert_eq!(inner.items, std::slice::from_ref(&image));
        assert_eq!(set_items(&mut map, "c", image.clone()), Some(image));
    }
}
