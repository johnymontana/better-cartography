//! The canvas's scenes: built on a render thread, kept per layer, and drawn
//! stale under a transform while a fresh one is built (PLAN §4.7).
//!
//! Building a scene queries the database and converts every feature, which
//! is far too slow for the frame that asks for it. A [`SceneCache`] keeps the
//! scene it drew last and builds new ones on a render thread of its own, with
//! its own connections to the project database ([`Database::try_clone`]), so
//! the caller never waits for DuckDB:
//!
//! - A frame whose scene is built draws it.
//! - A [`FrameKind::Live`] frame (mid-gesture, mid-resize) draws the cached
//!   scene with the [`ViewTransform`] that places it in the new viewport,
//!   whatever its pixel size, while the project is unchanged, the zoom has
//!   drifted at most [`MAX_ZOOM_DRIFT`] and the view stays within the area
//!   the scene read ([`query_rect`]). The backend redraws the vectors under
//!   that transform, so they stay sharp (no bitmap scaling); only stroke
//!   widths and marker sizes scale with the zoom.
//! - Any other frame (a settled frame of a moved view, an edited layer,
//!   new data, a live frame beyond those bounds) asks the render thread for
//!   the scene it wants and draws the cached one under its transform
//!   meanwhile, or nothing (before the first scene, and after a change of
//!   map CRS): the frame is [stale](Frame::stale). When the
//!   build is done the [observer](SceneCache::set_observer) is called, on
//!   the render thread, and the next frame draws the new scene. Only the
//!   newest request is built: one that is superseded while it waits is
//!   dropped, and a scene older than the one drawn is never swapped in.
//!
//! A build can also finish late: after a newer request (a pinch past
//! [`MAX_ZOOM_DRIFT`] asks for a scene on every frame), or after the frames
//! stopped wanting it (one drew the scene on screen without asking for
//! another, as after an undo or a pan back, which withdraws the request and
//! drops it if it has not started). A late build reaches the screen only
//! when it shows the map the newest request asks for (the same project but
//! for the view, and the same data) somewhere else, which makes it a closer
//! stale picture than the one it replaces: that is how a scene lands in the
//! middle of a gesture. Any other late build is dropped, so a state no frame
//! asks for any more (an undone edit, an edit superseded by the next) never
//! shows, however briefly.
//!
//! On the render thread the layers missing from the per-layer cache are built
//! in parallel (rayon), each table-backed vector layer on its own
//! (`scene::Fragment`), and then assembled with the label pass, which needs
//! them all. A layer's fragment is keyed by the layer (its name, source and
//! style; opacity, blend mode, visibility and scale range apply at
//! assembly), the map CRS, the exact viewport and the data version, which
//! [`invalidate`](SceneCache::invalidate) replaces and which no other cache in
//! the process shares: editing one layer's style rebuilds that layer only and
//! assembles the rest from the cache. Fragments used by the last two scenes
//! are kept, so an undo is assembled without a query too. The result is the
//! display list [`build_scene`](crate::scene::build_scene) gives, which
//! exports and the CLI keep building synchronously, except that the canvas
//! draws at most [`VERTEX_BUDGET`](crate::scene::VERTEX_BUDGET) coordinates
//! per layer.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::raster_loader::RasterLoader;
use crate::terrain_scene::{
    TerrainDatabaseFactory, TerrainDatabaseVersion, TerrainOutputGrid, TerrainSceneSource,
};
use crate::tile_loader::{TileCoverage, TileLoader};
use carto_core::display_list::DisplayList;
use carto_core::{Assets, Layer, LayerId, LayerKind, Project};
use carto_data::Database;
use rayon::prelude::*;

use crate::RenderError;
use crate::picture::PictureKeys;
use crate::scene::{
    Fragment, VERTEX_BUDGET, ViewTransform, Viewport, assemble, build_fragment,
    build_fragment_tiles, drawn_layers, query_rect,
};

/// How far the zoom may drift from the built scene, as a factor either way,
/// before a live frame asks for a new scene instead of only scaling it.
pub const MAX_ZOOM_DRIFT: f64 = 2.0;

/// Whether the view is moving, which decides how stale a scene may be drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameKind {
    /// Mid-gesture or mid-resize: draw the cached scene under a transform if
    /// the project is unchanged, the zoom drifted at most
    /// [`MAX_ZOOM_DRIFT`] and the view is within what the scene read, even
    /// at another pixel size.
    Live,
    /// The view at rest: draw a scene built for exactly this viewport, once
    /// the render thread has built it if the extent or the pixel size
    /// changed.
    Settled,
}

/// Called on the render thread each time it has built a scene; the next
/// frame draws it. Ask for a frame from here (and return quickly).
pub type SceneObserver = Arc<dyn Fn() + Send + Sync>;

/// What a frame draws: `list` moved into the frame's viewport by
/// `transform`.
#[derive(Debug, Clone, Copy)]
pub struct Frame<'a> {
    pub list: &'a DisplayList,
    pub transform: ViewTransform,
    /// The frame does not show the scene it asked for, which the render
    /// thread is building: it shows an older scene moved into place (or
    /// nothing, before the first scene and after a change of map CRS), and
    /// the observer is called when the new one is ready.
    pub stale: bool,
    /// What the Skia backends may cache `list`'s pictures under
    /// (`crate::picture`); `None` for the empty list.
    pub pictures: Option<&'a PictureKeys>,
}

pub struct SceneCache {
    /// The scene drawn last.
    current: Option<Entry>,
    /// The newest scene asked of the render thread, until a frame withdraws
    /// it ([`withdraw`](Self::withdraw)).
    requested: Option<Key>,
    /// The newest request whose build failed, and why: frames asking for
    /// it fail too, rather than ask again.
    failed: Option<(Key, String)>,
    /// Which data the scenes are built from: a new one from
    /// [`next_data_version`] when the cache is made, by
    /// [`invalidate`](Self::invalidate) and when the database is replaced.
    /// It is unique in the process, so the layer pictures keyed by it
    /// ([`PictureKeys::layers`]), which every cache drawing on a thread
    /// shares, are never another cache's or older data's.
    data_version: u64,
    /// Of the newest scene asked for; a scene carries the generation of its
    /// request. Withdrawing a request moves it on too: a build of an older
    /// generation is late ([`collect`](Self::collect)).
    generation: u64,
    worker: Option<Worker>,
    observer: Option<SceneObserver>,
    /// Scenes built, and layer fragments built for them.
    builds: Arc<Counters>,
    last_stale: bool,
    /// Drawn before the first scene is built.
    empty: DisplayList,
    /// The package's assets, which SVG markers draw.
    assets: Assets,
    package_dir: Option<PathBuf>,
    rasters: RasterLoader,
    /// Fetches the canvas's missing vector tiles in the background (#272).
    tiles: TileLoader,
    terrain: Option<Arc<dyn TerrainSceneSource>>,
    terrain_target: Option<(u32, u32, f64)>,
    terrain_database_version: Option<TerrainDatabaseVersion>,
}

impl std::fmt::Debug for SceneCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SceneCache")
            .field("generation", &self.generation)
            .field("data_version", &self.data_version)
            .field("builds", &self.builds())
            .field("last_stale", &self.last_stale)
            .finish_non_exhaustive()
    }
}

/// Closing the document stops its tile fetches: those in flight are
/// cancelled and the queue is dropped, without waiting (#272).
impl Drop for SceneCache {
    fn drop(&mut self) {
        self.tiles.close();
    }
}

impl Default for SceneCache {
    fn default() -> Self {
        Self::new()
    }
}

/// What a scene is built from.
#[derive(Debug, Clone, PartialEq)]
struct Key {
    /// The project, view included: committing a new view, editing a layer,
    /// undo and redo all ask for a new scene.
    project: Project,
    viewport: Viewport,
    data_version: u64,
    raster_version: u64,
    terrain_version: u64,
    terrain_compatibility: u64,
    terrain_grid: TerrainOutputGrid,
    /// The tile loader's version (#272): a stored vector tile asks for a
    /// new scene, as a raster window does.
    tile_version: u64,
}

impl Key {
    #[allow(clippy::too_many_arguments)]
    fn is(
        &self,
        project: &Project,
        viewport: &Viewport,
        data_version: u64,
        raster_version: u64,
        terrain_version: u64,
        terrain_compatibility: u64,
        terrain_grid: &TerrainOutputGrid,
        tile_version: u64,
    ) -> bool {
        self.tile_version == tile_version
            && self.terrain_version == terrain_version
            && self.terrain_compatibility == terrain_compatibility
            && self.terrain_grid == *terrain_grid
            && self.raster_version == raster_version
            && self.data_version == data_version
            && self.viewport == *viewport
            && same_project(&self.project, project)
    }

    /// Whether a scene of `other` shows the map a scene of `self` shows,
    /// perhaps somewhere else: the same data, and the same project but for
    /// the view committed in it, which only says where the map is looked at
    /// (the scene's viewport does that).
    fn same_map(&self, other: &Key) -> bool {
        let Project {
            schema_version,
            // A revision bump alone (#496) never makes a different map.
            document_id: _,
            parent_document_id: _,
            revision: _,
            name,
            crs,
            view: _,
            layers,
            terrain_presets: _,
            // Page and 3D scene metadata never change the map scene.
            pages: _,
            scenes: _,
            // Neither do the swatches artwork is painted from (#854).
            swatches: _,
            // Nor the document's colour profiles, which only pages use (#860).
            color: _,
            // Nor the text styles, which only page text uses (#867).
            text_styles: _,
            symbols: _,
            graphic_styles: _,
            // Declared analysis settings do not draw a layer.
            visibility: _,
            // Ground measurements do not change map drawing.
            measurement_policy: _,
            export_presets: _,
            publish_profiles: _,
            catalog_sources: _,
            unknown_fields: _,
        } = &self.project;
        self.data_version == other.data_version
            && self.terrain_compatibility == other.terrain_compatibility
            && *schema_version == other.project.schema_version
            && *name == other.project.name
            && *crs == other.project.crs
            && *layers == other.project.layers
    }
}

/// Whether two projects are equal but for their identity and revision
/// (#496): a commit that only bumps the revision, such as a document fork,
/// draws the same scene.
fn same_project(a: &Project, b: &Project) -> bool {
    let Project {
        schema_version,
        document_id: _,
        parent_document_id: _,
        revision: _,
        name,
        crs,
        view,
        layers,
        terrain_presets,
        // Page and 3D scene metadata never change the map scene.
        pages: _,
        scenes: _,
        // Neither do the swatches artwork is painted from (#854).
        swatches: _,
        // Nor the document's colour profiles, which only pages use (#860).
        color: _,
        // Nor the text styles, which only page text uses (#867).
        text_styles: _,
        symbols: _,
        graphic_styles: _,
        // Declared analysis settings do not draw a layer.
        visibility: _,
        // Ground measurements do not change map drawing.
        measurement_policy: _,
        export_presets: _,
        publish_profiles: _,
        catalog_sources: _,
        unknown_fields: _,
    } = a;
    *schema_version == b.schema_version
        && *name == b.name
        && *crs == b.crs
        && *view == b.view
        && *layers == b.layers
        && *terrain_presets == b.terrain_presets
}

#[derive(Debug)]
struct Entry {
    generation: u64,
    key: Key,
    list: DisplayList,
    pictures: PictureKeys,
    incomplete: bool,
}

/// Numbers the scenes of every cache in the process, for [`PictureKeys`].
static SCENES: AtomicU64 = AtomicU64::new(0);

/// Numbers the data versions of every cache in the process.
static DATA_VERSIONS: AtomicU64 = AtomicU64::new(0);

/// A data version no cache in the process has used. Two documents can have
/// the same layer (a duplicated package, a copy whose table was re-imported
/// since) at the same view and window size: a version per cache would hash
/// their layers alike, and the canvas would draw one document's layer
/// picture in the other's window.
fn next_data_version() -> u64 {
    DATA_VERSIONS.fetch_add(1, Ordering::Relaxed) + 1
}

impl Entry {
    /// The transform to draw this scene in `viewport` on a live frame, if
    /// it may be: the same project and data, a zoom within
    /// [`MAX_ZOOM_DRIFT`], and a view within what the scene's layers read.
    fn live_transform(
        &self,
        project: &Project,
        viewport: &Viewport,
        data_version: u64,
    ) -> Option<ViewTransform> {
        if self.key.data_version != data_version || !same_project(&self.key.project, project) {
            return None;
        }
        // `transform_to` holds across pixel sizes: its scale is the ratio of
        // the two viewports' pixels per map unit.
        let t = self.key.viewport.transform_to(viewport);
        let read = query_rect(&self.key.viewport.extent);
        let e = &viewport.extent;
        let within = e.min_x >= read.min_x
            && e.max_x <= read.max_x
            && e.min_y >= read.min_y
            && e.max_y <= read.max_y;
        let drift_ok = finite(&t) && (1.0 / MAX_ZOOM_DRIFT..=MAX_ZOOM_DRIFT).contains(&t.scale);
        (drift_ok && within).then_some(t)
    }
}

/// What the render thread has built.
#[derive(Debug, Default)]
struct Counters {
    scenes: AtomicU64,
    layers: AtomicU64,
}

fn finite(t: &ViewTransform) -> bool {
    t.scale.is_finite() && t.scale > 0.0 && t.translate.iter().all(|v| v.is_finite())
}

fn is_tile_layer(layer: &Layer) -> bool {
    matches!(
        layer.kind,
        LayerKind::Vector {
            source: carto_core::VectorSource::Tiles { .. },
            ..
        }
    )
}

fn same_terrain_content(a: &Project, b: &Project) -> bool {
    fn has_terrain(layer: &Layer) -> bool {
        match &layer.kind {
            LayerKind::Terrain { .. } => true,
            LayerKind::Group { children } => children.iter().any(has_terrain),
            _ => false,
        }
    }
    a.layers
        .iter()
        .filter(|l| has_terrain(l))
        .eq(b.layers.iter().filter(|l| has_terrain(l)))
}

impl SceneCache {
    pub fn new() -> Self {
        SceneCache {
            current: None,
            requested: None,
            failed: None,
            data_version: next_data_version(),
            generation: 0,
            worker: None,
            observer: None,
            builds: Arc::default(),
            last_stale: false,
            empty: DisplayList::default(),
            assets: Assets::new(),
            package_dir: None,
            rasters: RasterLoader::new(),
            tiles: TileLoader::new(),
            terrain: None,
            terrain_target: None,
            terrain_database_version: None,
        }
    }

