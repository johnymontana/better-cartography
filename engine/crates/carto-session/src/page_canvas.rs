//! The Layout canvas's page (#843): a page's artwork drawn into the app's
//! Metal view through the display list the export draws
//! (`carto_render::page::compile_page`, #840), by the shared Skia Metal
//! renderer the map canvas uses, under one uniform zoom and offset, so the
//! canvas shows what a PNG export of the page holds, only scaled.
//!
//! The page is compiled on the caller's thread, under the engine lock. A
//! page of artwork alone is a handful of nodes; a map frame (#844) builds
//! its map's scene, so the canvas builds it as the map canvas bounds its
//! own: at most [`VERTEX_BUDGET`] coordinates a layer, and offline
//! (`SceneOptions::offline`): vector tiles draw only what is cached and a
//! raster read over the network is left out, each with a warning, so a
//! frame never waits on the network here. An export builds frames whole.
//! The compiled list is kept and reused while the page, the project, the
//! data, the assets, the package location and the map canvas's stored
//! tiles are what it was compiled from, so a resize or a second query ([`Session::page_scene`]) does not
//! rebuild a frame's map.
//!
//! [`Session::page_scene`] reports what that display list holds (how many
//! nodes paint, how many paths, their bounds) without a GPU, for the app's
//! tests and diagnostics.

use std::sync::Arc;

use carto_core::art::PageId;
use carto_core::display_list::{DisplayList, Group, Item, PathCmd};
use carto_render::metal::{MetalTarget, with_shared_renderer};
use carto_render::page::{PageCompileError, compile_page_canvas};
use carto_render::{SceneOptions, VERTEX_BUDGET, ViewTransform};
use serde::Serialize;

use crate::{Session, SessionError, ValidationProblem};

/// What the Layout canvas draws of one page: [`Session::page_scene`].
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct PageScene {
    pub page_id: PageId,
    /// `[width, height]` of the trim box, in points.
    pub size_pt: [f64; 2],
    /// The nodes drawn: the visible nodes that paint something, one group
    /// each, bottom first.
    pub item_count: usize,
    /// The path items those groups hold (a filled and stroked rectangle is
    /// one path with both).
    pub path_count: usize,
    /// `[min_x, min_y, max_x, max_y]` in page points from the trim box's
    /// top-left corner, y down, of every drawn path's control points
    /// through its node's transform (exact for straight segments, the
    /// control hull for curves; stroke widths left out), grown by the reach
    /// of a node's drop shadows and blurs (#885). `None` when
    /// nothing is drawn.
    pub bounds_pt: Option<[f64; 4]>,
}

/// What the Layout canvas's page was compiled from.
#[derive(Debug, PartialEq)]
struct CompiledPageKey {
    page: PageId,
    project: carto_core::Project,
    data_revision: u64,
    database: Option<u64>,
    /// The map canvas's tile loader stores tiles a frame then draws.
    tile_version: u64,
    scene: SceneOptions,
}

/// The Layout canvas's last compiled page and what it was compiled from.
#[derive(Debug)]
pub(crate) struct CompiledPage {
    key: CompiledPageKey,
    dl: Arc<DisplayList>,
}

/// The largest zoom of [`Session::render_page_into_texture`], in texture
/// pixels per page point: 64 is 6400 % on a 1× display.
pub const MAX_PAGE_CANVAS_ZOOM: f64 = 128.0;

fn refuse(path: &str, message: impl Into<String>) -> SessionError {
    SessionError::Validation(vec![ValidationProblem {
        path: path.into(),
        code: "range".into(),
        message: message.into(),
    }])
}

/// The compiled page and, only when needed, independent terrain inputs.
/// Prepare after dropping the document lock. The live editor keeps the
/// original canvas list, even when a proof fails or gets cancelled.
pub struct PrintPageCapture {
    job: SeparationJob,
    relief: Option<(Session, PageId)>,
}

pub(crate) fn needs_relief(list: &DisplayList) -> bool {
    list.warnings
        .iter()
        .any(|s| s.ends_with("requires a prepared terrain scene source"))
}