    /// Install a session-specific terrain controller. Updating its captured
    /// model does not replace the controller; completion versions trigger cheap
    /// scene assembly while immutable numeric caches remain reusable.
    pub fn set_terrain_database_version(&mut self, version: Option<TerrainDatabaseVersion>) {
        self.terrain_database_version = version;
    }

    pub fn set_terrain_source(&mut self, source: Option<Arc<dyn TerrainSceneSource>>) {
        let unchanged = match (&self.terrain, &source) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if unchanged {
            return;
        }
        if let Some(old) = &self.terrain {
            old.retain_visible(&Default::default());
            old.set_observer(None);
        }
        if let Some(source) = &source {
            source.set_observer(self.observer.clone());
        }
        self.terrain = source;
        self.current = None;
        self.requested = None;
        self.failed = None;
        self.worker = None;
    }

    /// Device dimensions used only for terrain image sampling. Vector positions
    /// retain the existing point viewport. None uses one image pixel per point.
    pub fn set_terrain_target(&mut self, target: Option<(u32, u32, f64)>) {
        self.terrain_target = target;
    }

    fn terrain_grid(&self, viewport: &Viewport) -> Result<TerrainOutputGrid, RenderError> {
        let (width, height, scale) =
            self.terrain_target
                .unwrap_or((viewport.width_px, viewport.height_px, 1.));
        TerrainOutputGrid::from_viewport(viewport, width, height, scale)
    }

    /// The assets scenes draw SVG markers with (none at first). A set
    /// other than the one the cache has rebuilds every layer, as
    /// [`invalidate`](Self::invalidate) does.
    pub fn set_assets(&mut self, assets: &Assets) {
        if !self.assets.same(assets) && self.assets != *assets {
            self.assets = assets.clone();
            self.invalidate();
        }
    }

    /// The package directory for disk-cached tile sources.
    pub fn set_package_dir(&mut self, package_dir: Option<&Path>) {
        if self.package_dir.as_deref() != package_dir {
            self.package_dir = package_dir.map(Path::to_path_buf);
            self.invalidate();
        }
    }

    /// The data behind the project changed without the project changing
    /// (a table was imported or replaced): the next frame asks for a new
    /// scene, rebuilding every layer, and draws the cached one until it is
    /// ready. A replaced database is noticed by itself ([`Database::id`]).
    pub fn invalidate(&mut self) {
        self.data_version = next_data_version();
    }

    /// The tiles the newest canvas request of vector tile layer `layer`
    /// covers in this cache: cached, pending and failed (#272). `None`
    /// before a canvas frame asked for the layer (or after the database
    /// changed).
    pub fn tile_coverage(&self, layer: LayerId) -> Option<TileCoverage> {
        self.tiles.coverage(layer)
    }

    /// The newest canvas request of vector tile layer `layer` (#273): its
    /// zoom, cache table and tiles. `None` when [`tile_coverage`](Self::tile_coverage)
    /// is. Reads only.
    pub fn tile_view(&self, layer: LayerId) -> Option<crate::TileView> {
        self.tiles.view(layer)
    }

    /// A view of this cache's tile fetches that outlives it (tests and
    /// diagnostics).
    pub fn tile_fetch_monitor(&self) -> crate::TileFetchMonitor {
        self.tiles.monitor()
    }

    /// Block until `done` holds of `layer`'s [`tile_coverage`](Self::tile_coverage),
    /// checked each time one of its tiles is stored or fails; `false` once
    /// `timeout` passes. For tests and diagnostics: a canvas frame never
    /// waits for a tile.
    pub fn wait_for_tile_coverage(
        &self,
        layer: LayerId,
        timeout: Duration,
        done: impl Fn(&TileCoverage) -> bool,
    ) -> bool {
        self.tiles.wait_for(layer, timeout, done)
    }

    /// Changes whenever the background tile loader stores or fails a
    /// tile: a cache of anything drawn from the tile tables (the Layout
    /// canvas's page, #844) is out of date when it moves.
    pub fn tile_version(&self) -> u64 {
        self.tiles.version()
    }

    /// How many scenes have been built; for tests and diagnostics.
    pub fn builds(&self) -> u64 {
        self.builds.scenes.load(Ordering::Relaxed)
    }

    /// How many layers have been built for those scenes, each one query
    /// per rule in its scale range: a scene assembled from the per-layer
    /// cache builds none. For tests and diagnostics.
    pub fn layer_builds(&self) -> u64 {
        self.builds.layers.load(Ordering::Relaxed)
    }

    /// The table-feature paths of the canvas just drawn, when they refer to
    /// this exact model, viewport and database generation. Raster and tile
    /// arrivals have no authority to change a table feature's row identity.
    pub fn displayed_vectors(
        &self,
        project: &Project,
        viewport: &Viewport,
    ) -> Result<Option<&DisplayList>, RenderError> {
        let current = self
            .current
            .as_ref()
            .filter(|e| {
                e.key.project == *project
                    && e.key.viewport == *viewport
                    && e.key.data_version == self.data_version
            })
            .map(|e| &e.list);
        if current.is_none() && self.worker.is_some() {
            // A live canvas can still be showing an old view while its new
            // vector scene is built. A hit cannot be attributed to new rows
            // or new positions until the matching scene is actually drawn.
            return Err(RenderError::Build(
                "The map is redrawing. Select the feature again after the view settles.".into(),
            ));
        }
        Ok(current)
    }

    /// Whether the last [`frame`](Self::frame) was [stale](Frame::stale).
    pub fn last_frame_was_stale(&self) -> bool {
        self.last_stale
    }

    /// Call `observer` on the render thread whenever it has built a scene
    /// (`None` stops it). The app asks for a frame from it.
    /// Preserve the host callback when an owning document session is replaced.
    pub fn observer(&self) -> Option<SceneObserver> {
        self.observer.clone()
    }

    pub fn set_observer(&mut self, observer: Option<SceneObserver>) {
        if let Some(worker) = &self.worker {
            *lock(&worker.shared.observer) = observer.clone();
        }
        self.rasters.set_observer(observer.clone());
        self.tiles.set_observer(observer.clone());
        if let Some(terrain) = &self.terrain {
            terrain.set_observer(observer.clone());
        }
        self.observer = observer;
    }