impl PrintPageCapture {
    pub fn prepare(
        mut self,
        control: &carto_terrain::TerrainReadControl,
    ) -> Result<SeparationJob, SessionError> {
        control.check_cancelled()?;
        if let Some((source, id)) = self.relief {
            let page = source
                .project
                .page(id)
                .ok_or_else(|| SessionError::PageNotFound(id.to_string()))?;
            let list = Arc::make_mut(&mut self.job.list);
            source.hydrate_page_terrain_controlled(page, list, Some(control.clone()), None)?;
            control.check_cancelled()?;
            if needs_relief(list) || list.warnings.iter().any(|s| s.contains("” is not drawn:")) {
                return Err(refuse("/proof/terrain", list.warnings.join(", ")));
            }
        }
        Ok(self.job)
    }
}

/// A snapshot to render without holding the document lock.
pub struct SeparationJob {
    list: Arc<DisplayList>,
    size: [f64; 2],
}

impl SeparationJob {
    pub fn artwork(&self) -> PlateCanvas {
        PlateCanvas(Arc::clone(&self.list))
    }

    pub fn plate_region(
        &self,
        overprint: bool,
        hidden: &[String],
        region: carto_render::separations::Region,
        control: &carto_terrain::TerrainReadControl,
    ) -> Result<PlateCanvas, SessionError> {
        let image = carto_render::separations::proof_region(
            &self.list, self.size, overprint, hidden, region, control,
        )
        .map_err(|why| refuse("/proof/plates", why))?;
        Ok(PlateCanvas(Arc::new(image)))
    }

    pub fn run(
        &self,
        overprint: bool,
    ) -> Result<carto_render::separations::Separations, SessionError> {
        carto_render::separations::separate(&self.list, self.size, overprint)
            .map_err(|why| refuse("/proof/plates", why))
    }
}

/// A screen-only published plate composite. No connection to a mutable session.
pub struct PlateCanvas(pub Arc<DisplayList>);

impl PlateCanvas {
    /// # Safety
    /// All Metal handles must be live and valid as for Session::render_page_into_texture.
    pub unsafe fn render(
        &self,
        target: &MetalTarget,
        zoom: f64,
        offset: [f64; 2],
    ) -> Result<(), SessionError> {
        check_transform(zoom, offset)?;
        // SAFETY: caller provides the device, queue and live destination.
        unsafe { draw_page(target, &self.0, zoom, offset) }
    }
}

impl Session {
    /// Offline page compilation and plate inspection use the same page snapshot.
    pub fn capture_print_job(&self, page_id: &str) -> Result<PrintPageCapture, SessionError> {
        let id = self.existing_page(page_id)?;
        if let Some(page) = self.project.page(id) {
            crate::page_terrain::require_printable(page)?;
        }
        let (id, list) = self.compile_canvas_page(page_id)?;
        let size = self
            .project
            .page(id)
            .ok_or_else(|| SessionError::PageNotFound(page_id.into()))?
            .size_pt;
        let relief = if needs_relief(&list) {
            Some((crate::proposal::layout_shadow(self)?, id))
        } else {
            None
        };
        Ok(PrintPageCapture {
            job: SeparationJob { list, size },
            relief,
        })
    }

    pub fn separation_job(&self, page_id: &str) -> Result<SeparationJob, SessionError> {
        let control = crate::map_export::MapExportControl::preview()?;
        self.capture_print_job(page_id)?.prepare(control.terrain())
    }

    pub fn separations(
        &self,
        page_id: &str,
    ) -> Result<carto_render::separations::Separations, SessionError> {
        self.separation_job(page_id)?.run(true)
    }

    /// Build the display lookup table for a packaged or installed proof profile.
    /// The profile belongs to the viewer. Neither it nor the simulation is an edit.
    pub fn page_proof_cube(
        &self,
        profile: &[u8],
        intent: &str,
        paper: bool,
        black: bool,
    ) -> Result<Vec<u8>, SessionError> {
        let intent = intent
            .parse()
            .map_err(|message: String| refuse("/proof/intent", message))?;
        carto_render::color_profile::proof::cube(profile, intent, paper, black)
            .map_err(|message| refuse("/proof/profile", message))
    }