    /// The scene to draw for `viewport`, and the transform to draw it with;
    /// see the [module docs](self). Never waits for a build: a frame whose
    /// scene is not built yet asks the render thread for it and is
    /// [stale](Frame::stale). Fails when the build of this very scene
    /// failed (a table the project names is missing, say), with its error.
    pub fn frame(
        &mut self,
        db: &Database,
        project: &Project,
        viewport: Viewport,
        kind: FrameKind,
    ) -> Result<Frame<'_>, RenderError> {
        self.frame_with_optional_database(Some(db), project, viewport, kind)
    }

    /// Raster/terrain scenes do not require a vector database. Only a vector
    /// fragment asks the worker's optional connection pool for a reader.
    pub fn frame_with_optional_database(
        &mut self,
        db: Option<&Database>,
        project: &Project,
        viewport: Viewport,
        kind: FrameKind,
    ) -> Result<Frame<'_>, RenderError> {
        viewport.validate()?;
        self.ensure_worker(db)?;
        self.collect();
        let dv = self.data_version;
        let rv = self.rasters.version();
        let lv = self.tiles.version();
        let tv = self.terrain.as_ref().map_or(0, |s| s.version());
        let tc = self.terrain.as_ref().map_or(0, |s| s.compatibility());
        let grid = self.terrain_grid(&viewport)?;
        let fresh = self
            .current
            .as_ref()
            .is_some_and(|e| e.key.is(project, &viewport, dv, rv, tv, tc, &grid, lv));
        if !fresh {
            if let Some((key, error)) = &self.failed
                && key.is(project, &viewport, dv, rv, tv, tc, &grid, lv)
            {
                self.last_stale = false;
                return Err(RenderError::Build(error.clone()));
            }
            let live = match (&self.current, kind) {
                (Some(e), FrameKind::Live)
                    if e.key.terrain_compatibility == tc && e.key.terrain_version == tv =>
                {
                    e.live_transform(project, &viewport, dv)
                }
                _ => None,
            };
            if live.is_none() {
                self.request(project, viewport, grid);
            } else {
                self.withdraw();
            }
            self.last_stale = live.is_none();
            // A scene of another map CRS is in other units (degrees and
            // metres, say): no transform puts it in place, so paper until the
            // new scene is ready.
            let movable = |e: &Entry| {
                e.key.project.crs == project.crs
                    && e.key.terrain_compatibility == tc
                    && same_terrain_content(&e.key.project, project)
                    && finite(&e.key.viewport.transform_to(&viewport))
            };
            return Ok(match (&self.current, live) {
                (Some(e), Some(t)) => Frame {
                    list: &e.list,
                    transform: t,
                    stale: false,
                    pictures: Some(&e.pictures),
                },
                (Some(e), None) if movable(e) => Frame {
                    list: &e.list,
                    transform: e.key.viewport.transform_to(&viewport),
                    stale: true,
                    pictures: Some(&e.pictures),
                },
                _ => Frame {
                    list: &self.empty,
                    transform: ViewTransform::IDENTITY,
                    stale: true,
                    pictures: None,
                },
            });
        }
        self.withdraw();
        let e = self.current.as_ref().expect("fresh means current");
        self.last_stale = e.incomplete;
        Ok(Frame {
            list: &e.list,
            transform: ViewTransform::IDENTITY,
            stale: e.incomplete,
            pictures: Some(&e.pictures),
        })
    }

    /// The scene for exactly `viewport`, waiting for the render thread if
    /// it has to build it: for offscreen renders that are read back (`carto
    /// render --gpu`), tests and benchmarks.
    pub fn settled_scene(
        &mut self,
        db: &Database,
        project: &Project,
        viewport: Viewport,
    ) -> Result<Frame<'_>, RenderError> {
        self.settled_scene_with_optional_database(Some(db), project, viewport)
    }

    pub fn settled_scene_with_optional_database(
        &mut self,
        db: Option<&Database>,
        project: &Project,
        viewport: Viewport,
    ) -> Result<Frame<'_>, RenderError> {
        while self
            .frame_with_optional_database(db, project, viewport, FrameKind::Settled)?
            .stale
        {
            self.wait();
        }
        self.frame_with_optional_database(db, project, viewport, FrameKind::Settled)
    }

    /// Block until the render thread has built every scene asked of it, and
    /// take the newest, which the next frame draws. Returns how long it
    /// waited.
    pub fn wait(&mut self) -> Duration {
        let start = Instant::now();
        if let Some(worker) = &self.worker {
            let shared = &worker.shared;
            let mut state = lock(&shared.state);
            while state.job.is_some() || state.building {
                state = shared
                    .idle
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        }
        self.rasters.wait();
        // Queued vector tile fetches too, so a settled scene (and a test)
        // is deterministic; canvas frames never wait for them.
        self.tiles.wait();
        if let Some(terrain) = &self.terrain {
            terrain.wait();
        }
        self.collect();
        start.elapsed()
    }

    /// A cache whose tile fetches run on `tiles` (a test pool and clock).
    #[cfg(test)]
    fn with_tile_loader(tiles: TileLoader) -> Self {
        let mut cache = Self::new();
        cache.tiles = tiles;
        cache
    }

    /// [`wait`](Self::wait) for the render thread only, not for tile
    /// fetches: a test holding a tile proves the scene lands without it.
    #[cfg(test)]
    fn wait_for_render_thread(&mut self) {
        if let Some(worker) = &self.worker {
            let shared = &worker.shared;
            let mut state = lock(&shared.state);
            while state.job.is_some() || state.building {
                state = shared
                    .idle
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        }
        self.collect();
    }

    /// Start the render thread on `db`, or restart it when `db` is another
    /// database than the one it reads (the scene is then rebuilt).
    fn ensure_worker(&mut self, db: Option<&Database>) -> Result<(), RenderError> {
        let id = db.map(Database::id);
        if self.worker.as_ref().is_some_and(|w| w.database == id) {
            return Ok(());
        }
        if self.worker.is_some() {
            self.data_version = next_data_version();
        }
        self.worker = None;
        self.requested = None;
        self.failed = None;
        // Another database cancels the tile requests in flight and drops the
        // queue before the new render thread asks for any (#272).
        self.tiles
            .set_database(db.map(Database::try_clone).transpose()?);
        self.worker = Some(Worker::start(
            db.map(Database::try_clone).transpose()?,
            self.observer.clone(),
            self.builds.clone(),
            self.rasters.clone(),
            self.tiles.clone(),
        )?);
        Ok(())
    }

    /// Ask the render thread for the scene of `viewport`, unless that is
    /// the newest scene asked for already.
    fn request(&mut self, project: &Project, viewport: Viewport, grid: TerrainOutputGrid) {
        let dv = self.data_version;
        let rv = self.rasters.version();
        let lv = self.tiles.version();
        let tv = self.terrain.as_ref().map_or(0, |s| s.version());
        let tc = self.terrain.as_ref().map_or(0, |s| s.compatibility());
        if self
            .requested
            .as_ref()
            .is_some_and(|k| k.is(project, &viewport, dv, rv, tv, tc, &grid, lv))
        {
            return;
        }
        let Some(worker) = &self.worker else { return };
        self.generation += 1;
        let key = Key {
            project: project.clone(),
            viewport,
            data_version: dv,
            raster_version: rv,
            terrain_version: tv,
            terrain_compatibility: tc,
            terrain_grid: grid,
            tile_version: lv,
        };
        self.requested = Some(key.clone());
        let mut state = lock(&worker.shared.state);
        // A request still waiting is superseded.
        state.job = Some(Job {
            generation: self.generation,
            key,
            assets: self.assets.clone(),
            package_dir: self.package_dir.clone(),
            terrain: self.terrain.clone(),
            terrain_database_version: self.terrain_database_version,
        });
        worker.shared.wake.notify_all();
    }

    /// The frame draws the scene on screen without asking for another: a
    /// request still pending is not wanted any more. It is dropped if the
    /// render thread has not started it, and is late when it lands if it
    /// has, so it never replaces the scene this frame chose.
    fn withdraw(&mut self) {
        let pending = self.requested.is_some()
            && self
                .current
                .as_ref()
                .is_some_and(|e| e.generation < self.generation);
        if !pending {
            return;
        }
        self.requested = None;
        self.generation += 1;
        if let Some(worker) = &self.worker {
            lock(&worker.shared.state).job = None;
        }
    }

    /// Take the render thread's newest scene, if it is newer than the one
    /// drawn and still wanted: one that is late (older than the newest
    /// request, or withdrawn) only when it shows the newest request's map
    /// ([`Key::same_map`]), and none that is the scene drawn already.
    fn collect(&mut self) {
        let Some(worker) = &self.worker else { return };
        let Some(built) = lock(&worker.shared.state).done.take() else {
            return;
        };
        if self
            .current
            .as_ref()
            .is_some_and(|e| e.generation >= built.generation || e.key == built.key)
        {
            return;
        }
        let late = built.generation < self.generation;
        if late
            && !(built.result.is_ok()
                && self
                    .requested
                    .as_ref()
                    .is_some_and(|newest| newest.same_map(&built.key)))
        {
            return;
        }
        match built.result {
            Ok((list, layers, incomplete)) => {
                self.current = Some(Entry {
                    generation: built.generation,
                    key: built.key,
                    list,
                    incomplete,
                    pictures: PictureKeys {
                        scene: SCENES.fetch_add(1, Ordering::Relaxed) + 1,
                        layers,
                    },
                });
            }
            Err(error) => self.failed = Some((built.key, error)),
        }
    }
}

/// The render thread: waits for a [`Job`], builds it, publishes the
/// result as `done` and calls the observer.
struct Worker {
    shared: Arc<Shared>,
    /// [`Database::id`] of the database it reads.
    database: Option<u64>,
}

struct Shared {
    state: Mutex<State>,
    /// A job arrived, or the worker should stop.
    wake: Condvar,
    /// A build finished.
    idle: Condvar,
    observer: Mutex<Option<SceneObserver>>,
}

#[derive(Default)]
struct State {
    /// The newest request not started yet.
    job: Option<Job>,
    building: bool,
    /// The newest scene built and not collected yet.
    done: Option<Built>,
    stop: bool,
}

struct Job {
    generation: u64,
    key: Key,
    /// What SVG markers draw; a change of it changes the key's data
    /// version.
    assets: Assets,
    package_dir: Option<PathBuf>,
    terrain: Option<Arc<dyn TerrainSceneSource>>,
    terrain_database_version: Option<TerrainDatabaseVersion>,
}

struct Built {
    generation: u64,
    key: Key,
    /// The scene, with the hash of each layer group's fragment key.
    result: Result<(DisplayList, HashMap<String, u64>, bool), String>,
}

impl Worker {
    fn start(
        db: Option<Database>,
        observer: Option<SceneObserver>,
        builds: Arc<Counters>,
        rasters: RasterLoader,
        tiles: TileLoader,
    ) -> Result<Worker, RenderError> {
        let database = db.as_ref().map(Database::id);
        register_exit_hook();
        let shared = Arc::new(Shared {
            state: Mutex::new(State::default()),
            wake: Condvar::new(),
            idle: Condvar::new(),
            observer: Mutex::new(observer),
        });
        let thread_shared = shared.clone();
        std::thread::Builder::new()
            .name("carto-scene".into())
            .spawn(move || run(&thread_shared, db, &builds, rasters, tiles))
            .map_err(|e| RenderError::Build(format!("could not start the render thread: {e}")))?;
        Ok(Worker { shared, database })
    }
}

impl Drop for Worker {
    /// Stop the thread once its current build (if any) is done. It is not
    /// joined: the frame that replaced the database should not wait for it.
    fn drop(&mut self) {
        lock(&self.shared.state).stop = true;
        self.shared.wake.notify_all();
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Scene builds running in this process, and whether it is exiting.
///
/// Render threads are not joined, so one can still be querying when the
/// process exits. `exit` then tears down C and C++ state that the query
/// uses (the allocator libarrow, through GDAL, installs; DuckDB's statics),
/// and the process crashes on its way out. An `atexit` hook, registered when
/// the first render thread starts and so run before those teardowns, stops
/// new builds and waits for the running ones.
struct Running {
    builds: usize,
    exiting: bool,
}

static RUNNING: Mutex<Running> = Mutex::new(Running {
    builds: 0,
    exiting: false,
});
static BUILD_ENDED: Condvar = Condvar::new();
static EXIT_HOOK: std::sync::Once = std::sync::Once::new();

/// Longest the exit hook waits for running builds.
const EXIT_WAIT: Duration = Duration::from_secs(5);

unsafe extern "C" {
    fn atexit(callback: extern "C" fn()) -> std::ffi::c_int;
}

pub(crate) fn register_exit_hook() {
    EXIT_HOOK.call_once(|| {
        // SAFETY: registers a plain function; it only locks and waits.
        unsafe { atexit(wait_for_builds_at_exit) };
    });
}

extern "C" fn wait_for_builds_at_exit() {
    let deadline = Instant::now() + EXIT_WAIT;
    lock(&RUNNING).exiting = true;
    // A tile worker counts as a running build while it fetches and stores
    // (`crate::tile_loader`): stop its request at once, so the hook does
    // not wait out a slow tile host, and the worker, seeing `exiting`,
    // stores nothing.
    crate::tile_loader::cancel_all_at_exit();
    let mut running = lock(&RUNNING);
    while running.builds > 0 {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        running = BUILD_ENDED
            .wait_timeout(running, left)
            .unwrap_or_else(PoisonError::into_inner)
            .0;
    }
}

/// Counts a build as running while it lives; `None` once the process is
/// exiting.
pub(crate) struct BuildGuard;

impl BuildGuard {
    pub(crate) fn begin() -> Option<BuildGuard> {
        let mut running = lock(&RUNNING);
        if running.exiting {
            return None;
        }
        running.builds += 1;
        Some(BuildGuard)
    }
}

impl Drop for BuildGuard {
    fn drop(&mut self) {
        lock(&RUNNING).builds -= 1;
        BUILD_ENDED.notify_all();
    }
}

/// Whether the process is exiting (the exit hook ran).
pub(crate) fn exiting() -> bool {
    lock(&RUNNING).exiting
}

fn run(
    shared: &Shared,
    db: Option<Database>,
    builds: &Counters,
    rasters: RasterLoader,
    tiles: TileLoader,
) {
    let connections = Arc::new(Connections::optional(db));
    let mut layers = LayerCache {
        rasters,
        tiles,
        ..LayerCache::default()
    };
    loop {
        let (job, _running) = {
            let mut state = lock(&shared.state);
            loop {
                if state.stop {
                    return;
                }
                if state.job.is_some() {
                    let Some(running) = BuildGuard::begin() else {
                        return;
                    };
                    state.building = true;
                    break (state.job.take().expect("checked"), running);
                }
                state = shared
                    .wake
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        };
        let Key {
            project,
            viewport,
            data_version,
            ..
        } = &job.key;
        let result = catch_unwind(AssertUnwindSafe(|| {
            layers.build_with_terrain(
                &connections,
                project,
                viewport,
                *data_version,
                &job.assets,
                &builds.layers,
                job.package_dir.as_deref(),
                job.terrain.as_ref(),
                job.key.terrain_grid,
                job.terrain_database_version,
            )
        }))
        .unwrap_or_else(|_| Err(RenderError::Build("building the scene panicked".into())))
        .map_err(|e| e.to_string());
        builds.scenes.fetch_add(1, Ordering::Relaxed);
        lock(&shared.state).done = Some(Built {
            generation: job.generation,
            key: job.key,
            result,
        });
        // Still building until the observer has heard of it, so that
        // `SceneCache::wait` returns after it.
        let observer = lock(&shared.observer).clone();
        if let Some(observer) = observer {
            let _ = catch_unwind(AssertUnwindSafe(|| observer()));
        }
        lock(&shared.state).building = false;
        shared.idle.notify_all();
    }
}

/// Connections to the project database for the layers built in parallel:
/// one per layer being built, made as needed and kept.
struct Connections {
    base: Option<Mutex<Database>>,
    free: Mutex<Vec<Database>>,
}

impl Connections {
    #[cfg(test)]
    fn new(db: Database) -> Self {
        Self::optional(Some(db))
    }

    fn optional(db: Option<Database>) -> Self {
        Connections {
            base: db.map(Mutex::new),
            free: Mutex::new(Vec::new()),
        }
    }

    fn terrain_factory(
        self: &Arc<Self>,
        version: Option<TerrainDatabaseVersion>,
    ) -> Option<TerrainDatabaseFactory> {
        self.base.as_ref()?;
        let connections = self.clone();
        Some(TerrainDatabaseFactory::new(
            version,
            Arc::new(move || {
                let base = connections.base.as_ref().expect("retained database");
                Ok(lock(base).try_clone()?)
            }),
        ))
    }

    fn with<T>(
        &self,
        f: impl FnOnce(&Database) -> Result<T, RenderError>,
    ) -> Result<T, RenderError> {
        if exiting() {
            return Err(RenderError::Build("the process is exiting".into()));
        }
        let free = lock(&self.free).pop();
        let db = match free {
            Some(db) => db,
            None => lock(self.base.as_ref().ok_or_else(|| {
                RenderError::Build("this vector layer requires a project database".into())
            })?)
            .try_clone()?,
        };
        let out = f(&db);
        lock(&self.free).push(db);
        out
    }
}

/// What a layer's [`Fragment`] depends on, beyond the database.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct FragmentKey {
    layer: LayerId,
    /// The layer's name (in its warnings), source and style, as JSON.
    content: String,
    crs: String,
    /// The viewport's extent (as bits) and size.
    extent: [u64; 4],
    size: (u32, u32),
    /// Unique in the process ([`next_data_version`]), so the hash of a key
    /// names a layer picture of this cache's data only.
    data_version: u64,
    raster_version: u64,
    terrain_version: u64,
    terrain_grid: Option<[u64; 12]>,
    /// The layer's tile version (#272) for a vector tile layer, 0 otherwise.
    tile_version: u64,
}

impl FragmentKey {
    fn new(layer: &Layer, project: &Project, vp: &Viewport, data_version: u64) -> Self {
        // The layer-wide feature overrides (#876) draw in the map view; a
        // frame's own do not, so they are not part of the key.
        let overrides = (
            &layer.feature_overrides.key_column,
            &layer.feature_overrides.layer,
        );
        let content =
            serde_json::to_string(&(&layer.name, &layer.kind, &layer.coverage, overrides))
                .unwrap_or_default();
        let e = &vp.extent;
        FragmentKey {
            layer: layer.id,
            content,
            crs: project.crs.to_auth_string(),
            extent: [e.min_x, e.min_y, e.max_x, e.max_y].map(f64::to_bits),
            size: (vp.width_px, vp.height_px),
            data_version,
            raster_version: 0,
            terrain_version: 0,
            terrain_grid: None,
            tile_version: 0,
        }
    }
}

/// The render thread's layer fragments, with the number of the last scene
/// that used each.
#[derive(Default)]
struct LayerCache {
    fragments: HashMap<FragmentKey, (Fragment, u64)>,
    scenes: u64,
    rasters: RasterLoader,
    tiles: TileLoader,
}

impl LayerCache {
    /// Build the scene of `project` at `vp`: the fragments it lacks, in
    /// parallel and within the canvas's [`VERTEX_BUDGET`] each, then the
    /// assembly and label pass.
    #[allow(clippy::too_many_arguments)]
    #[cfg(test)]
    fn build(
        &mut self,
        connections: &Connections,
        project: &Project,
        vp: &Viewport,
        data_version: u64,
        assets: &Assets,
        layer_builds: &AtomicU64,
        package_dir: Option<&Path>,
    ) -> Result<(DisplayList, HashMap<String, u64>, bool), RenderError> {
        let grid = TerrainOutputGrid::from_viewport(vp, vp.width_px, vp.height_px, 1.)?;
        self.build_with_terrain_inner(
            connections,
            project,
            vp,
            data_version,
            assets,
            layer_builds,
            package_dir,
            None,
            grid,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn build_with_terrain(
        &mut self,
        connections: &Arc<Connections>,
        project: &Project,
        vp: &Viewport,
        data_version: u64,
        assets: &Assets,
        layer_builds: &AtomicU64,
        package_dir: Option<&Path>,
        terrain: Option<&Arc<dyn TerrainSceneSource>>,
        grid: TerrainOutputGrid,
        database_version: Option<TerrainDatabaseVersion>,
    ) -> Result<(DisplayList, HashMap<String, u64>, bool), RenderError> {
        let factory = terrain.and_then(|_| connections.terrain_factory(database_version));
        self.build_with_terrain_inner(
            connections,
            project,
            vp,
            data_version,
            assets,
            layer_builds,
            package_dir,
            terrain,
            grid,
            factory,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn build_with_terrain_inner(
        &mut self,
        connections: &Connections,
        project: &Project,
        vp: &Viewport,
        data_version: u64,
        assets: &Assets,
        layer_builds: &AtomicU64,
        package_dir: Option<&Path>,
        terrain: Option<&Arc<dyn TerrainSceneSource>>,
        grid: TerrainOutputGrid,
        database: Option<TerrainDatabaseFactory>,
    ) -> Result<(DisplayList, HashMap<String, u64>, bool), RenderError> {
        self.scenes += 1;
        let scene = self.scenes;
        let layers = drawn_layers(project, vp);
        let drawn: std::collections::HashSet<LayerId> = layers.iter().map(|l| l.id).collect();
        self.rasters.retain_requests(&drawn);
        self.tiles.retain_requests(&drawn);
        if let Some(terrain) = terrain {
            terrain.retain_visible(
                &layers
                    .iter()
                    .filter(|l| matches!(l.kind, LayerKind::Terrain { .. }))
                    .map(|l| l.id)
                    .collect(),
            );
        }
        let keys: Vec<FragmentKey> = layers
            .iter()
            .map(|l| {
                let mut key = FragmentKey::new(l, project, vp, data_version);
                if matches!(l.kind, LayerKind::Raster { .. }) {
                    key.raster_version = self.rasters.layer_version(l.id);
                } else if is_tile_layer(l) {
                    key.tile_version = self.tiles.layer_version(l.id);
                } else if matches!(l.kind, LayerKind::Terrain { .. }) {
                    // Session proves selected mask/source dependencies. A global
                    // vector edit alone is not a terrain numeric dependency.
                    key.data_version = 0;
                    key.terrain_version = terrain.map_or(0, |s| s.layer_version(l.id));
                    key.terrain_grid = Some(grid.key());
                }
                key
            })
            .collect();
        let mut missing = Vec::new();
        for (i, key) in keys.iter().enumerate() {
            match self.fragments.get_mut(key) {
                Some((fragment, used)) if !fragment.pending => *used = scene,
                // A queued request may have been withdrawn while the layer
                // was hidden. Ask again instead of retaining an empty pending
                // fragment forever when it returns at the same viewport.
                _ => missing.push(i),
            }
        }
        layer_builds.fetch_add(missing.len() as u64, Ordering::Relaxed);
        let built: Vec<Result<Fragment, RenderError>> = missing
            .par_iter()
            .map(|&i| {
                if matches!(layers[i].kind, LayerKind::Raster { .. }) {
                    Ok(self
                        .rasters
                        .request(project, layers[i], vp, data_version, package_dir))
                } else if matches!(layers[i].kind, LayerKind::Terrain { .. }) {
                    let reply = terrain
                        .map(|source| source.request(project, layers[i], grid, database.clone()));
                    Ok(match reply {
                        Some(reply) => Fragment {
                            items: reply
                                .image
                                .into_iter()
                                .map(carto_core::display_list::Item::Image)
                                .collect(),
                            warnings: reply.warnings,
                            pending: reply.pending,
                            ..Fragment::default()
                        },
                        None => Fragment {
                            warnings: vec![format!(
                                "layer “{}” has no prepared terrain scene source",
                                layers[i].name
                            )],
                            ..Fragment::default()
                        },
                    })
                } else if is_tile_layer(layers[i]) {
                    // Draws the cached tiles; the missing ones are fetched in
                    // the background and the layer is pending meanwhile.
                    connections.with(|db| {
                        build_fragment_tiles(
                            db,
                            project,
                            layers[i],
                            vp,
                            VERTEX_BUDGET,
                            assets,
                            package_dir,
                            &self.tiles,
                        )
                    })
                } else {
                    connections.with(|db| {
                        build_fragment(
                            db,
                            project,
                            layers[i],
                            vp,
                            VERTEX_BUDGET,
                            assets,
                            package_dir,
                        )
                    })
                }
            })
            .collect();
        // Keep what was built; fail with the first error in drawing order.
        let mut error = None;
        for (i, result) in missing.into_iter().zip(built) {
            match result {
                Ok(fragment) => {
                    self.fragments.insert(keys[i].clone(), (fragment, scene));
                }
                Err(e) => {
                    error.get_or_insert(e);
                }
            }
        }
        // Keep what this scene and the one before used, whether or not it
        // failed: while one layer keeps failing (a table that is gone),
        // every pan would otherwise leave the other layers' fragments of
        // its view behind.
        self.fragments.retain(|_, (_, used)| *used + 1 >= scene);
        if let Some(e) = error {
            return Err(e);
        }
        let by_layer: HashMap<LayerId, &FragmentKey> =
            layers.iter().map(|l| l.id).zip(&keys).collect();
        let fragments = &self.fragments;
        let list = assemble(project, vp, true, None, Vec::new(), &mut |layer| {
            let (fragment, _) = fragments.get(by_layer.get(&layer.id)?)?;
            Some(fragment.clone())
        });
        let hashes = layers
            .iter()
            .zip(&keys)
            .map(|(l, k)| {
                let mut h = std::collections::hash_map::DefaultHasher::new();
                k.hash(&mut h);
                if matches!(l.kind, LayerKind::Terrain { .. }) {
                    // request() may collect a new image after the key sampled
                    // layer_version. Native Pictures must name the actual
                    // immutable fragment, not that earlier controller state.
                    // The image identity is process-unique across same-UUID
                    // document copies and survives every retained native owner.
                    let (fragment, _) = fragments.get(k).expect("built terrain fragment");
                    fragment.items.len().hash(&mut h);
                    for item in &fragment.items {
                        if let carto_core::display_list::Item::Image(image) = item {
                            image.rgba.cache_identity().hash(&mut h);
                            image.width.hash(&mut h);
                            image.height.hash(&mut h);
                            image.dest.map(f32::to_bits).hash(&mut h);
                        }
                    }
                }
                (l.id.to_string(), h.finish())
            })
            .collect();
        let incomplete = by_layer
            .values()
            .any(|key| fragments.get(*key).is_some_and(|(f, _)| f.pending));
        Ok((list, hashes, incomplete))
    }
}

#[cfg(test)]
mod tests {
    use super::FrameKind::{Live, Settled};
    use super::*;
    use crate::scene::build_scene;
    use crate::tile_loader::{TILE_WORKERS, TILE_WORKERS_PER_SOURCE};
    use carto_core::{Bbox, VectorStyle};
    use std::collections::HashSet;

    #[test]
    fn invalid_fitting_cannot_start_a_scene_worker_or_publish_a_request() {
        let mut cache = SceneCache::new();
        let project = Project::new("Finite canvas");
        let viewport = Viewport::fit(Bbox::new(0.0, 0.0, 1.0, 1e308), 2, 1);
        assert!(!viewport.extent.is_valid());
        let error = match cache.frame_with_optional_database(None, &project, viewport, Settled) {
            Err(error) => error,
            Ok(_) => panic!("invalid aspect fit must fail before scene preparation"),
        };
        assert!(matches!(error, RenderError::Build(message) if message.contains("finite")));
        assert!(cache.worker.is_none() && cache.requested.is_none() && cache.current.is_none());
        assert_eq!(cache.builds.scenes.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn anchor_hits_wait_for_the_actual_canvas_revision() {
        let mut cache = SceneCache::new();
        let mut project = Project::new("Stable map");
        let viewport = vp(Bbox::new(0., 0., 10., 10.));
        assert!(
            cache
                .displayed_vectors(&project, &viewport)
                .unwrap()
                .is_none()
        ); // headless
        cache
            .settled_scene_with_optional_database(None, &project, viewport)
            .unwrap();
        assert!(
            cache
                .displayed_vectors(&project, &viewport)
                .unwrap()
                .is_some()
        );
        project.name = "New map".into();
        assert!(cache.displayed_vectors(&project, &viewport).is_err());
        cache
            .settled_scene_with_optional_database(None, &project, viewport)
            .unwrap();
        assert!(
            cache
                .displayed_vectors(&project, &viewport)
                .unwrap()
                .is_some()
        );
    }

    fn vp(extent: Bbox) -> Viewport {
        Viewport::fit(extent, 400, 200)
    }

    /// A frame for `viewport` once the render thread has built its scene:
    /// the first asks for it (stale), the second draws it.
    fn settle(cache: &mut SceneCache, db: &Database, project: &Project, viewport: Viewport) {
        cache.settled_scene(db, project, viewport).unwrap();
        let f = cache.frame(db, project, viewport, Settled).unwrap();
        assert!(!f.stale);
        assert_eq!(f.transform, ViewTransform::IDENTITY);
    }

    /// The longest a test waits for the render or raster thread: a hang
    /// guard, never the property under test (#567).
    const HANG_GUARD: Duration = Duration::from_secs(60);

    /// 100 times a measured build of the same scene, or [`HANG_GUARD`] when
    /// that is longer. The floor stays: a tick measured in a quiet moment
    /// cannot see load that arrives afterwards; the multiple only matters
    /// on an already loaded machine, where a 0.6 s tick already raises the
    /// ceiling.
    fn build_bound(tick: Duration) -> Duration {
        (tick * 100).max(HANG_GUARD)
    }

    /// How long a fresh cache takes to settle `viewport` here and now,
    /// through the same path the bound covers: the render thread's spawn,
    /// its database clones, the parallel layer builds and the observer. The
    /// probe has its own worker, raster loader and build counters
    /// (`caches_never_share_layer_pictures`), so it leaves the cache under
    /// test untouched.
    fn measured_build(db: &Database, project: &Project, viewport: Viewport) -> Duration {
        let mut probe = SceneCache::new();
        let start = Instant::now();
        probe.settled_scene(db, project, viewport).unwrap();
        start.elapsed()
    }

    #[test]
    fn raster_only_group_renders_without_a_database_and_applies_opacity_once() {
        use carto_core::display_list::{ImageItem, Item};
        let mut raster = Layer::raster(
            "image",
            carto_core::RasterSource::File {
                path: "unused.tif".into(),
                managed: None,
            },
            carto_core::RasterStyle::default(),
        );
        raster.opacity = 0.5;
        let mut group = Layer::group("group", vec![raster]);
        group.opacity = 0.25;
        let mut project = Project::new("no database");
        project.layers.push(group);
        let mut cache = SceneCache::new();
        cache.rasters = RasterLoader::with_test_reader(|_| Fragment {
            items: vec![Item::Image(ImageItem {
                width: 1,
                height: 1,
                rgba: vec![200, 100, 50, 128].into(),
                dest: [0., 0., 400., 200.],
            })],
            ..Fragment::default()
        });
        let frame = cache
            .settled_scene_with_optional_database(None, &project, vp(Bbox::new(0., 0., 100., 50.)))
            .unwrap();
        assert!(!frame.stale);
        assert!(frame.list.warnings.is_empty());
        let Item::Group(group) = &frame.list.root.items[0] else {
            panic!("group missing")
        };
        let Item::Group(layer) = &group.items[0] else {
            panic!("layer missing")
        };
        let Item::Image(image) = &layer.items[0] else {
            panic!("image missing")
        };
        assert_eq!(group.opacity, 0.25);
        assert_eq!(layer.opacity, 0.5);
        assert_eq!(image.rgba.as_ref(), &[200, 100, 50, 128]);
    }

    #[test]
    fn optional_database_transitions_rebuild_and_missing_vector_is_explained() {
        let mut cache = SceneCache::new();
        let mut project = Project::new("optional database");
        let view = vp(Bbox::new(0., 0., 100., 50.));
        let db = Database::open_in_memory().unwrap();
        let other = Database::open_in_memory().unwrap();
        for (index, database) in [None, Some(&db), Some(&other), None]
            .into_iter()
            .enumerate()
        {
            let frame = cache
                .settled_scene_with_optional_database(database, &project, view)
                .unwrap();
            assert!(!frame.stale);
            assert!(frame.list.root.items.is_empty());
            assert_eq!(cache.builds(), index as u64 + 1);
        }
        project.layers.push(Layer::vector(
            "vector",
            carto_core::VectorSource::Table {
                table: "shapes".into(),
                geometry_column: "geom".into(),
                crs: carto_core::Crs::WGS84,
                derived: None,
            },
            VectorStyle::default_polygon(),
        ));
        let error = cache
            .settled_scene_with_optional_database(None, &project, view)
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("vector layer requires a project database")
        );
    }

    #[test]
    fn showing_a_layer_again_resumes_its_queued_raster_read() {
        use std::sync::mpsc;
        let db = Database::open_in_memory().unwrap();
        let connections = Connections::new(db);
        let mut project = Project::new("pending");
        let raster = Layer::raster(
            "remote",
            carto_core::RasterSource::File {
                path: "cog.tif".into(),
                managed: None,
            },
            carto_core::RasterStyle::default(),
        );
        project.layers.push(raster);
        let calls = Arc::new(AtomicU64::new(0));
        let counter = calls.clone();
        let (release, blocked) = mpsc::channel();
        let blocked = Mutex::new(blocked);
        let (started_tx, started) = mpsc::channel();
        let loader = RasterLoader::with_test_reader(move |_| {
            if counter.fetch_add(1, Ordering::Relaxed) == 0 {
                started_tx.send(()).unwrap();
                let _ = lock(&blocked).recv();
            }
            Fragment::default()
        });
        let view = vp(Bbox::new(0.0, 0.0, 10.0, 10.0));
        let blocker = Layer::raster(
            "blocker",
            carto_core::RasterSource::File {
                path: "other.tif".into(),
                managed: None,
            },
            carto_core::RasterStyle::default(),
        );
        loader.request(&project, &blocker, &view, 1, None);
        started.recv_timeout(HANG_GUARD).unwrap();
        let mut layers = LayerCache {
            rasters: loader.clone(),
            ..LayerCache::default()
        };
        let built = AtomicU64::new(0);
        assert!(
            layers
                .build(
                    &connections,
                    &project,
                    &view,
                    1,
                    &Assets::new(),
                    &built,
                    None
                )
                .unwrap()
                .2
        );
        project.layers[0].visible = false;
        assert!(
            !layers
                .build(
                    &connections,
                    &project,
                    &view,
                    1,
                    &Assets::new(),
                    &built,
                    None
                )
                .unwrap()
                .2
        );
        project.layers[0].visible = true;
        assert!(
            layers
                .build(
                    &connections,
                    &project,
                    &view,
                    1,
                    &Assets::new(),
                    &built,
                    None
                )
                .unwrap()
                .2
        );
        release.send(()).unwrap();
        loader.wait();
        assert_eq!(
            calls.load(Ordering::Relaxed),
            2,
            "the shown layer's pending read was restored"
        );
        assert!(
            !layers
                .build(
                    &connections,
                    &project,
                    &view,
                    1,
                    &Assets::new(),
                    &built,
                    None
                )
                .unwrap()
                .2
        );
    }

    #[test]
    fn a_slow_raster_does_not_delay_vectors_or_warn_while_pending() {
        use carto_core::display_list::{ImageItem, Item};
        use std::sync::atomic::AtomicBool;
        use std::sync::mpsc;
        let Some((db, mut project, _tmp)) = three_layers() else {
            return;
        };
        let [x0, y0] = mercator(-2.0, -2.0);
        let [x1, y1] = mercator(32.0, 32.0);
        let view = vp(Bbox::new(x0, y0, x1, y1));
        // Measured before the raster joins, so the probe builds only the
        // three vectors and the cache under test still builds them itself.
        let tick = measured_build(&db, &project, view);
        let bound = build_bound(tick);
        eprintln!("measured scene build {tick:?}, hang bound {bound:?}");
        project.layers.push(Layer::raster(
            "slow",
            carto_core::RasterSource::File {
                path: "slow.tif".into(),
                managed: None,
            },
            carto_core::RasterStyle::default(),
        ));
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let blocked = gate.clone();
        let parked = Arc::new(AtomicBool::new(false));
        let reading = parked.clone();
        let (started_tx, started) = mpsc::channel();
        let mut cache = SceneCache::new();
        cache.rasters = RasterLoader::with_test_reader(move |_| {
            let (ready, wake) = &*blocked;
            let mut ready = lock(ready);
            reading.store(true, Ordering::SeqCst);
            started_tx.send(()).unwrap();
            while !*ready {
                ready = wake.wait(ready).unwrap();
            }
            reading.store(false, Ordering::SeqCst);
            Fragment {
                items: vec![Item::Image(ImageItem {
                    width: 1,
                    height: 1,
                    rgba: Arc::new(vec![0, 0, 255, 255]).into(),
                    dest: [0.0, 0.0, 400.0, 200.0],
                })],
                ..Fragment::default()
            }
        });
        // Release even when an assertion fails, so the test cannot strand a
        // worker holding GDAL's shutdown guard.
        struct Release(Arc<(Mutex<bool>, Condvar)>);
        impl Drop for Release {
            fn drop(&mut self) {
                *lock(&self.0.0) = true;
                self.0.1.notify_all();
            }
        }
        let release = Release(gate);
        let (changed_tx, changed) = mpsc::channel();
        cache.set_observer(Some(Arc::new(move || {
            let _ = changed_tx.send(());
        })));
        assert!(cache.frame(&db, &project, view, Settled).unwrap().stale);
        // The assertions below prove ordering: the vectors are drawn, with no
        // image and no warning, while the raster read is still parked. The
        // bound only stops a broken build from hanging the suite; under load
        // the render thread has taken more than 5 s to start (#567).
        started.recv_timeout(bound).unwrap();
        // A scene arrives while the raster is deliberately blocked.
        changed.recv_timeout(bound).unwrap();
        assert!(
            parked.load(Ordering::SeqCst),
            "the scene was published while the raster read was still parked"
        );
        let frame = cache.frame(&db, &project, view, Settled).unwrap();
        fn counts(items: &[Item]) -> (usize, usize) {
            items
                .iter()
                .fold((0, 0), |(paths, images), item| match item {
                    Item::Group(g) => {
                        let (p, i) = counts(&g.items);
                        (paths + p, images + i)
                    }
                    Item::Path(_) => (paths + 1, images),
                    Item::Image(_) => (paths, images + 1),
                    _ => (paths, images),
                })
        }
        assert!(frame.stale, "a pending raster keeps the scene incomplete");
        assert!(frame.list.warnings.is_empty(), "{:?}", frame.list.warnings);
        assert!(counts(&frame.list.root.items).0 > 0, "vectors already draw");
        assert_eq!(counts(&frame.list.root.items).1, 0);
        drop(release);
        changed.recv_timeout(bound).unwrap();
        let frame = cache.settled_scene(&db, &project, view).unwrap();
        assert!(!frame.stale);
        assert_eq!(counts(&frame.list.root.items).1, 1);
        assert!(frame.list.warnings.is_empty());
        assert_eq!(
            cache.layer_builds(),
            5,
            "three vectors build once, raster twice"
        );
    }

    #[test]
    fn a_pending_raster_keeps_its_old_window_while_vectors_advance() {
        use carto_core::display_list::{ImageItem, Item};
        use std::sync::mpsc;
        let Some((db, mut project, _tmp)) = three_layers() else {
            return;
        };
        let old_view = vp(Bbox::new(0.0, 0.0, 4_000_000.0, 2_000_000.0));
        let new_view = vp(Bbox::new(200_000.0, 100_000.0, 4_200_000.0, 2_100_000.0));
        let expected_vectors = build_scene(&db, &project, &new_view).unwrap();
        let old_vectors = build_scene(&db, &project, &old_view).unwrap();
        assert_ne!(
            expected_vectors, old_vectors,
            "the pan changes vector geometry"
        );
        project.layers.push(Layer::raster(
            "slow",
            carto_core::RasterSource::File {
                path: "slow.tif".into(),
                managed: None,
            },
            carto_core::RasterStyle::default(),
        ));
        let (release, blocked) = mpsc::channel();
        let blocked = Mutex::new(blocked);
        let (started_tx, started) = mpsc::channel();
        let reads = AtomicU64::new(0);
        let mut cache = SceneCache::new();
        cache.rasters = RasterLoader::with_test_reader(move |_| {
            let later = reads.fetch_add(1, Ordering::Relaxed) > 0;
            if later {
                started_tx.send(()).unwrap();
                // A failed assertion drops release and cannot strand a worker.
                let _ = lock(&blocked).recv();
            }
            Fragment {
                items: vec![Item::Image(ImageItem {
                    width: 1,
                    height: 1,
                    rgba: Arc::new(if later {
                        vec![0, 255, 0, 255]
                    } else {
                        vec![0, 0, 255, 255]
                    })
                    .into(),
                    dest: [0.0, 0.0, 400.0, 200.0],
                })],
                ..Fragment::default()
            }
        });
        let start = Instant::now();
        cache.settled_scene(&db, &project, old_view).unwrap();
        let tick = start.elapsed();
        // A hang guard only: the assertions below prove the order of events.
        let bound = build_bound(tick);
        eprintln!("measured scene build {tick:?}, hang bound {bound:?}");
        let raster_id = project.layers.last().unwrap().id.to_string();
        // Opacity is current scene state, not baked into the fallback image.
        project.layers.last_mut().unwrap().opacity = 0.4;
        let (changed_tx, changed) = mpsc::channel();
        cache.set_observer(Some(Arc::new(move || {
            let _ = changed_tx.send(());
        })));
        cache.frame(&db, &project, new_view, Settled).unwrap();
        started.recv_timeout(bound).unwrap();
        changed.recv_timeout(bound).unwrap();
        let frame = cache.frame(&db, &project, new_view, Settled).unwrap();
        assert!(frame.stale);
        assert_eq!(frame.transform, ViewTransform::IDENTITY);
        assert!(frame.list.warnings.is_empty());
        let is_raster =
            |item: &&Item| matches!(item, Item::Group(g) if g.id.as_deref() == Some(&raster_id));
        let vectors: Vec<_> = frame
            .list
            .root
            .items
            .iter()
            .filter(|i| !is_raster(i))
            .cloned()
            .collect();
        assert_eq!(vectors, expected_vectors.root.items);
        let Item::Group(raster) = frame.list.root.items.iter().find(is_raster).unwrap() else {
            unreachable!()
        };
        assert_eq!(raster.opacity, 0.4);
        let Item::Image(image) = &raster.items[0] else {
            panic!("previous raster image")
        };
        assert_eq!(image.dest, [-20.0, 10.0, 400.0, 200.0]);
        assert_eq!(*image.rgba, [0, 0, 255, 255]);

        release.send(()).unwrap();
        let frame = cache.settled_scene(&db, &project, new_view).unwrap();
        assert!(!frame.stale);
        let Item::Group(raster) = frame.list.root.items.iter().find(is_raster).unwrap() else {
            unreachable!()
        };
        let Item::Image(image) = &raster.items[0] else {
            panic!("new raster image")
        };
        assert_eq!(image.dest, [0.0, 0.0, 400.0, 200.0]);
        assert_eq!(*image.rgba, [0, 255, 0, 255]);
    }

    #[test]
    fn frames_never_wait_for_a_build() {
        let db = Database::open_in_memory().unwrap();
        let project = Project::new("cache");
        let mut cache = SceneCache::new();
        let calls = Arc::new(AtomicU64::new(0));
        let counter = calls.clone();
        cache.set_observer(Some(Arc::new(move || {
            counter.fetch_add(1, Ordering::Relaxed);
        })));
        let start = vp(Bbox::new(0.0, 0.0, 100.0, 50.0));

        // Nothing built yet: an empty, stale frame that asks for the scene.
        let f = cache.frame(&db, &project, start, Settled).unwrap();
        assert!(f.stale && f.list.root.is_empty());
        assert!(cache.last_frame_was_stale());
        cache.wait();
        assert_eq!(cache.builds(), 1);
        assert_eq!(calls.load(Ordering::Relaxed), 1, "the observer was called");
        let f = cache.frame(&db, &project, start, Settled).unwrap();
        assert!(!f.stale);
        assert!(!cache.last_frame_was_stale());

        // A settled frame of a moved view draws the old scene moved into
        // place until the new one is built.
        let panned = vp(Bbox::new(20.0, -10.0, 120.0, 40.0));
        let f = cache.frame(&db, &project, panned, Settled).unwrap();
        assert!(f.stale);
        assert_eq!(f.transform.translate, [-80.0, -40.0]);
        // Asking again does not ask the render thread again.
        cache.frame(&db, &project, panned, Settled).unwrap();
        cache.wait();
        assert_eq!(cache.builds(), 2);
        let f = cache.frame(&db, &project, panned, Settled).unwrap();
        assert!(!f.stale);
        assert_eq!(f.transform, ViewTransform::IDENTITY);
    }

    #[test]
    fn live_pans_and_small_zooms_reuse_the_scene() {
        let db = Database::open_in_memory().unwrap();
        let project = Project::new("cache");
        let mut cache = SceneCache::new();
        let start = vp(Bbox::new(0.0, 0.0, 100.0, 50.0));
        settle(&mut cache, &db, &project, start);
        assert_eq!(cache.builds(), 1);

        let panned = vp(Bbox::new(20.0, -10.0, 120.0, 40.0));
        let f = cache.frame(&db, &project, panned, Live).unwrap();
        assert!(!f.stale, "a live pan draws the cached scene");
        assert_eq!(f.transform.scale, 1.0);
        assert_eq!(f.transform.translate, [-80.0, -40.0]);

        let zoomed = vp(Bbox::new(25.0, 12.5, 75.0, 37.5));
        let f = cache.frame(&db, &project, zoomed, Live).unwrap();
        assert_eq!(f.transform.scale, 2.0);
        cache.wait();
        assert_eq!(
            cache.builds(),
            1,
            "pan and 2× zoom are drawn from the cache"
        );

        // Beyond what the scene read (one view size around it), a live pan
        // asks for a new scene, and draws the old one meanwhile.
        let far = vp(Bbox::new(150.0, 0.0, 250.0, 50.0));
        let f = cache.frame(&db, &project, far, Live).unwrap();
        assert!(f.stale);
        assert_eq!(f.transform.translate, [-600.0, 0.0]);
        cache.wait();
        assert_eq!(cache.builds(), 2);
        assert!(!cache.frame(&db, &project, far, Live).unwrap().stale);
    }

    #[test]
    fn live_resizes_reuse_the_scene_until_the_size_settles() {
        let db = Database::open_in_memory().unwrap();
        let project = Project::new("cache");
        let mut cache = SceneCache::new();
        let extent = Bbox::new(0.0, 0.0, 100.0, 50.0);
        settle(&mut cache, &db, &project, vp(extent));

        // A wider window shows more map at the same zoom; a larger one at the
        // same aspect zooms in. Live frames draw both from the cache.
        let wider = Viewport::fit(extent, 600, 200);
        let f = cache.frame(&db, &project, wider, Live).unwrap();
        assert_eq!(f.transform.scale, 1.0);
        assert_eq!(
            f.transform.translate,
            [100.0, 0.0],
            "centred in the wider view"
        );
        let larger = Viewport::fit(extent, 600, 300);
        let f = cache.frame(&db, &project, larger, Live).unwrap();
        assert_eq!(f.transform.scale, 1.5);
        cache.wait();
        assert_eq!(cache.builds(), 1, "live resizes are drawn from the cache");

        // Beyond the drift bound a live resize asks for a scene too.
        let huge = Viewport::fit(extent, 1000, 500);
        assert!(cache.frame(&db, &project, huge, Live).unwrap().stale);
        cache.wait();
        assert_eq!(cache.builds(), 2, "a 2.5× larger view rebuilds");

        // Once the size settles, the scene is built for it exactly, once.
        settle(&mut cache, &db, &project, larger);
        assert_eq!(cache.builds(), 3, "the settled size rebuilds");
        settle(&mut cache, &db, &project, larger);
        assert_eq!(cache.builds(), 3, "and is then reused");
    }

    #[test]
    fn project_and_data_changes_and_new_databases_rebuild() {
        let db = Database::open_in_memory().unwrap();
        let mut project = Project::new("cache");
        let mut cache = SceneCache::new();
        let view = vp(Bbox::new(0.0, 0.0, 100.0, 50.0));
        settle(&mut cache, &db, &project, view);

        project.view.extent = Bbox::new(1.0, 1.0, 2.0, 2.0);
        let f = cache.frame(&db, &project, view, Live).unwrap();
        assert!(f.stale, "a project change asks for a scene, even live");
        assert_eq!(f.transform, ViewTransform::IDENTITY, "the old one drawn");
        cache.wait();
        assert_eq!(cache.builds(), 2);

        cache.invalidate();
        assert!(cache.frame(&db, &project, view, Settled).unwrap().stale);
        cache.wait();
        assert_eq!(cache.builds(), 3, "invalidate rebuilds");

        // Another database (a Save As, a new package) restarts the render
        // thread on it.
        let other = Database::open_in_memory().unwrap();
        assert!(cache.frame(&other, &project, view, Settled).unwrap().stale);
        cache.wait();
        assert_eq!(cache.builds(), 4);
        assert!(!cache.frame(&other, &project, view, Settled).unwrap().stale);
    }

    /// A render thread the test plays: requests wait as the job until the
    /// test starts them, and builds land when it finishes them, in the
    /// order it chooses. Each scene says which it is in its one warning.
    struct Manual(Arc<Shared>);

    impl Manual {
        fn install(cache: &mut SceneCache, db: &Database) -> Manual {
            let shared = Arc::new(Shared {
                state: Mutex::default(),
                wake: Condvar::new(),
                idle: Condvar::new(),
                observer: Mutex::new(None),
            });
            cache.worker = Some(Worker {
                shared: shared.clone(),
                database: Some(db.id()),
            });
            Manual(shared)
        }

        /// Take the newest request, as the render thread does when it
        /// starts a build.
        fn start(&self) -> Job {
            lock(&self.0.state).job.take().expect("a request waits")
        }

        fn waiting(&self) -> bool {
            lock(&self.0.state).job.is_some()
        }

        /// Publish `job`'s scene, named `name`.
        fn finish(&self, job: Job, name: &str) {
            let list = DisplayList {
                warnings: vec![name.to_string()],
                ..DisplayList::default()
            };
            lock(&self.0.state).done = Some(Built {
                generation: job.generation,
                key: job.key,
                result: Ok((list, HashMap::new(), false)),
            });
        }
    }

    /// The name of the scene a frame draws (or "paper"), and whether the
    /// frame is stale.
    fn drawn(frame: Result<Frame<'_>, RenderError>) -> (String, bool) {
        let f = frame.unwrap();
        let name = f.list.warnings.first().map_or("paper", String::as_str);
        (name.to_string(), f.stale)
    }

    fn named(name: &str, stale: bool) -> (String, bool) {
        (name.to_string(), stale)
    }

    /// Two requests queued, the older one finishing first: by then no frame
    /// asks for its map (an edit superseded by the next), so it never
    /// reaches the screen; the frames keep drawing the scene they had until
    /// the newest lands.
    #[test]
    fn late_builds_of_another_map_never_reach_the_screen() {
        let db = Database::open_in_memory().unwrap();
        let mut cache = SceneCache::new();
        let thread = Manual::install(&mut cache, &db);
        let view = vp(Bbox::new(0.0, 0.0, 100.0, 50.0));
        // Each name stands for any edit of the project.
        let [one, two, three] = ["one", "two", "three"].map(Project::new);

        let frame = |cache: &mut SceneCache, project: &Project, kind| {
            drawn(cache.frame(&db, project, view, kind))
        };
        assert_eq!(frame(&mut cache, &one, Settled), named("paper", true));
        thread.finish(thread.start(), "one");
        assert_eq!(frame(&mut cache, &one, Settled), named("one", false));

        // An edit asks for "two", which the render thread starts; the next
        // edit asks for "three" meanwhile.
        assert_eq!(frame(&mut cache, &two, Settled), named("one", true));
        let building = thread.start();
        assert_eq!(frame(&mut cache, &three, Settled), named("one", true));

        // "two" lands: late, and of a map no frame wants.
        thread.finish(building, "two");
        assert_eq!(frame(&mut cache, &three, Settled), named("one", true));
        assert_eq!(frame(&mut cache, &three, Live), named("one", true));
        assert!(thread.waiting(), "\"three\" is asked for, once");

        thread.finish(thread.start(), "three");
        assert_eq!(frame(&mut cache, &three, Settled), named("three", false));
        assert!(!thread.waiting());
    }

    /// A frame that draws the scene on screen without asking for another
    /// (an undo before the edit's scene is built) withdraws the request:
    /// dropped if the render thread has not started it, and never drawn if
    /// it has.
    #[test]
    fn withdrawn_requests_never_reach_the_screen() {
        let db = Database::open_in_memory().unwrap();
        let mut cache = SceneCache::new();
        let thread = Manual::install(&mut cache, &db);
        let view = vp(Bbox::new(0.0, 0.0, 100.0, 50.0));
        let [before, edited] = ["before", "edited"].map(Project::new);
        let frame = |cache: &mut SceneCache, project: &Project, kind| {
            drawn(cache.frame(&db, project, view, kind))
        };
        frame(&mut cache, &before, Settled);
        thread.finish(thread.start(), "before");

        // Edit and undo before the render thread starts: nothing to build.
        assert_eq!(frame(&mut cache, &edited, Settled), named("before", true));
        assert_eq!(frame(&mut cache, &before, Settled), named("before", false));
        assert!(!thread.waiting(), "the request was withdrawn");

        // Edit and undo while it builds: the edit lands, and is dropped.
        frame(&mut cache, &edited, Settled);
        let building = thread.start();
        assert_eq!(frame(&mut cache, &before, Live), named("before", false));
        thread.finish(building, "edited");
        assert_eq!(frame(&mut cache, &before, Settled), named("before", false));
        assert_eq!(frame(&mut cache, &before, Live), named("before", false));

        // Redo asks for it again.
        assert_eq!(frame(&mut cache, &edited, Settled), named("before", true));
        thread.finish(thread.start(), "edited again");
        assert_eq!(
            frame(&mut cache, &edited, Settled),
            named("edited again", false)
        );
    }

    /// A late build of the map the frames ask for, at another view, is a
    /// closer picture than the scene on screen, and is drawn moved into
    /// place: a pinch past the drift bound asks for a scene on every frame,
    /// and the first one built lands mid-gesture.
    #[test]
    fn late_builds_of_the_same_map_are_drawn_moved_into_place() {
        let db = Database::open_in_memory().unwrap();
        let mut cache = SceneCache::new();
        let thread = Manual::install(&mut cache, &db);
        let project = Project::new("map");
        let zoomed = |zoom: f64| {
            let (hw, hh) = (50.0 / zoom, 25.0 / zoom);
            vp(Bbox::new(50.0 - hw, 25.0 - hh, 50.0 + hw, 25.0 + hh))
        };
        let frame = |cache: &mut SceneCache, zoom: f64| {
            drawn(cache.frame(&db, &project, zoomed(zoom), Live))
        };
        cache.frame(&db, &project, zoomed(1.0), Settled).unwrap();
        thread.finish(thread.start(), "1×");

        // Within the drift bound the pinch draws the scene it has; past it,
        // every frame asks for its own.
        assert_eq!(frame(&mut cache, 1.8), named("1×", false));
        assert_eq!(frame(&mut cache, 2.2), named("1×", true));
        let building = thread.start();
        assert_eq!(frame(&mut cache, 2.6), named("1×", true));
        thread.finish(building, "2.2×");
        let f = cache.frame(&db, &project, zoomed(3.0), Live).unwrap();
        assert_eq!(f.list.warnings, ["2.2×"]);
        assert!(!f.stale, "within the drift bound of the new scene");
        assert!((f.transform.scale - 3.0 / 2.2).abs() < 1e-9, "{f:?}");
        assert!(!thread.waiting(), "the 2.6× request is not wanted any more");

        // Settled pans commit each view to the project: the scene of the
        // first is the stale picture of the second while its own is built.
        let mut first = project.clone();
        first.view.extent = Bbox::new(20.0, 0.0, 120.0, 50.0);
        let mut second = project.clone();
        second.view.extent = Bbox::new(40.0, 0.0, 140.0, 50.0);
        let (v1, v2) = (vp(first.view.extent), vp(second.view.extent));
        cache.frame(&db, &first, v1, Settled).unwrap();
        let building = thread.start();
        cache.frame(&db, &second, v2, Settled).unwrap();
        thread.finish(building, "first");
        let f = cache.frame(&db, &second, v2, Settled).unwrap();
        assert_eq!(f.list.warnings, ["first"]);
        assert!(f.stale);
        assert_eq!(f.transform, v1.transform_to(&v2));
        thread.finish(thread.start(), "second");
        assert_eq!(
            drawn(cache.frame(&db, &second, v2, Settled)),
            named("second", false)
        );
    }

    const POLYGONS: &str = r#"{"type":"FeatureCollection","features":[
      {"type":"Feature","properties":{"name":"A"},"geometry":{"type":"Polygon","coordinates":[[[0,0],[10,0],[10,10],[0,10],[0,0]]]}},
      {"type":"Feature","properties":{"name":"B"},"geometry":{"type":"Polygon","coordinates":[[[20,20],[30,20],[30,30],[20,30],[20,20]]]}}
    ]}"#;
    const LINES: &str = r#"{"type":"FeatureCollection","features":[
      {"type":"Feature","properties":{"name":"road"},"geometry":{"type":"LineString","coordinates":[[1,1],[12,9],[28,24]]}}
    ]}"#;
    const POINTS: &str = r#"{"type":"FeatureCollection","features":[
      {"type":"Feature","properties":{"name":"Alpha"},"geometry":{"type":"Point","coordinates":[5,5]}},
      {"type":"Feature","properties":{"name":"Beta"},"geometry":{"type":"Point","coordinates":[25,25]}}
    ]}"#;

    /// Polygons, a line and labelled points in Web Mercator, one group
    /// holding the line and the points.
    fn three_layers() -> Option<(Database, Project, tempfile::TempDir)> {
        let db = match Database::open_in_memory() {
            Ok(db) => db,
            Err(e) => {
                eprintln!("skipped: spatial extension unavailable ({e})");
                return None;
            }
        };
        let tmp = tempfile::tempdir().unwrap();
        let mut layers = Vec::new();
        for (name, json, style) in [
            ("polygons", POLYGONS, VectorStyle::default_polygon()),
            ("lines", LINES, VectorStyle::default_line()),
            ("points", POINTS, VectorStyle::default_point()),
        ] {
            let path = tmp.path().join(format!("{name}.geojson"));
            std::fs::write(&path, json).unwrap();
            db.import_vector(&path, name).unwrap();
            let mut style = style;
            if name == "points" {
                style = VectorStyle::from_json(
                    r##"{"rules": [{"name": "places", "symbol": {"layers": [
                      {"type": "marker", "shape": "circle", "size": 6, "fill": "#e53935"},
                      {"type": "label", "text": {"sql": "name"}, "size": 11}]}}]}"##,
                )
                .unwrap();
            }
            layers.push(carto_core::Layer::vector(
                name,
                carto_core::VectorSource::Table {
                    table: name.into(),
                    geometry_column: "geom".into(),
                    crs: carto_core::Crs::WGS84,
                    derived: None,
                },
                style,
            ));
        }
        let points = layers.pop().unwrap();
        let lines = layers.pop().unwrap();
        layers.push(carto_core::Layer::group("overlay", vec![lines, points]));
        let mut project = Project::new("three");
        project.crs = carto_core::Crs::WEB_MERCATOR;
        project.layers = layers;
        Some((db, project, tmp))
    }

    fn mercator(lon: f64, lat: f64) -> [f64; 2] {
        const R: f64 = 6_378_137.0;
        let y = (std::f64::consts::FRAC_PI_4 + lat.to_radians() / 2.0)
            .tan()
            .ln();
        [lon.to_radians() * R, y * R]
    }

    /// The render thread builds the display list `build_scene` builds, its
    /// layers in parallel; an edit of one layer's style rebuilds that layer
    /// only, and undoing it rebuilds none.
    #[test]
    fn the_render_thread_builds_what_build_scene_builds_one_layer_at_a_time() {
        let Some((db, mut project, _tmp)) = three_layers() else {
            return;
        };
        let [x0, y0] = mercator(-2.0, -2.0);
        let [x1, y1] = mercator(32.0, 32.0);
        let view = Viewport::fit(Bbox::new(x0, y0, x1, y1), 400, 300);
        let mut cache = SceneCache::new();

        let built = cache
            .settled_scene(&db, &project, view)
            .unwrap()
            .list
            .clone();
        let expected = build_scene(&db, &project, &view).unwrap();
        assert_eq!(built, expected);
        assert!(expected.root.leaf_count() > 5, "{expected:#?}");
        assert_eq!(cache.layer_builds(), 3);

        // Opacity is applied when the scene is assembled: no layer rebuilt.
        let before = project.clone();
        project.layers[0].opacity = 0.5;
        let built = cache
            .settled_scene(&db, &project, view)
            .unwrap()
            .list
            .clone();
        assert_eq!(built, build_scene(&db, &project, &view).unwrap());
        assert_eq!(cache.layer_builds(), 3, "opacity rebuilds no layer");

        // A new style rebuilds that layer; undoing it, none.
        let carto_core::LayerKind::Vector { style, .. } = &mut project.layers[0].kind else {
            unreachable!()
        };
        *style = VectorStyle::from_json(
            r##"{"rules": [{"name": "r", "symbol": {"layers": [{"type": "fill", "color": "#ff0000"}]}}]}"##,
        )
        .unwrap();
        let built = cache
            .settled_scene(&db, &project, view)
            .unwrap()
            .list
            .clone();
        assert_eq!(built, build_scene(&db, &project, &view).unwrap());
        assert_eq!(cache.layer_builds(), 4, "one layer rebuilt");
        let built = cache
            .settled_scene(&db, &before, view)
            .unwrap()
            .list
            .clone();
        assert_eq!(built, expected);
        assert_eq!(cache.layer_builds(), 4, "undo is assembled from the cache");

        // A new view rebuilds them all, and new data too.
        let moved = Viewport::fit(Bbox::new(x0, y0, x1 * 0.8, y1 * 0.8), 400, 300);
        cache.settled_scene(&db, &before, moved).unwrap();
        assert_eq!(cache.layer_builds(), 7);
        cache.invalidate();
        cache.settled_scene(&db, &before, moved).unwrap();
        assert_eq!(cache.layer_builds(), 10);
    }

    /// A failed build fails the frames that ask for that scene, once built,
    /// without asking again; another request builds again.
    #[test]
    fn failed_builds_fail_their_frames() {
        let db = Database::open_in_memory().unwrap();
        let mut project = Project::new("cache");
        project.layers.push(carto_core::Layer::vector(
            "missing",
            carto_core::VectorSource::Table {
                table: "no_such_table".into(),
                geometry_column: "geom".into(),
                crs: carto_core::Crs::WGS84,
                derived: None,
            },
            VectorStyle::default_polygon(),
        ));
        let mut cache = SceneCache::new();
        let view = vp(Bbox::new(0.0, 0.0, 100.0, 50.0));
        assert!(cache.frame(&db, &project, view, Settled).unwrap().stale);
        cache.wait();
        let err = cache.settled_scene(&db, &project, view).unwrap_err();
        assert!(matches!(err, RenderError::Build(_)), "{err:?}");
        assert!(err.to_string().contains("no_such_table"), "{err}");
        assert!(cache.frame(&db, &project, view, Settled).is_err());
        assert_eq!(cache.builds(), 1, "asked once");

        project.layers.clear();
        settle(&mut cache, &db, &project, view);
        assert_eq!(cache.builds(), 2);
    }

    /// While a layer keeps failing, the layers that build are kept for the
    /// last two scenes only, as when every build succeeds.
    #[test]
    fn failing_builds_keep_the_fragments_of_two_scenes() {
        let Some((db, mut project, _tmp)) = three_layers() else {
            return;
        };
        project.layers.push(carto_core::Layer::vector(
            "missing",
            carto_core::VectorSource::Table {
                table: "no_such_table".into(),
                geometry_column: "geom".into(),
                crs: carto_core::Crs::WGS84,
                derived: None,
            },
            VectorStyle::default_polygon(),
        ));
        let connections = Connections::new(db.try_clone().unwrap());
        let mut layers = LayerCache::default();
        let built = AtomicU64::new(0);
        let [x0, y0] = mercator(-2.0, -2.0);
        let [x1, y1] = mercator(32.0, 32.0);
        for i in 0..6 {
            // A pan: every view is new.
            let dx = i as f64 * 1e5;
            let view = Viewport::fit(Bbox::new(x0 + dx, y0, x1 + dx, y1), 400, 300);
            let err = layers.build(
                &connections,
                &project,
                &view,
                1,
                &Assets::new(),
                &built,
                None,
            );
            assert!(err.is_err());
            assert_eq!(built.load(Ordering::Relaxed), 4 * (i + 1));
            assert!(
                layers.fragments.len() <= 2 * 3,
                "{} fragments after {} scenes",
                layers.fragments.len(),
                i + 1
            );
        }
    }

    /// After a change of map CRS the old scene is in other units, so a stale
    /// frame draws paper rather than the old scene under a transform.
    #[test]
    fn stale_frames_of_another_crs_draw_paper() {
        let Some((db, mut project, _tmp)) = three_layers() else {
            return;
        };
        let [x0, y0] = mercator(-2.0, -2.0);
        let [x1, y1] = mercator(32.0, 32.0);
        let mut cache = SceneCache::new();
        settle(
            &mut cache,
            &db,
            &project,
            Viewport::fit(Bbox::new(x0, y0, x1, y1), 400, 300),
        );

        // A new view in the same CRS: the old scene, moved into place.
        let panned = Viewport::fit(Bbox::new(x0 + 1e5, y0, x1 + 1e5, y1), 400, 300);
        project.view.extent = panned.extent;
        let f = cache.frame(&db, &project, panned, Settled).unwrap();
        assert!(f.stale && !f.list.root.is_empty(), "moved into place");
        cache.wait();

        // Change Projection: the view is now in degrees.
        project.crs = carto_core::Crs::WGS84;
        let degrees = Viewport::fit(Bbox::new(-2.0, -2.0, 32.0, 32.0), 400, 300);
        project.view.extent = degrees.extent;
        let f = cache.frame(&db, &project, degrees, Settled).unwrap();
        assert!(f.stale);
        assert!(f.list.root.is_empty(), "paper, not metres drawn as degrees");
        assert!(f.pictures.is_none());
        cache.wait();
        assert!(!cache.frame(&db, &project, degrees, Settled).unwrap().stale);
    }

    /// Layer pictures are kept per thread, for every cache drawing there.
    /// Two documents with the same layer and view (a duplicated package
    /// whose table changed since) each draw their own data: their layers'
    /// picture keys differ, and so do their pictures.
    #[test]
    fn caches_never_share_layer_pictures() {
        let Some((db, project, _tmp)) = three_layers() else {
            return;
        };
        // The same tables, the polygons moved.
        let other = Database::open_in_memory().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        for (name, json) in [
            (
                "polygons",
                POLYGONS.replace("[20,", "[14,").replace("[30,", "[24,"),
            ),
            ("lines", LINES.into()),
            ("points", POINTS.into()),
        ] {
            let path = tmp.path().join(format!("{name}.geojson"));
            std::fs::write(&path, json).unwrap();
            other.import_vector(&path, name).unwrap();
        }
        let [x0, y0] = mercator(-2.0, -2.0);
        let [x1, y1] = mercator(32.0, 32.0);
        let view = Viewport::fit(Bbox::new(x0, y0, x1, y1), 400, 300);
        let (mut a, mut b) = (SceneCache::new(), SceneCache::new());
        let fa = a.settled_scene(&db, &project, view).unwrap();
        let (list_a, keys_a) = (fa.list.clone(), fa.pictures.unwrap().clone());
        let fb = b.settled_scene(&other, &project, view).unwrap();
        let (list_b, keys_b) = (fb.list.clone(), fb.pictures.unwrap().clone());
        assert_ne!(list_a, list_b);
        let polygons = project.layers[0].id.to_string();
        assert_ne!(keys_a.layers[&polygons], keys_b.layers[&polygons]);

        // Drawn on one thread, one after the other, as two windows are.
        let rgba = |picture: &skia_safe::Picture| {
            let mut surface = skia_safe::surfaces::raster_n32_premul((400, 300)).unwrap();
            surface.canvas().clear(skia_safe::Color::WHITE);
            surface.canvas().draw_picture(picture, None, None);
            let info = skia_safe::ImageInfo::new(
                (400, 300),
                skia_safe::ColorType::RGBA8888,
                skia_safe::AlphaType::Unpremul,
                None,
            );
            let mut buf = vec![0u8; 400 * 300 * 4];
            assert!(surface.read_pixels(&info, &mut buf, 400 * 4, (0, 0)));
            buf
        };
        let picture_a = crate::picture::scene_picture(&list_a, &keys_a).unwrap();
        let picture_b = crate::picture::scene_picture(&list_b, &keys_b).unwrap();
        let white = Some(carto_core::Color::WHITE);
        assert_eq!(
            rgba(&picture_a),
            crate::raster::render_rgba(&list_a, 400, 300, white).unwrap()
        );
        assert_eq!(
            rgba(&picture_b),
            crate::raster::render_rgba(&list_b, 400, 300, white).unwrap(),
            "B's picture draws B's polygons"
        );
    }

    // Vector tiles on the canvas (#272). Every delay is a gate on the
    // loopback fault server; ordering is proven with its sequencer and the
    // loader's own state, never with time.

    fn tile_resource() -> carto_testkit::catalog::server::Resource {
        carto_testkit::catalog::server::Resource::new(
            carto_data::tiles::test_tiles::mvt(),
            "\"t1\"",
            "application/x-protobuf",
        )
    }

    /// A Web Mercator map with one vector tile layer drawing the fixture
    /// tiles' `water` polygons.
    fn tile_project(template: &str, max_zoom: u8) -> (Project, LayerId) {
        let url = carto_core::TileUrl::Xyz(template.into());
        let layer = Layer::vector(
            "Water",
            carto_core::VectorSource::Tiles {
                table: url.table_name(),
                url,
                source_layer: "water".into(),
                min_zoom: 0,
                max_zoom,
                attribution: None,
            },
            VectorStyle::default_polygon(),
        );
        let id = layer.id;
        let mut project = Project::new("tiles");
        project.crs = carto_core::Crs::WEB_MERCATOR;
        project.layers.push(layer);
        (project, id)
    }

    /// The world, `px` points square: tile zoom log2(px / 512).
    fn world(px: u32) -> Viewport {
        Viewport::fit(
            carto_data::tiles::TileCoord::new(0, 0, 0).unwrap().bounds(),
            px,
            px,
        )
    }

    fn paths(items: &[carto_core::display_list::Item]) -> usize {
        use carto_core::display_list::Item;
        items
            .iter()
            .map(|item| match item {
                Item::Group(g) => paths(&g.items),
                Item::Path(_) => 1,
                _ => 0,
            })
            .sum()
    }

    fn coords(z: u8, n: u32) -> Vec<carto_data::tiles::TileCoord> {
        (0..n)
            .flat_map(|y| (0..n).map(move |x| carto_data::tiles::TileCoord { z, x, y }))
            .collect()
    }

    /// While one tile of the view is held on the server, the canvas draws
    /// the tiles already fetched: the scene lands with tile A drawn and the
    /// frame stale (B pending) before B's response ends, by the server's
    /// sequencer. Releasing B publishes the complete scene.
    #[test]
    fn a_held_vector_tile_keeps_cached_tiles_drawing_and_publishes_when_released() {
        use carto_testkit::catalog::server::{Fault, FaultServer, Gate};
        let Ok(db) = Database::open_in_memory() else {
            eprintln!("skipped: spatial extension unavailable");
            return;
        };
        let server = FaultServer::start();
        let seq = server.sequencer();
        let gate = Gate::new();
        server.script("/1/0/0.pbf", vec![Fault::Ok(tile_resource())]);
        server.script(
            "/1/1/0.pbf",
            vec![Fault::PauseBody {
                resource: tile_resource(),
                after_bytes: 0,
                gate: gate.clone(),
            }],
        );
        // /1/0/1 and /1/1/1 are not scripted: 404, genuinely empty.
        let (project, layer) = tile_project(&server.url("/{z}/{x}/{y}.pbf"), 14);
        let view = world(1024);
        let observed = Arc::new(AtomicU64::new(0));
        let count = observed.clone();
        let mut cache = SceneCache::new();
        cache.set_observer(Some(Arc::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
        })));
        let first = cache.frame(&db, &project, view, Settled).unwrap();
        assert!(first.stale && first.list.root.items.is_empty());
        assert!(cache.wait_for_tile_coverage(layer, HANG_GUARD, |c| {
            c.requested == 4 && c.cached == 3 && c.empty == 2 && c.pending == 1
        }));
        assert!(server.wait_for_requests(4, HANG_GUARD));
        // The scene of what is cached now: asked for, built, drawn.
        cache.frame(&db, &project, view, Settled).unwrap();
        cache.wait_for_render_thread();
        let frame = cache.frame(&db, &project, view, Settled).unwrap();
        let drawn = paths(&frame.list.root.items);
        assert!(frame.stale, "tile B is still pending");
        assert!(drawn > 0, "tile A draws");
        assert!(frame.list.warnings.is_empty(), "{:?}", frame.list.warnings);
        let shown = seq.mark("scene:drawn-while-held");
        assert!(
            server.requests_for("/1/1/0.pbf")[0].end_seq.is_none(),
            "B was outstanding when the scene was drawn"
        );
        assert!(
            observed.load(Ordering::SeqCst) >= 2,
            "scenes and tiles notify"
        );

        gate.release();
        let frame = cache.settled_scene(&db, &project, view).unwrap();
        assert!(!frame.stale);
        assert_eq!(paths(&frame.list.root.items), 2 * drawn, "A and B draw");
        assert!(server.wait_idle(HANG_GUARD));
        let b = &server.requests_for("/1/1/0.pbf")[0];
        assert!(b.completed && b.end_seq.unwrap() > shown);
        let coverage = cache.tile_coverage(layer).unwrap();
        assert!(coverage.complete(), "{coverage:?}");
        assert_eq!((coverage.cached, coverage.empty), (4, 2));
        assert_eq!(server.requests().len(), 4, "each tile once");
        // #273: the request's tiles, which a "view" attribute browse reads.
        let tiles = cache.tile_view(layer).unwrap();
        assert_eq!((tiles.zoom, tiles.tiles.len()), (1, 4));
        assert!(tiles.table.starts_with("__carto_tiles_"));
        assert_eq!(cache.tile_view(LayerId::new()), None);
    }

    /// A pan while 64 tiles are queued drops the old view's tiles that had
    /// not started (their requests never arrive) and keeps the ones that
    /// were being fetched: they are validated, reusable cache.
    #[test]
    fn rapid_pan_drops_queued_obsolete_tiles_but_keeps_fetched_ones() {
        use carto_testkit::catalog::server::{Fault, FaultServer, Gate};
        let Ok(db) = Database::open_in_memory() else {
            eprintln!("skipped: spatial extension unavailable");
            return;
        };
        let server = FaultServer::start();
        let gate = Gate::new();
        let old = coords(3, 8);
        for t in &old {
            server.script(
                &format!("/3/{}/{}.pbf", t.x, t.y),
                vec![Fault::PauseBody {
                    resource: tile_resource(),
                    after_bytes: 0,
                    gate: gate.clone(),
                }],
            );
        }
        let url = carto_core::TileUrl::Xyz(server.url("/{z}/{x}/{y}.pbf"));
        let table = url.table_name();
        let loader = TileLoader::for_test(TILE_WORKERS, Instant::now);
        loader.set_database(Some(db.try_clone().unwrap()));
        let layer = LayerId::new();
        let c = loader.request(&db, layer, &table, &url, &old).unwrap();
        assert_eq!((c.requested, c.cached, c.pending), (64, 0, 64));
        assert!(server.wait_for_requests(TILE_WORKERS_PER_SOURCE, HANG_GUARD));
        // Pan: the new view's tiles (404, empty) replace the old request.
        let new = coords(4, 2);
        let c = loader.request(&db, layer, &table, &url, &new).unwrap();
        assert_eq!((c.requested, c.cached, c.pending), (4, 0, 4));
        gate.release();
        loader.wait();
        assert!(server.wait_idle(HANG_GUARD));
        let started: Vec<_> = server
            .requests()
            .into_iter()
            .filter(|r| r.route.starts_with("/3/"))
            .collect();
        assert_eq!(
            started.len(),
            TILE_WORKERS_PER_SOURCE,
            "unstarted tiles never fetched"
        );
        assert!(started.iter().all(|r| r.completed));
        assert_eq!(
            db.tile_cache_counts(&table, &old).unwrap(),
            (TILE_WORKERS_PER_SOURCE as u32, 0),
            "the tiles that were fetched are kept"
        );
        let c = loader.coverage(layer).unwrap();
        assert_eq!((c.cached, c.empty, c.pending), (4, 4, 0));
        assert!(c.complete());
    }

    /// Two layers of one tile set ask for the same 16 tiles: each tile is
    /// requested once, and at no point on the server's sequencer are more
    /// than `TILE_WORKERS_PER_SOURCE` requests of the one source
    /// outstanding (the process bound with other sources is
    /// `a_held_xyz_source_does_not_block_a_pmtiles_source`'s).
    #[test]
    fn tile_fetches_are_bounded_and_deduped() {
        use carto_testkit::catalog::server::{Fault, FaultServer, Gate};
        let Ok(db) = Database::open_in_memory() else {
            eprintln!("skipped: spatial extension unavailable");
            return;
        };
        let server = FaultServer::start();
        let gate = Gate::new();
        let tiles = coords(2, 4);
        for t in &tiles {
            server.script(
                &format!("/2/{}/{}.pbf", t.x, t.y),
                vec![Fault::PauseBody {
                    resource: tile_resource(),
                    after_bytes: 0,
                    gate: gate.clone(),
                }],
            );
        }
        let url = carto_core::TileUrl::Xyz(server.url("/{z}/{x}/{y}.pbf"));
        let table = url.table_name();
        let loader = TileLoader::for_test(TILE_WORKERS, Instant::now);
        loader.set_database(Some(db.try_clone().unwrap()));
        let (a, b) = (LayerId::new(), LayerId::new());
        loader.request(&db, a, &table, &url, &tiles).unwrap();
        let c = loader.request(&db, b, &table, &url, &tiles).unwrap();
        assert_eq!(c.pending, 16, "the second layer shares the queued tiles");
        assert!(server.wait_for_requests(TILE_WORKERS_PER_SOURCE, HANG_GUARD));
        let open = server
            .requests()
            .iter()
            .filter(|r| r.end_seq.is_none())
            .count();
        assert_eq!(open, TILE_WORKERS_PER_SOURCE);
        gate.release();
        loader.wait();
        assert!(server.wait_idle(HANG_GUARD));
        let log = server.requests();
        assert_eq!(log.len(), 16, "one request per tile");
        let routes: HashSet<&str> = log.iter().map(|r| r.route.as_str()).collect();
        assert_eq!(routes.len(), 16);
        let mut events: Vec<(u64, i32)> = log
            .iter()
            .flat_map(|r| [(r.seq, 1), (r.end_seq.expect("finished"), -1)])
            .collect();
        events.sort();
        let (mut outstanding, mut peak) = (0, 0);
        for (_, step) in events {
            outstanding += step;
            peak = peak.max(outstanding);
        }
        assert_eq!(peak, TILE_WORKERS_PER_SOURCE as i32);
        for layer in [a, b] {
            let c = loader.coverage(layer).unwrap();
            assert!(c.complete() && c.cached == 16, "{c:?}");
        }
    }

    /// A style or map CRS change rebuilds the layer from the cache: no tile
    /// is requested again.
    #[test]
    fn a_changed_style_or_crs_does_not_refetch_cached_tiles() {
        use carto_testkit::catalog::server::{Fault, FaultServer};
        let Ok(db) = Database::open_in_memory() else {
            eprintln!("skipped: spatial extension unavailable");
            return;
        };
        let server = FaultServer::start();
        server.script("/0/0/0.pbf", vec![Fault::Ok(tile_resource())]);
        let (mut project, _) = tile_project(&server.url("/{z}/{x}/{y}.pbf"), 0);
        let mut cache = SceneCache::new();
        let view = world(512);
        let frame = cache.settled_scene(&db, &project, view).unwrap();
        assert!(paths(&frame.list.root.items) > 0);
        assert_eq!(server.requests_for("/0/0/0.pbf").len(), 1);
        let builds = cache.layer_builds();
        let LayerKind::Vector { style, .. } = &mut project.layers[0].kind else {
            unreachable!()
        };
        *style = VectorStyle::from_json(
            r##"{"rules":[{"name":"ocean","symbol":{"layers":[{"type":"fill","color":"#123456"}]}}]}"##,
        )
        .unwrap();
        let frame = cache.settled_scene(&db, &project, view).unwrap();
        assert!(!frame.stale && paths(&frame.list.root.items) > 0);
        assert!(cache.layer_builds() > builds, "the layer was rebuilt");
        project.crs = carto_core::Crs::WGS84;
        let degrees = Viewport::fit(Bbox::new(-180.0, -80.0, 180.0, 80.0), 512, 256);
        let frame = cache.settled_scene(&db, &project, degrees).unwrap();
        assert!(!frame.stale && paths(&frame.list.root.items) > 0);
        assert_eq!(
            server.requests_for("/0/0/0.pbf").len(),
            1,
            "style and CRS changes read the cache"
        );
    }

    /// A package from before tile geometry was prepared (geometry version
    /// 0) draws on the canvas offline: its tiles are upgraded before they
    /// are drawn, the frame is complete at once, and nothing is requested.
    #[test]
    fn old_cached_tiles_are_prepared_and_drawn_offline_on_the_canvas() {
        use carto_testkit::catalog::server::FaultServer;
        let Ok(db) = Database::open_in_memory() else {
            eprintln!("skipped: spatial extension unavailable");
            return;
        };
        let server = FaultServer::start();
        let (project, layer) = tile_project(&server.url("/{z}/{x}/{y}.pbf"), 0);
        let LayerKind::Vector {
            source: carto_core::VectorSource::Tiles { table, .. },
            ..
        } = &project.layers[0].kind
        else {
            unreachable!()
        };
        // Fetch it once, synchronously, then mark it as an older cache.
        let fixture = FaultServer::start();
        fixture.script(
            "/0/0/0.pbf",
            vec![carto_testkit::catalog::server::Fault::Ok(tile_resource())],
        );
        let fetcher = carto_data::tiles::XyzFetcher::new(&fixture.url("/{z}/{x}/{y}.pbf")).unwrap();
        let tile = carto_data::tiles::TileCoord::new(0, 0, 0).unwrap();
        db.ensure_tiles(table, &[tile], &fetcher).unwrap();
        db.execute_batch(&format!(
            "UPDATE \"{table}_fetched\" SET geometry_version = 0"
        ))
        .unwrap();
        assert!(!db.cached_tiles(table, &[tile]).unwrap()[&tile].prepared);
        let mut cache = SceneCache::new();
        let frame = cache.settled_scene(&db, &project, world(512)).unwrap();
        assert!(!frame.stale);
        assert!(paths(&frame.list.root.items) > 0);
        assert!(server.requests().is_empty(), "nothing fetched");
        assert!(db.cached_tiles(table, &[tile]).unwrap()[&tile].prepared);
        let coverage = cache.tile_coverage(layer).unwrap();
        assert!(coverage.complete() && coverage.cached == 1, "{coverage:?}");
    }

    /// An old cached tile that cannot be prepared (its densified geometry
    /// is over the vertex budget) is that tile's failure, not the scene's:
    /// the canvas frame settles with the layer's other tiles drawn and a
    /// warning, the coverage names it as failed with no retry time, and the
    /// preparation is not tried again on every frame. Nothing is requested.
    #[test]
    fn an_old_tile_that_cannot_be_prepared_warns_and_the_rest_draws() {
        use carto_testkit::catalog::server::{Fault, FaultServer};
        let Ok(db) = Database::open_in_memory() else {
            eprintln!("skipped: spatial extension unavailable");
            return;
        };
        let fixture = FaultServer::start();
        let view = coords(1, 2);
        for t in &view {
            fixture.script(
                &format!("/1/{}/{}.pbf", t.x, t.y),
                vec![Fault::Ok(tile_resource())],
            );
        }
        let template = fixture.url("/{z}/{x}/{y}.pbf");
        let (project, layer) = tile_project(&template, 1);
        let fetcher = carto_data::tiles::XyzFetcher::new(&template).unwrap();
        let table = carto_core::TileUrl::Xyz(template.clone()).table_name();
        db.ensure_tiles(&table, &view, &fetcher).unwrap();
        let fetched = fixture.requests().len();
        // Tile 1/0/0 becomes an old cache whose geometry crosses the world
        // 2600 times: some 2 million vertices once densified.
        db.execute_batch(&format!(
            "UPDATE \"{table}\" SET geom = ST_MakeLine(list_transform(range(2600), \
             k -> ST_Point(CASE WHEN k % 2 = 0 THEN -2e7 ELSE 2e7 END, 0)))::GEOMETRY('EPSG:3857') \
             WHERE z = 1 AND x = 0 AND y = 0;
             UPDATE \"{table}_fetched\" SET geometry_version = 0 WHERE z = 1 AND x = 0 AND y = 0"
        ))
        .unwrap();
        let bad = carto_data::tiles::TileCoord::new(1, 0, 0).unwrap();
        assert!(!db.cached_tiles(&table, &[bad]).unwrap()[&bad].prepared);
        let mut cache = SceneCache::new();
        let frame = cache.settled_scene(&db, &project, world(1024)).unwrap();
        assert!(!frame.stale);
        assert!(paths(&frame.list.root.items) > 0, "the other tiles draw");
        assert!(
            frame
                .list
                .warnings
                .iter()
                .any(|w| w.contains("1 tile failed") && w.contains("tile 1/0/0")),
            "{:?}",
            frame.list.warnings
        );
        let c = cache.tile_coverage(layer).unwrap();
        assert_eq!((c.requested, c.cached, c.pending), (4, 3, 0), "{c:?}");
        assert_eq!(c.failed.len(), 1);
        assert_eq!((c.failed[0].x, c.failed[0].y), (0, 0));
        assert_eq!(
            c.failed[0].retry_after_ms, None,
            "invalid: not retried by itself"
        );
        let builds = cache.layer_builds();
        cache.invalidate();
        assert!(cache.settled_scene(&db, &project, world(1024)).is_ok());
        assert!(cache.layer_builds() > builds, "rebuilt");
        assert!(!db.cached_tiles(&table, &[bad]).unwrap()[&bad].prepared);
        assert_eq!(fixture.requests().len(), fetched, "nothing requested");
    }

    /// Mixed sources: an XYZ layer whose tiles are all held on the server
    /// does not hold up a local PMTiles layer on the same canvas. The held
    /// source takes at most `TILE_WORKERS_PER_SOURCE` of the `TILE_WORKERS`
    /// workers; the archive's tiles are stored on the one left, and its
    /// coverage completes while every started XYZ request is still held.
    #[test]
    fn a_held_xyz_source_does_not_block_a_pmtiles_source() {
        use carto_data::pmtiles::{TileType, test_archives::archive};
        use carto_testkit::catalog::server::{Fault, FaultServer, Gate};
        let Ok(db) = Database::open_in_memory() else {
            eprintln!("skipped: spatial extension unavailable");
            return;
        };
        let server = FaultServer::start();
        let gate = Gate::new();
        for route in ["/1/0/0.pbf", "/1/1/0.pbf", "/1/0/1.pbf", "/1/1/1.pbf"] {
            server.script(route, vec![Fault::Hold(gate.clone())]);
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("water.pmtiles");
        let mvt = carto_data::tiles::test_tiles::mvt();
        let tiles: Vec<_> = coords(1, 2)
            .into_iter()
            .map(|t| (t.z, t.x, t.y, mvt.clone()))
            .collect();
        std::fs::write(
            &path,
            archive(
                TileType::Mvt,
                &tiles,
                serde_json::json!({"vector_layers": []}),
            ),
        )
        .unwrap();
        let xyz = carto_core::TileUrl::Xyz(server.url("/{z}/{x}/{y}.pbf"));
        let pmtiles = carto_core::TileUrl::Pmtiles(path.to_string_lossy().into_owned());
        let loader = TileLoader::for_test(TILE_WORKERS, Instant::now);
        loader.set_database(Some(db.try_clone().unwrap()));
        let (a, b) = (LayerId::new(), LayerId::new());
        let view = coords(1, 2);
        loader
            .request(&db, a, &xyz.table_name(), &xyz, &view)
            .unwrap();
        assert!(server.wait_for_requests(TILE_WORKERS_PER_SOURCE, HANG_GUARD));
        loader
            .request(&db, b, &pmtiles.table_name(), &pmtiles, &view)
            .unwrap();
        assert!(loader.wait_for(b, HANG_GUARD, |c| c.complete()));
        assert_eq!(loader.coverage(b).unwrap().cached, 4);
        let started = server.requests();
        assert_eq!(started.len(), TILE_WORKERS_PER_SOURCE, "the source's limit");
        assert!(
            started.iter().all(|r| r.end_seq.is_none()),
            "every started XYZ request is still held"
        );
        let held = loader.coverage(a).unwrap();
        assert_eq!((held.cached, held.pending), (0, 4));
        gate.release();
        loader.wait();
        // A held response that ends without a reply is a failure, retried
        // later, never an empty tile.
        let failed = loader.coverage(a).unwrap();
        assert_eq!((failed.cached, failed.empty), (0, 0));
        assert_eq!(failed.failed.len(), 4);
    }

    /// A 503 on the only missing tile of a canvas that is not moving: the
    /// frame settles with the hole and a warning, nothing is asked again
    /// within the backoff however often it is drawn, and once the injected
    /// clock passes the backoff the loader wakes the canvas by itself (the
    /// observer fires), the next frame of the same viewport asks for the
    /// tile again and the scene publishes it.
    #[test]
    fn a_failed_tile_is_retried_after_the_backoff_without_a_view_change() {
        use crate::tile_loader::TILE_RETRY_BACKOFF;
        use carto_testkit::catalog::server::{Fault, FaultServer};
        let Ok(db) = Database::open_in_memory() else {
            eprintln!("skipped: spatial extension unavailable");
            return;
        };
        let server = FaultServer::start();
        server.script(
            "/0/0/0.pbf",
            vec![
                Fault::Status {
                    code: 503,
                    body: vec![],
                    headers: vec![],
                },
                Fault::Ok(tile_resource()),
            ],
        );
        let (project, layer) = tile_project(&server.url("/{z}/{x}/{y}.pbf"), 0);
        let view = world(512);
        let start = Instant::now();
        let offset = Arc::new(Mutex::new(Duration::ZERO));
        let clock = offset.clone();
        let loader = TileLoader::for_test(1, move || start + *lock(&clock));
        let mut cache = SceneCache::with_tile_loader(loader.clone());
        let frame = cache.settled_scene(&db, &project, view).unwrap();
        assert!(!frame.stale);
        assert_eq!(paths(&frame.list.root.items), 0, "the tile is a hole");
        assert!(
            frame.list.warnings.iter().any(|w| w.contains("HTTP 503")),
            "{:?}",
            frame.list.warnings
        );
        let c = cache.tile_coverage(layer).unwrap();
        assert_eq!((c.cached, c.empty, c.pending, c.failed.len()), (0, 0, 0, 1));
        assert_eq!(c.failed[0].retry_after_ms, Some(5000));
        // Drawn again and again within the backoff: nothing is asked.
        for _ in 0..3 {
            assert!(!cache.frame(&db, &project, view, Settled).unwrap().stale);
        }
        assert_eq!(server.requests().len(), 1, "within the backoff");
        let seen = loader.version();
        // Arm only for the retry. The timer wakes version waiters before
        // calling the canvas observer, so wait for both events separately.
        let (notify, notified) = std::sync::mpsc::channel();
        cache.set_observer(Some(Arc::new(move || {
            let _ = notify.send(());
        })));
        *lock(&offset) = TILE_RETRY_BACKOFF;
        loader.clock_moved();
        assert!(
            loader.wait_version_past(seen, HANG_GUARD),
            "the retry timer woke the layer"
        );
        notified.recv_timeout(HANG_GUARD).expect("and the canvas");
        // The same viewport: the woken layer is rebuilt and asks again.
        assert!(cache.frame(&db, &project, view, Settled).unwrap().stale);
        let frame = cache.settled_scene(&db, &project, view).unwrap();
        assert!(!frame.stale);
        assert!(paths(&frame.list.root.items) > 0, "the retried tile draws");
        assert!(frame.list.warnings.is_empty(), "{:?}", frame.list.warnings);
        assert_eq!(server.requests_for("/0/0/0.pbf").len(), 2);
        let c = cache.tile_coverage(layer).unwrap();
        assert!(c.complete() && c.cached == 1 && c.empty == 0, "{c:?}");
    }
}