    /// The page's display list as the canvas draws it: the trim box at the
    /// origin, as [`prepare_page_export`](Self::prepare_page_export)
    /// compiles it without bleed.
    pub(crate) fn compile_canvas_page(
        &self,
        page_id: &str,
    ) -> Result<(PageId, Arc<DisplayList>), SessionError> {
        let id = self.existing_page(page_id)?;
        // Map frames (#844) build their scenes with the package's assets and
        // caches, as the page export does, but bounded and offline (see the
        // module documentation).
        let scene = SceneOptions {
            vertex_budget: VERTEX_BUDGET,
            offline: true,
            ..self.export_scene_options()
        };
        let key = CompiledPageKey {
            page: id,
            project: self.project.clone(),
            data_revision: self.data_revision,
            database: self.db.as_ref().map(carto_data::Database::id),
            tile_version: self.scene.tile_version(),
            scene,
        };
        if let Some(compiled) = self.page_canvas.borrow().as_ref()
            && compiled.key == key
        {
            return Ok((id, Arc::clone(&compiled.dl)));
        }
        let images = self.page_terrain.borrow().images(self, id);
        let dl = compile_page_canvas(&self.project,self.db.as_ref(),id,&key.scene,&images)
        .map_err(|e| match e {
            PageCompileError::PageNotFound(id) => SessionError::PageNotFound(id.to_string()),
            PageCompileError::Art {
                id: art,
                name,
                field,
                message,
            } => refuse(
                "/page_id",
                format!(
                    "artwork “{name}” ({art}) on the page cannot be drawn: its {field} is out of \
                     range: {message}"
                ),
            ),
            e @ PageCompileError::Map { .. } => SessionError::Other(e.to_string()),
        })?;
        let dl = Arc::new(dl);
        self.page_canvas.replace(Some(CompiledPage {
            key,
            dl: Arc::clone(&dl),
        }));
        Ok((id, dl))
    }

    /// What the canvas draws of page `page_id` (see [`PageScene`]). A page
    /// id that does not exist is [`SessionError::PageNotFound`].
    pub fn page_scene(&self, page_id: &str) -> Result<PageScene, SessionError> {
        let (id, dl) = self.compile_canvas_page(page_id)?;
        let page = self.project.page(id).expect("compiled above");
        let mut path_count = 0;
        let mut bounds = None;
        let parent = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
        walk(&dl.root, parent, &mut path_count, &mut bounds);
        Ok(PageScene {
            page_id: id,
            size_pt: page.size_pt,
            item_count: dl
                .root
                .items
                .iter()
                .filter(|i| matches!(i, Item::Group(_)))
                .count(),
            path_count,
            bounds_pt: bounds,
        })
    }

    /// Clear `target` to transparent and draw page `page_id`'s artwork into
    /// it: page point `p` (from the trim box's top-left, y down) lands on
    /// texture pixel `p × zoom + offset`. The app's Layout canvas passes its
    /// drawable, the view's points-to-pixels scale times the page scale as
    /// `zoom`, and the trim box's top-left corner in pixels as `offset`; the
    /// paper, margins and guides are the view's own chrome under and over
    /// the texture. The GPU work is submitted to the target's queue, not
    /// waited for, exactly as for the map canvas.
    ///
    /// A missing page is [`SessionError::PageNotFound`]; a zoom that is not
    /// more than 0 and at most [`MAX_PAGE_CANVAS_ZOOM`], or an offset that
    /// is not finite, is a [`SessionError::Validation`], and nothing is
    /// drawn.
    ///
    /// # Safety
    ///
    /// The pointers in `target` must be live Metal objects as described on
    /// [`MetalTarget`]; the device and queue are retained by the
    /// process-wide renderer until a different pair is passed.
    pub unsafe fn render_page_into_texture(
        &self,
        page_id: &str,
        target: &MetalTarget,
        zoom: f64,
        offset: [f64; 2],
    ) -> Result<(), SessionError> {
        check_transform(zoom, offset)?;
        let (_, dl) = self.compile_canvas_page(page_id)?;
        // SAFETY: caller provides the live Metal target.
        unsafe { draw_page(target, &dl, zoom, offset) }
    }
}

fn check_transform(zoom: f64, offset: [f64; 2]) -> Result<(), SessionError> {
    if !(zoom.is_finite() && zoom > 0.0 && zoom <= MAX_PAGE_CANVAS_ZOOM) {
        return Err(refuse(
            "/zoom",
            format!(
                "the zoom must be more than 0 and at most {MAX_PAGE_CANVAS_ZOOM} pixels per \
                     point, not {zoom}"
            ),
        ));
    }
    if !offset.iter().all(|v| v.is_finite()) {
        return Err(refuse("/offset", "the offset must be finite"));
    }
    Ok(())
}

unsafe fn draw_page(
    target: &MetalTarget,
    dl: &DisplayList,
    zoom: f64,
    offset: [f64; 2],
) -> Result<(), SessionError> {
    let transform = ViewTransform {
        scale: zoom,
        translate: offset,
    };
    // SAFETY: forwarded from the caller.
    unsafe {
        with_shared_renderer(target.device, target.queue, |renderer| {
            renderer.render(target, dl, None, transform)
        })
    }?;
    Ok(())
}

/// `a` after `b`: the affine map of applying `a` (a child's transform) and
/// then `b` (its parent's), in `[a, b, c, d, e, f]` order.
fn concat(child: [f64; 6], parent: [f64; 6]) -> [f64; 6] {
    let [a, b, c, d, e, f] = child;
    let [pa, pb, pc, pd, pe, pf] = parent;
    [
        pa * a + pc * b,
        pb * a + pd * b,
        pa * c + pc * d,
        pb * c + pd * d,
        pa * e + pc * f + pe,
        pb * e + pd * f + pf,
    ]
}

fn walk(group: &Group, parent: [f64; 6], paths: &mut usize, bounds: &mut Option<[f64; 4]>) {
    let t = concat(group.transform.map(f64::from), parent);
    // A group with effects (#885) draws past its paths by their reach: its
    // paths' bounds in its own space, grown by it, then mapped to the page.
    if !group.effects.is_empty() {
        let mut own = None;
        walk_items(group, IDENTITY, paths, &mut own);
        if let Some([x0, y0, x1, y1]) = own {
            let b = carto_core::display_list::effects_bounds(
                &group.effects,
                [x0, y0, x1, y1].map(|v| v as f32),
            )
            .map(f64::from);
            for corner in [[b[0], b[1]], [b[2], b[1]], [b[0], b[3]], [b[2], b[3]]] {
                extend(bounds, carto_core::art::apply_transform(&t, corner));
            }
        }
        return;
    }
    walk_items(group, t, paths, bounds);
}

const IDENTITY: [f64; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

fn extend(bounds: &mut Option<[f64; 4]>, [x, y]: [f64; 2]) {
    *bounds = Some(match *bounds {
        None => [x, y, x, y],
        Some([x0, y0, x1, y1]) => [x0.min(x), y0.min(y), x1.max(x), y1.max(y)],
    });
}

/// [`walk`] of `group`'s items, `t` being the group's own space to the
/// space `bounds` is in.
fn walk_items(group: &Group, t: [f64; 6], paths: &mut usize, bounds: &mut Option<[f64; 4]>) {
    for item in &group.items {
        match item {
            Item::Group(g) => walk(g, t, paths, bounds),
            Item::Path(p) => {
                *paths += 1;
                for cmd in &p.path.commands {
                    let points: &[[f32; 2]] = match cmd {
                        PathCmd::MoveTo(p) | PathCmd::LineTo(p) => std::slice::from_ref(p),
                        PathCmd::QuadTo(c, p) => &[*c, *p],
                        PathCmd::CubicTo(c1, c2, p) => &[*c1, *c2, *p],
                        PathCmd::Close => &[],
                    };
                    for q in points {
                        extend(
                            bounds,
                            carto_core::art::apply_transform(&t, q.map(f64::from)),
                        );
                    }
                }
            }
            Item::Text(_) | Item::Image(_) => {}
        }
    }
}

#[cfg(test)]
mod tests;
