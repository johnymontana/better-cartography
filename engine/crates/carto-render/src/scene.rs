//! Project + database → display list for one viewport.
//!
//! Every visible table-backed vector layer is drawn with each rule whose
//! scale range holds the view's scale denominator, in rule order. Each such
//! rule is compiled to one DuckDB query (`carto_data::style_query`) that
//! applies its filter and evaluates every SQL-valued property per feature;
//! a style whose SQL DuckDB rejects is drawn with defaults and reported in
//! [`DisplayList::warnings`] rather than failing the render. A feature is
//! drawn one symbol layer at a time, bottom to top, or with symbol levels
//! ([`VectorStyle::symbol_levels`](carto_core::VectorStyle::symbol_levels))
//! the whole layer is drawn one symbol-layer index at a time, each in a
//! group of its own inside the layer's group. Label symbol layers are not
//! drawn there: labels are collected while the layers are built and placed
//! together at the end, in a `labels` group above every layer with one
//! group per layer inside it, which carries the layer's opacity and blend
//! mode (`crate::labels`).
//!
//! A layer reads only the features that intersect [`query_rect`], the view
//! grown by its own size on every side, mapped into the layer's CRS
//! ([`carto_data::layer_window`]): DuckDB answers that from the table's
//! R-tree index. On the canvas a layer draws at most [`VERTEX_BUDGET`]
//! coordinates, but for one feature in view that alone holds more; exports
//! draw everything. A raster layer reads a window of its raster for the
//! view and draws it as one image over the view (`crate::raster_layer`).
//! Each table-backed vector layer and raster layer is built on its own (a
//! [`Fragment`]) and the scene assembled from them, so the canvas's render
//! thread can build layers in parallel and keep them between scenes
//! (`crate::cache`). Generalization (#11) follows.

mod export_assets;
mod export_geometry;
mod feature_overrides;
pub use feature_overrides::{RuleSymbol, rule_symbol, rule_symbol_with_geometry};
// Legend samples drawn by this module's symbol drawer (#856).
pub(crate) mod legend_sample;

/// The inspector uses the legend's synthetic feature, not a second symbol
/// implementation. The 208 × 32 point sample is rasterized at 2×. Labels
/// require a placement scene and SQL uses the legend's constant fallbacks.
pub fn symbol_sample_png(
    layer: carto_core::LayerId,
    symbol: &carto_core::Symbol,
    assets: &carto_core::Assets,
) -> Result<Option<Vec<u8>>, crate::RenderError> {
    let mut root = legend_sample::sample_items(symbol, assets, 192., 24., layer, None);
    let Some([x0, y0, x1, y1]) = crate::effects::content_bounds(&root.items) else {
        return Ok(None);
    };
    // Include the synthetic feature as well as the ink. A single offset
    // stroke should still move relative to the sample centre. Uniformly
    // reduce large treatments instead of cropping an outer pass.
    let left = x0.min(0.);
    let top = y0.min(0.);
    let right = x1.max(192.);
    let bottom = y1.max(24.);
    let s = 2.0_f32.min(408. / (right - left)).min(60. / (bottom - top));
    let tx = 208. - (left + right) * s * 0.5;
    let ty = 32. - (top + bottom) * s * 0.5;
    if s <= 0. || !tx.is_finite() || !ty.is_finite() {
        return Ok(None);
    }
    root.transform = [s, 0., 0., s, tx, ty];
    let list = carto_core::display_list::DisplayList {
        root,
        ..Default::default()
    };
    crate::raster::render_png(&list, 416, 64, None).map(Some)
}

use crate::export_admission::ExportSceneAdmission;
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use carto_core::display_list::{
    DisplayList, FeatureRef, FillRule, Gradient, GradientKind, GradientStop, GradientUnits, Group,
    Item, Paint, Path, PathItem, Stroke,
};
use carto_core::{
    Arrows, Assets, Bbox, Color, Expr, GradientShape, GradientSpec, LabelOverride, Layer,
    LayerKind, MarkerPlacement, MarkerShape, Project, Rule, StrokeSymbol, Symbol, SymbolLayer,
    VectorSource,
};
use carto_data::style_query::{self, Property, RenderParams, Slot, SlotValue, StyledRow};
use carto_data::{ClipRepair, DataError, Database, TableSource};
use geo_types::{Coord, Geometry, LineString, Point, Polygon};

use crate::RenderError;
use crate::geometry::{arrow_head, chaikin, length, offset_polyline, trim_end};
use crate::labels::{LabelPass, LayerLabels, collect_label};
use crate::markers::{self, Anchor, marker_path};
use crate::svg_symbol::{self, ParsedSymbol, SvgSymbol};

/// Metres per point (1/72 in): scenes are laid out in points, one per
/// viewport pixel.
const METRES_PER_POINT: f64 = 0.0254 / 72.0;

/// Metres per degree of longitude at the equator, for geographic map CRSs.
const METRES_PER_DEGREE: f64 = 111_320.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Viewport {
    /// Visible extent in map CRS units; must already match the pixel aspect.
    pub extent: Bbox,
    pub width_px: u32,
    pub height_px: u32,
}

impl Viewport {
    pub(crate) fn validate(&self) -> Result<(), RenderError> {
        if self.extent.is_valid() {
            Ok(())
        } else {
            Err(RenderError::Build(
                "view extent must have finite increasing bounds and finite dimensions".into(),
            ))
        }
    }
    /// Grow `extent` to the pixel aspect ratio and wrap it.
    pub fn fit(extent: Bbox, width_px: u32, height_px: u32) -> Self {
        let aspect = width_px.max(1) as f64 / height_px.max(1) as f64;
        Viewport {
            extent: extent.fit_aspect(aspect),
            width_px,
            height_px,
        }
    }

    /// Pixels per map unit.
    pub fn scale(&self) -> f64 {
        self.width_px as f64 / self.extent.width()
    }

    /// The map scale denominator at the output size (the `N` of 1 : `N`),
    /// which style expressions read as `scale_denominator`: ground distance
    /// over distance on paper, with one viewport pixel being one point
    /// (1/72 in, the unit of every style length). Map units are taken as
    /// metres, or, for a geographic map whose unit is `degrees_per_unit`
    /// degrees (0.9 for grads, #179), as that angle at the equator.
    pub fn scale_denominator(&self, degrees_per_unit: Option<f64>) -> f64 {
        let units_per_point = self.extent.width() / self.width_px.max(1) as f64;
        let metres = match degrees_per_unit {
            Some(d) => units_per_point * d * METRES_PER_DEGREE,
            None => units_per_point,
        };
        metres / METRES_PER_POINT
    }

    pub fn to_px(&self, x: f64, y: f64) -> [f32; 2] {
        let s = self.scale();
        [
            ((x - self.extent.min_x) * s) as f32,
            ((self.extent.max_y - y) * s) as f32,
        ]
    }

    /// The transform that moves a scene built for `self` to where the same map
    /// coordinates fall in `other`: `other.to_px(p) == self.to_px(p) * scale + translate`.
    pub fn transform_to(&self, other: &Viewport) -> ViewTransform {
        let s = other.scale();
        ViewTransform {
            scale: s / self.scale(),
            translate: [
                (self.extent.min_x - other.extent.min_x) * s,
                (other.extent.max_y - self.extent.max_y) * s,
            ],
        }
    }
}

/// The scale denominator `project` is drawn at through `vp`: the one scale
/// ranges ([`Layer::shows_at_scale`]), rule ranges and style expressions see.
/// Map units are metres, or degrees when the map CRS is geographic.
pub fn map_scale_denominator(project: &Project, vp: &Viewport) -> f64 {
    vp.scale_denominator(carto_data::geographic_degrees_per_unit(
        &project.crs.to_auth_string(),
    ))
}

/// A uniform scale followed by a translation in pixel space:
/// `p' = p * scale + translate`. Used to draw a scene built for one viewport
/// into another without rebuilding it, and to go from points to device pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewTransform {
    pub scale: f64,
    pub translate: [f64; 2],
}

impl ViewTransform {
    pub const IDENTITY: ViewTransform = ViewTransform {
        scale: 1.0,
        translate: [0.0, 0.0],
    };

    /// This transform followed by a uniform scale, e.g. points → pixels.
    pub fn then_scale(self, factor: f64) -> ViewTransform {
        ViewTransform {
            scale: self.scale * factor,
            translate: [self.translate[0] * factor, self.translate[1] * factor],
        }
    }

    pub fn apply(&self, p: [f64; 2]) -> [f64; 2] {
        [
            p[0] * self.scale + self.translate[0],
            p[1] * self.scale + self.translate[1],
        ]
    }
}

/// Most coordinates one layer draws in a canvas scene (`crate::cache`). A
/// layer whose features in the query window hold more draws those in view
/// first, then those around it, up to here, with a warning, so that one huge
/// layer cannot stall the canvas (PLAN §4.7 targets 60 fps with about 2 M
/// vertices in view); one feature in view that alone holds more is drawn
/// even so (`build_fragment`). Exports ([`build_scene`]) draw every
/// feature.
pub const VERTEX_BUDGET: usize = 2_000_000;

/// The name of the group a turned scene's layers are drawn in
/// ([`SceneTurn`]), under the scene's root.
pub const TURNED_MAP_GROUP: &str = "turned map";

/// A map frame's scene turned in its box (#895, ADR 0015's frame view
/// equation): the scene is built upright for a viewport that covers the
/// turned box, its layers are drawn in one group named
/// [`TURNED_MAP_GROUP`] under `transform`, rasters and terrain turned as
/// pixels with the rest (so hillshade stays lit from grid north and is
/// never recomputed), and the label pass places every label in the box:
/// point and area labels upright, path labels along the turned lines.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SceneTurn {
    /// `[a, b, c, d, e, f]` from the viewport's points to the box's:
    /// `T(w/2, h/2) · Rθ · T(−vw/2, −vh/2)` for a `vw` × `vh` viewport.
    pub transform: [f64; 6],
    /// `[w, h]` of the box, points: where labels are placed.
    pub box_pt: [f64; 2],
    /// θ, the view's rotation modulo 360 in degrees: a feature override's
    /// offset (#876) turns back by it, so it keeps to the box's axes (ADR
    /// 0015's geo-anchored rule: the offset does not turn with the map).
    pub view_deg: f64,
    /// The box's own rotation on the page, degrees clockwise: straight
    /// label text turns back by it, so it stays upright on the page, and a
    /// label override's angle (a page angle) is drawn as given.
    pub page_deg: f64,
}

/// How [`build_scene_with`] builds a scene.
#[derive(Debug, Clone, PartialEq)]
pub struct SceneOptions {
    /// Most coordinates one layer draws, as [`VERTEX_BUDGET`] is for the
    /// canvas: features in view first, then those around it, with a warning
    /// when some are left out. `usize::MAX`, the default, draws every
    /// feature, as an export must.
    pub vertex_budget: usize,
    /// Run the label pass. Off for thumbnails such as the projection
    /// picker's previews, where labels are unreadable and the pass costs
    /// more than the geometry.
    pub labels: bool,
    /// The package's assets, which SVG markers draw (`carto_core::assets`).
    /// None by default: a style's SVG markers then draw nothing and warn.
    pub assets: Assets,
    /// Package root for disk caches; unsaved maps have no tile disk cache.
    pub package_dir: Option<std::path::PathBuf>,
    /// Never wait on the network (the Layout canvas's map frames, #844,
    /// built on the caller's thread): a vector tile layer draws the tiles
    /// already cached and fetches none, and a raster read over the network
    /// (a URL, XYZ, remote PMTiles, WMS/WMTS) is left out; each says so in
    /// a warning. Off by default: exports and `build_scene` fetch.
    pub offline: bool,
    /// Draw the scene turned in a map frame's box (#895,
    /// `page::frame`); `None`, the default, draws it as it is built.
    pub turn: Option<SceneTurn>,
    /// Reader's bounded list of label texts or stable IDs for one proof frame.
    pub required_names: Option<(carto_core::art::ArtId, Vec<String>)>,
}

impl Default for SceneOptions {
    fn default() -> Self {
        SceneOptions {
            vertex_budget: usize::MAX,
            labels: true,
            assets: Assets::new(),
            package_dir: None,
            offline: false,
            turn: None,
            required_names: None,
        }
    }
}

/// Build the display list of `project` for `vp`: one style-compiled query per
/// visible vector layer. Problems that do not stop the build, such as style
/// SQL that DuckDB rejects, are collected in [`DisplayList::warnings`].
///
/// The layers are built one after the other on the calling thread, which is
/// what exports and the CLI want, and draw every feature they read. The
/// canvas builds on a render thread with its layers in parallel and kept
/// between scenes (`crate::cache`); both give the same display list, except
/// that the canvas stops each layer at [`VERTEX_BUDGET`].
///
/// This is [`build_scene_with`] and [`SceneOptions::default`].
pub fn build_scene(
    db: &Database,
    project: &Project,
    vp: &Viewport,
) -> Result<DisplayList, RenderError> {
    build_scene_with(db, project, vp, SceneOptions::default())
}

/// [`build_scene`] with a vertex budget per layer and the label pass
/// optional; see [`SceneOptions`].
pub fn build_scene_with(
    db: &Database,
    project: &Project,
    vp: &Viewport,
    options: SceneOptions,
) -> Result<DisplayList, RenderError> {
    vp.validate()?;
    let mut fragments = HashMap::new();
    // A turned scene's feature-override offsets turn back by the view's
    // rotation (#895), so they keep to the box's axes.
    let unturn = options.turn.map(|t| -t.view_deg);
    for layer in drawn_layers(project, vp) {
        let tile_mode = if options.offline {
            TileMode::Cached
        } else {
            TileMode::Blocking(None)
        };
        let fragment = build_fragment_turned(
            db,
            project,
            layer,
            vp,
            options.vertex_budget,
            &options.assets,
            options.package_dir.as_deref(),
            None,
            tile_mode,
            unturn,
        )?;
        fragments.insert(layer.id, fragment);
    }
    Ok(assemble(
        project,
        vp,
        options.labels,
        options.turn.as_ref(),
        options
            .required_names
            .map(|(_, names)| names)
            .unwrap_or_default(),
        &mut |layer| fragments.remove(&layer.id),
    ))
}

/// Lay out vector overlays and labels once for a frozen export. Terrain groups
/// remain empty, in their original hierarchy, for bounded ImageItem hydration.
/// The caller supplies one read-transaction connection for overlays and masks.
pub fn build_export_scene(
    db: Option<&Database>,
    project: &Project,
    vp: &Viewport,
    options: SceneOptions,
    admission: Arc<ExportSceneAdmission>,
) -> Result<DisplayList, RenderError> {
    build_admitted_scene(db, project, vp, options, admission, false)
}

/// The established M1 scene/label equations, including cached vector tiles,
/// with the same row and expansion admission as immutable Final output.
/// The caller must prepare authorized missing tiles with
/// [`prepare_legacy_export_sources`] before starting its read transaction;
/// this builder only reads the resulting cache. Native defaults are unchanged.
pub fn build_legacy_export_scene(
    db: &Database,
    project: &Project,
    vp: &Viewport,
    options: SceneOptions,
    admission: Arc<ExportSceneAdmission>,
) -> Result<DisplayList, RenderError> {
    build_admitted_scene(Some(db), project, vp, options, admission, true)
}

/// Populate the existing derived MVT cache before a read snapshot begins.
/// Call only with the caller's source authority; no project geometry is edited.
/// Scene construction then reads that cache without ending its transaction.
pub fn prepare_legacy_export_sources(
    db: &Database,
    project: &Project,
    vp: &Viewport,
    admission: &ExportSceneAdmission,
) -> Result<Vec<String>, RenderError> {
    let mut warnings = Vec::new();
    for layer in drawn_layers(project, vp) {
        admission.check()?;
        if let LayerKind::Vector {
            source:
                VectorSource::Tiles {
                    url,
                    table,
                    min_zoom,
                    max_zoom,
                    ..
                },
            ..
        } = &layer.kind
        {
            let tiles = vector_tile_selection(project, vp, *min_zoom, *max_zoom);
            if !tiles.is_empty() {
                prepare_vector_tile_cache(
                    db,
                    &layer.name,
                    url,
                    table,
                    &tiles,
                    &mut warnings,
                    Some(admission),
                )?;
            }
        }
    }
    admission.check()?;
    Ok(warnings)
}

pub(crate) fn vector_tile_selection(
    project: &Project,
    vp: &Viewport,
    min_zoom: u8,
    max_zoom: u8,
) -> Vec<carto_data::tiles::TileCoord> {
    use carto_data::tiles::{MERCATOR_WIDTH, TileCoord, tile_zoom, tiles_for_window};
    let target_crs = project.crs.to_auth_string();
    let width = vp.extent.width() / f64::from(vp.width_px.max(1));
    let centre = [
        (vp.extent.min_x + vp.extent.max_x) / 2.,
        (vp.extent.min_y + vp.extent.max_y) / 2.,
    ];
    let mapped = carto_data::transform_points(
        &[centre, [centre[0] + width, centre[1]]],
        &target_crs,
        "EPSG:3857",
    );
    let metres = match (mapped[0], mapped[1]) {
        (Some(a), Some(b)) => (b[0] - a[0]).hypot(b[1] - a[1]),
        _ => MERCATOR_WIDTH / 512.,
    };
    let z = tile_zoom(metres, min_zoom, max_zoom);
    let window = carto_data::layer_window(query_rect(&vp.extent), "EPSG:3857", &target_crs)
        .unwrap_or_else(|| TileCoord { z: 0, x: 0, y: 0 }.bounds());
    tiles_for_window(window, z, min_zoom)
}

/// How a vector tile layer's missing tiles are made present (#272).
pub(crate) enum TileMode<'a> {
    /// Fetched now, on the calling thread, before the layer is read: exports,
    /// `build_scene`, `render_png` and the CLI, which must be complete.
    /// Exports pass their admission, which Stop checks around each request.
    Blocking(Option<&'a ExportSceneAdmission>),
    /// Asked of the canvas's tile loader, which fetches them in the
    /// background; the layer draws what is cached and is `pending` meanwhile.
    Scheduled(&'a crate::tile_loader::TileLoader),
    /// [`SceneOptions::offline`]: only what is cached is drawn, nothing is
    /// fetched, and a warning counts the tiles left out.
    Cached,
}

/// [`TileMode::Cached`]: how many of `tiles` the cache does not hold, with
/// a warning when any; nothing is fetched.
fn count_uncached_tiles(
    db: &Database,
    name: &str,
    table: &str,
    tiles: &[carto_data::tiles::TileCoord],
    warnings: &mut Vec<String>,
) -> Result<(), RenderError> {
    db.tile_table(table)?;
    let cached = db.cached_tiles(table, tiles)?;
    let missing = tiles.iter().filter(|t| !cached.contains_key(t)).count();
    if missing > 0 {
        warnings.push(format!(
            "layer “{name}”: {missing} of {} vector tiles are not cached and were not fetched \
             here; an export fetches them",
            tiles.len()
        ));
    }
    Ok(())
}

/// Whether reading `source` goes over the network: a URL, an XYZ template,
/// a remote PMTiles archive or a WMS/WMTS link.
fn raster_is_remote(source: &carto_core::RasterSource) -> bool {
    let url = |s: &str| s.starts_with("http://") || s.starts_with("https://");
    match source {
        carto_core::RasterSource::File { path, .. } => url(&path.to_string_lossy()),
        carto_core::RasterSource::Pmtiles { path_or_url, .. } => url(path_or_url),
        carto_core::RasterSource::Xyz { .. } | carto_core::RasterSource::OgcService { .. } => true,
    }
}

fn prepare_vector_tile_cache(
    db: &Database,
    name: &str,
    url: &carto_core::TileUrl,
    table: &str,
    tiles: &[carto_data::tiles::TileCoord],
    warnings: &mut Vec<String>,
    admission: Option<&ExportSceneAdmission>,
) -> Result<(), RenderError> {
    use carto_data::tiles::{PmtilesFetcher, TileFetcher, XyzFetcher};
    let fetcher: Result<Box<dyn TileFetcher>, _> = match url {
        carto_core::TileUrl::Xyz(template) => {
            XyzFetcher::new(template).map(|f| Box::new(f) as Box<dyn TileFetcher>)
        }
        carto_core::TileUrl::Pmtiles(path) => {
            PmtilesFetcher::new(path).map(|f| Box::new(f) as Box<dyn TileFetcher>)
        }
    };
    struct ControlledFetcher<'a> {
        fetcher: Box<dyn TileFetcher>,
        admission: Option<&'a ExportSceneAdmission>,
    }
    impl TileFetcher for ControlledFetcher<'_> {
        fn fetch(&self, z: u8, x: u32, y: u32) -> Result<Option<Vec<u8>>, carto_data::DataError> {
            Ok(self.try_fetch(z, x, y)?)
        }

        fn try_fetch(
            &self,
            z: u8,
            x: u32,
            y: u32,
        ) -> Result<Option<Vec<u8>>, carto_data::tiles::TileFetchError> {
            let check = || {
                self.admission
                    .map(|a| {
                        a.check()
                            .map_err(|e| carto_data::tiles::TileFetchError::Invalid(e.to_string()))
                    })
                    .transpose()
                    .map(|_| ())
            };
            check()?;
            let result = self.fetcher.try_fetch(z, x, y);
            // Acknowledgement never releases a physically pending request;
            // once it returns, Stop prevents insertion and any later fetch.
            check()?;
            result
        }
    }
    let fetched = fetcher.and_then(|fetcher| {
        db.ensure_tiles(table, tiles, &ControlledFetcher { fetcher, admission })
    });
    if let Err(error) = fetched {
        warnings.push(format!("layer “{name}”: vector tiles: {error}"));
        db.tile_table(table)?;
    }
    Ok(())
}

/// [`TileMode::Scheduled`]: ask the loader for the view's tiles and report
/// its failures; whether any is still pending.
fn schedule_vector_tiles(
    db: &Database,
    loader: &crate::tile_loader::TileLoader,
    layer: &Layer,
    url: &carto_core::TileUrl,
    table: &str,
    tiles: &[carto_data::tiles::TileCoord],
    warnings: &mut Vec<String>,
) -> Result<bool, RenderError> {
    let coverage = loader.request(db, layer.id, table, url, tiles)?;
    if let Some(first) = coverage.failed.first() {
        warnings.push(format!(
            "layer “{}”: {} tile{} failed: {}",
            layer.name,
            coverage.failed.len(),
            if coverage.failed.len() == 1 { "" } else { "s" },
            first.reason
        ));
    }
    Ok(coverage.pending > 0)
}

fn build_admitted_scene(
    db: Option<&Database>,
    project: &Project,
    vp: &Viewport,
    options: SceneOptions,
    admission: Arc<ExportSceneAdmission>,
    legacy_tiles: bool,
) -> Result<DisplayList, RenderError> {
    vp.validate()?;
    let turn = options.turn.as_ref();
    let mut fragments = HashMap::new();
    let mut assets = export_assets::ExportAssets::default();
    for layer in drawn_layers(project, vp) {
        admission.check()?;
        let fragment = match &layer.kind {
            LayerKind::Terrain { .. } => Fragment::default(),
            LayerKind::Raster { style, .. } => {
                let (w, h) = crate::raster_layer::sample_size(vp);
                let bytes = (w as u64)
                    .checked_mul(h as u64)
                    .and_then(|n| n.checked_mul(16 + style.bands_read().len() as u64 * 16))
                    .ok_or_else(|| {
                        RenderError::Build("export raster window size overflow".into())
                    })?;
                admission.charge(bytes, "legacy raster window")?;
                // Read the captured result once; do not populate a canvas image
                // cache whose pixels could outlive this export's IR lease.
                crate::raster_layer::read_raster_fragment(
                    project,
                    layer,
                    vp,
                    options.package_dir.as_deref(),
                )
            }
            LayerKind::Vector {
                source: VectorSource::Tiles { .. },
                ..
            } if !legacy_tiles => {
                return Err(RenderError::Build(format!(
                    "export layer “{}” uses live vector tiles; import a fixed vector snapshot before exporting with terrain",
                    layer.name
                )));
            }
            _ => build_fragment_turned(
                db.ok_or_else(|| {
                    RenderError::Build(
                        "vector export requires the captured project database".into(),
                    )
                })?,
                project,
                layer,
                vp,
                options.vertex_budget,
                &options.assets,
                options.package_dir.as_deref(),
                Some((&admission, &mut assets)),
                TileMode::Blocking(None),
                turn.map(|t| -t.view_deg),
            )?,
        };
        admission.charge(1024, "layer fragment metadata")?;
        fragments
            .try_reserve(1)
            .map_err(|e| RenderError::Build(e.to_string()))?;
        fragments.insert(layer.id, fragment);
    }
    admission.check()?;
    // Identical tree assembly and label equations; the export label path adds
    // admission before its candidate/obstacle/placement allocations.
    let mut root = Group::named("map");
    let mut warnings = Vec::new();
    let mut labels = LabelPass::for_export(admission.clone());
    let scale = map_scale_denominator(project, vp);
    for layer in &project.layers {
        admission.check()?;
        if let Some(group) = assemble_layer(
            layer,
            scale,
            &mut |layer| fragments.remove(&layer.id),
            &mut labels,
            &mut warnings,
        ) {
            root.push(Item::Group(group));
        }
    }
    let mut placed = None;
    if options.labels
        && let Some(group) = labels.finish_export(&mut root, vp, turn, &mut warnings)?
    {
        placed = if layers_use_knockouts(&project.layers) {
            admission.charge(group.items.len() as u64 * 2048, "knockout label groups")?;
            place_labels_before_knockouts(&mut root, group, turn)
        } else {
            Some(group)
        };
    }
    finish_map(&mut root, turn, placed);
    Ok(DisplayList { root, warnings })
}

/// One table-backed vector layer drawn for a viewport on its own: what
/// [`assemble`] puts into a scene for it. Building it needs nothing from any
/// other layer, so layers can be built in parallel and kept between scenes,
/// while everything that depends on the rest of the tree (the group's id,
/// name, opacity and blend mode, the label pass) is left to assembly.
#[derive(Debug, Clone, Default)]
pub(crate) struct Fragment {
    /// The items of the layer's group.
    pub items: Vec<Item>,
    /// The labels its features ask for, placed by the label pass.
    pub labels: LayerLabels,
    pub warnings: Vec<String>,
    /// Something the layer shows is still being read in the background: its
    /// raster window is queued, or (a vector tile layer, #272) some of its
    /// view's tiles are being fetched while the cached ones draw. The scene
    /// is incomplete, its frame stale, and the observer fires when it can
    /// be rebuilt; an empty fragment here is not an error.
    pub pending: bool,
}

/// The layers a scene of `project` at `vp` builds a [`Fragment`] for:
/// table-backed vector layers and raster layers, the visible ones within
/// their scale range, in visible groups within theirs, in drawing order.
pub(crate) fn drawn_layers<'a>(project: &'a Project, vp: &Viewport) -> Vec<&'a Layer> {
    fn walk<'a>(layers: &'a [Layer], scale: f64, out: &mut Vec<&'a Layer>) {
        for layer in layers {
            if !layer.visible || !layer.shows_at_scale(scale) {
                continue;
            }
            match &layer.kind {
                LayerKind::Group { children } => walk(children, scale, out),
                LayerKind::Vector {
                    source: VectorSource::Table { .. } | VectorSource::Tiles { .. },
                    ..
                }
                | LayerKind::Raster { .. }
                | LayerKind::Terrain { .. } => out.push(layer),
                _ => {}
            }
        }
    }
    let scale = map_scale_denominator(project, vp);
    let mut out = Vec::new();
    walk(&project.layers, scale, &mut out);
    out
}

/// Put a scene together from its layers' fragments: the layer tree as
/// groups, each table-backed vector layer's from `fragment` (`None` draws
/// it empty), then, when `label_pass` is set, the label pass over every
/// layer's labels. With a `turn` (#895) the layer groups are drawn in one
/// group under its transform and the labels are placed in its box
/// ([`SceneTurn`]); without one the scene is exactly what it always was.
pub(crate) fn assemble(
    project: &Project,
    vp: &Viewport,
    label_pass: bool,
    turn: Option<&SceneTurn>,
    required_names: Vec<String>,
    fragment: &mut dyn FnMut(&Layer) -> Option<Fragment>,
) -> DisplayList {
    let mut root = Group::named("map");
    let mut warnings = Vec::new();
    let mut labels = LabelPass::for_proof(required_names);
    let scale = map_scale_denominator(project, vp);
    for layer in &project.layers {
        if let Some(g) = assemble_layer(layer, scale, fragment, &mut labels, &mut warnings) {
            root.push(Item::Group(g));
        }
    }
    // The label pass: every layer's labels placed together, above them all.
    let placed = if label_pass {
        labels.finish(&mut root, vp, turn, &mut warnings)
    } else {
        None
    };
    let placed = placed.and_then(|group| {
        if layers_use_knockouts(&project.layers) {
            place_labels_before_knockouts(&mut root, group, turn)
        } else {
            Some(group)
        }
    });
    finish_map(&mut root, turn, placed);
    DisplayList { root, warnings }
}

// Both admitted Final output and canvas place text in box space and
// turn only the underlying map.
fn finish_map(root: &mut Group, turn: Option<&SceneTurn>, placed: Option<Group>) {
    if let Some(turn) = turn {
        let layers = std::mem::take(&mut root.items);
        root.push(Item::Group(Group {
            name: Some(TURNED_MAP_GROUP.into()),
            transform: turn.transform.map(|v| v as f32),
            items: layers,
            ..Group::default()
        }));
    }
    if let Some(g) = placed {
        root.push(Item::Group(g));
    }
}

// Check style metadata first so a normal map's label pass never has to
// search the entire display list for an eraser.
fn layers_use_knockouts(layers: &[Layer]) -> bool {
    layers.iter().any(|layer| match &layer.kind {
        LayerKind::Vector { style, .. } => style.rules.iter().any(|rule| {
            rule.symbol
                .layers
                .iter()
                .any(|symbol| matches!(symbol, SymbolLayer::Knockout(_)))
        }),
        LayerKind::Group { children } => layers_use_knockouts(children),
        _ => false,
    })
}

/// Placement still sees all layers together. A lower layer's labels and
/// leaders must be painted before an erasing overlay in the same composite.
/// Labels without such an overlay retain the normal above-map paint order.
fn place_labels_before_knockouts(
    root: &mut Group,
    mut placed: Group,
    turn: Option<&SceneTurn>,
) -> Option<Group> {
    if !root.contains_knockout() {
        return Some(placed);
    }
    let inverse_turn = turn
        .and_then(|t| carto_core::art::transform::invert(&t.transform))
        .map(|matrix| matrix.map(|v| v as f32));
    let mut by_layer = BTreeMap::new();
    for item in std::mem::take(&mut placed.items) {
        if let Item::Group(group) = item
            && let Some(id) = group
                .id
                .as_deref()
                .and_then(|id| id.strip_suffix("-labels"))
        {
            by_layer.insert(id.to_owned(), group);
        }
    }

    // Carry labels past ordinary paint. A pass-through group shares its
    // pending labels with its parent. An isolated group can erase only
    // labels from its own children. Any survivors rejoin the parent pass.
    fn paint(
        parent: &mut Group,
        pending: &mut Vec<Item>,
        by_layer: &mut BTreeMap<String, Group>,
        inverse_turn: Option<[f32; 6]>,
    ) {
        let mut at = 0;
        while at < parent.items.len() {
            let mut before = None;
            if let Item::Group(layer) = &mut parent.items[at]
                && let Some(id) = layer.id.clone()
            {
                let has_children = layer
                    .items
                    .iter()
                    .any(|item| matches!(item, Item::Group(child) if child.id.is_some()));
                if has_children && layer.isolates() {
                    let mut local = Vec::new();
                    paint(layer, &mut local, by_layer, inverse_turn);
                    for item in &mut local {
                        if let Item::Group(labels) = item {
                            labels.opacity *= layer.opacity;
                            if labels.blend == carto_core::display_list::BlendMode::Normal {
                                labels.blend = layer.blend;
                            }
                        }
                    }
                    pending.append(&mut local);
                } else if has_children {
                    paint(layer, pending, by_layer, inverse_turn);
                } else if !pending.is_empty() && layer.erases_backdrop() {
                    let mut batch = Group::named("labels");
                    batch.items = std::mem::take(pending);
                    // Labels were placed in page coordinates; undo the map
                    // turn that will wrap this batch during final assembly.
                    if let Some(inverse) = inverse_turn {
                        batch.transform = inverse;
                    }
                    before = Some(Item::Group(batch));
                }
                if let Some(mut labels) = by_layer.remove(&id) {
                    labels.opacity = layer.opacity;
                    labels.blend = layer.blend;
                    pending.push(Item::Group(labels));
                }
            }
            if let Some(batch) = before {
                parent.items.insert(at, batch);
                at += 1;
            }
            at += 1;
        }
    }
    paint(root, &mut placed.items, &mut by_layer, inverse_turn);
    debug_assert!(
        by_layer.is_empty(),
        "placed labels name a layer in the assembled tree"
    );
    (!placed.is_empty()).then_some(placed)
}

/// Label batches in paint order. Most scenes have one final batch; knockouts
/// can put an earlier batch beside its source layer inside the map tree.
pub fn placed_label_groups(root: &Group) -> Vec<&Group> {
    fn collect<'a>(group: &'a Group, out: &mut Vec<&'a Group>) {
        for item in &group.items {
            if let Item::Group(child) = item {
                if child.id.is_none() && child.name.as_deref() == Some("labels") {
                    out.push(child);
                } else if child.id.is_some() || child.name.as_deref() == Some(TURNED_MAP_GROUP) {
                    collect(child, out);
                }
            }
        }
    }
    let mut groups = Vec::new();
    collect(root, &mut groups);
    groups
}

fn assemble_layer(
    layer: &Layer,
    scale: f64,
    fragment: &mut dyn FnMut(&Layer) -> Option<Fragment>,
    labels: &mut LabelPass,
    warnings: &mut Vec<String>,
) -> Option<Group> {
    if !layer.visible || !layer.shows_at_scale(scale) {
        return None;
    }
    let mut group = Group {
        id: Some(layer.id.to_string()),
        name: Some(layer.name.clone()),
        opacity: layer.opacity,
        blend: layer.blend,
        effects: carto_core::art::effects::ir_effects(&layer.effects),
        ..Default::default()
    };
    match &layer.kind {
        LayerKind::Group { children } => {
            // Its opacity and blend mode apply to its layers' labels too.
            labels.enter_group(layer);
            for child in children {
                if let Some(g) = assemble_layer(child, scale, fragment, labels, warnings) {
                    group.push(Item::Group(g));
                }
            }
            labels.leave_group();
        }
        LayerKind::Vector {
            source: VectorSource::Table { .. } | VectorSource::Tiles { .. },
            style,
            ..
        } => {
            let index = labels.layer(layer, style.obstacle);
            if let Some(f) = fragment(layer) {
                group.items = f.items;
                labels.add_layer_labels(index, f.labels);
                warnings.extend(f.warnings);
            }
        }
        LayerKind::Raster { .. } => {
            if let Some(f) = fragment(layer) {
                group.items = f.items;
                warnings.extend(f.warnings);
            }
        }
        // Layers the renderer cannot draw yet keep their (empty) group, so
        // the scene still mirrors the layer tree, and say so: a layer never
        // draws nothing without a warning saying why (#218).
        LayerKind::Vector {
            source: VectorSource::File { path, .. },
            ..
        } => warnings.push(format!(
            "layer “{}” was not drawn: it reads the file {} directly, which the renderer \
             does not support yet; import the file into the project to draw it",
            layer.name,
            path.display()
        )),
        LayerKind::Terrain { .. } => {
            if let Some(f) = fragment(layer) {
                group.items = f.items;
                warnings.extend(f.warnings);
            } else {
                warnings.push(format!(
                    "layer “{}” requires a prepared terrain scene source",
                    layer.name,
                ));
            }
        }
    }
    Some(group)
}

/// The rectangle around `view` whose features a layer reads: the view grown
/// by its own width and height on every side, so that a scene can be moved
/// that far (a live pan, or zooming out up to 3×) before it shows blank
/// edges.
pub fn query_rect(view: &Bbox) -> Bbox {
    let (w, h) = (view.width(), view.height());
    Bbox::new(
        view.min_x - w,
        view.min_y - h,
        view.max_x + w,
        view.max_y + h,
    )
}

/// Build one table-backed vector layer for `vp`; see [`Fragment`]. The
/// query reads the [layer window](carto_data::layer_window) of
/// [`query_rect`], through the table's R-tree index.
///
/// A layer whose features hold more than `budget` coordinates (the canvas
/// passes [`VERTEX_BUDGET`], exports `usize::MAX`) draws those that meet the
/// view first, in drawing order, until the next would take it over the
/// budget; if they all fit, then the rest of the window (what a live pan
/// uncovers before the next scene) the same way. The first feature in view
/// that alone holds more than the budget is drawn even so. What it draws
/// stays in drawing order, and a warning says how many features it left out
/// in view and around it, and names a feature drawn beyond the budget.
///
/// SVG markers draw the symbols of `assets`; one the package does not have,
/// or cannot draw, gets one warning for the layer however many rules use it.
pub(crate) fn build_fragment(
    db: &Database,
    project: &Project,
    layer: &Layer,
    vp: &Viewport,
    budget: usize,
    assets: &Assets,
    package_dir: Option<&std::path::Path>,
) -> Result<Fragment, RenderError> {
    build_fragment_admitted(db, project, layer, vp, budget, assets, package_dir, None)
}

/// [`build_fragment`] for the canvas's vector tile layers (#272): the
/// view's missing tiles are asked of `tiles`, the background loader, and
/// the layer draws the tiles cached already, `pending` until the rest have
/// arrived or failed. Never waits for a fetch.
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_fragment_tiles(
    db: &Database,
    project: &Project,
    layer: &Layer,
    vp: &Viewport,
    budget: usize,
    assets: &Assets,
    package_dir: Option<&std::path::Path>,
    tiles: &crate::tile_loader::TileLoader,
) -> Result<Fragment, RenderError> {
    build_fragment_with(
        db,
        project,
        layer,
        vp,
        budget,
        assets,
        package_dir,
        None,
        TileMode::Scheduled(tiles),
    )
}

#[allow(clippy::too_many_arguments)]
fn build_fragment_admitted(
    db: &Database,
    project: &Project,
    layer: &Layer,
    vp: &Viewport,
    budget: usize,
    assets: &Assets,
    package_dir: Option<&std::path::Path>,
    export: Option<(&Arc<ExportSceneAdmission>, &mut export_assets::ExportAssets)>,
) -> Result<Fragment, RenderError> {
    build_fragment_with(
        db,
        project,
        layer,
        vp,
        budget,
        assets,
        package_dir,
        export,
        TileMode::Blocking(None),
    )
}

#[allow(clippy::too_many_arguments)]
fn build_fragment_with(
    db: &Database,
    project: &Project,
    layer: &Layer,
    vp: &Viewport,
    budget: usize,
    assets: &Assets,
    package_dir: Option<&std::path::Path>,
    export: Option<(&Arc<ExportSceneAdmission>, &mut export_assets::ExportAssets)>,
    tile_mode: TileMode<'_>,
) -> Result<Fragment, RenderError> {
    build_fragment_turned(
        db,
        project,
        layer,
        vp,
        budget,
        assets,
        package_dir,
        export,
        tile_mode,
        None,
    )
}

/// [`build_fragment_with`] for a scene drawn turned (#895, [`SceneTurn`]):
/// a feature override's offset turns by `offset_turn_deg` degrees, the
/// view's rotation negated, so it keeps to the frame box's axes.
#[allow(clippy::too_many_arguments)]
fn build_fragment_turned(
    db: &Database,
    project: &Project,
    layer: &Layer,
    vp: &Viewport,
    budget: usize,
    assets: &Assets,
    package_dir: Option<&std::path::Path>,
    mut export: Option<(&Arc<ExportSceneAdmission>, &mut export_assets::ExportAssets)>,
    tile_mode: TileMode<'_>,
    offset_turn_deg: Option<f64>,
) -> Result<Fragment, RenderError> {
    vp.validate()?;
    if let LayerKind::Raster { source, .. } = &layer.kind
        && matches!(tile_mode, TileMode::Cached)
        && raster_is_remote(source)
    {
        return Ok(Fragment {
            warnings: vec![format!(
                "layer “{}”: its raster is read over the network and is not drawn here; an \
                 export draws it",
                layer.name
            )],
            ..Fragment::default()
        });
    }
    if let LayerKind::Raster { .. } = layer.kind {
        return Ok(crate::raster_layer::build_raster_fragment(
            project,
            layer,
            vp,
            package_dir,
        ));
    }
    if matches!(layer.kind, LayerKind::Terrain { .. }) {
        return Ok(Fragment {
            warnings: vec![format!(
                "layer “{}” requires a prepared terrain scene source",
                layer.name
            )],
            ..Fragment::default()
        });
    }
    let LayerKind::Vector {
        source,
        style,
        label_overrides,
    } = &layer.kind
    else {
        return Ok(Fragment::default());
    };
    let mut group = Group::default();
    let mut warnings = Vec::new();
    let mut pending = false;
    let target_crs = project.crs.to_auth_string();
    let (table, geometry_column, source_crs, tile_filter) = match source {
        VectorSource::Table {
            table,
            geometry_column,
            crs,
            ..
        } => (
            table.as_str(),
            geometry_column.as_str(),
            crs.to_auth_string(),
            None,
        ),
        VectorSource::Tiles {
            url,
            table,
            source_layer,
            min_zoom,
            max_zoom,
            ..
        } => {
            let tiles = vector_tile_selection(project, vp, *min_zoom, *max_zoom);
            if tiles.is_empty() {
                warnings.push(format!(
                    "layer “{}”: tile coverage exceeds 64 tiles at minimum zoom {}",
                    layer.name, min_zoom
                ));
                return Ok(Fragment {
                    warnings,
                    ..Default::default()
                });
            }
            let z = tiles[0].z;
            // An admitted export reads the cache its caller prepared before
            // the read snapshot began (`prepare_legacy_export_sources`).
            match (&export, tile_mode) {
                (Some(_), _) => {}
                (None, TileMode::Blocking(admission)) => prepare_vector_tile_cache(
                    db,
                    &layer.name,
                    url,
                    table,
                    &tiles,
                    &mut warnings,
                    admission,
                )?,
                (None, TileMode::Cached) => {
                    count_uncached_tiles(db, &layer.name, table, &tiles, &mut warnings)?
                }
                (None, TileMode::Scheduled(loader)) => {
                    pending = schedule_vector_tiles(
                        db,
                        loader,
                        layer,
                        url,
                        table,
                        &tiles,
                        &mut warnings,
                    )?;
                }
            }
            let source_layer = source_layer.replace('\'', "''");
            (
                table.as_str(),
                "geom",
                "EPSG:3857".into(),
                Some(format!("z = {z} AND source_layer = '{source_layer}'")),
            )
        }
        VectorSource::File { .. } => return Ok(Fragment::default()),
    };
    let scale_denominator = map_scale_denominator(project, vp);
    // The geometry simplified for the scale (#11), unless the style asks for
    // it as stored. If the simplified copy cannot be made the layer draws
    // its own geometry, with a warning.
    // Named coverage representations replace per-feature simplification
    // entirely for this layer. Outside a named range or on a stale source,
    // preserve the complete original coverage, including protected keys.
    let generalized = if !layer.coverage.is_empty() {
        carto_core::coverage::at_scale(&layer.coverage, scale_denominator).filter(|_|style.generalize).and_then(|v|{
            if db.coverage_current(table,geometry_column,&source_crs,v).unwrap_or(false){
                Some(v.table.clone())
            }else{
                warnings.push(format!("Layer “{}” uses original geometry. Review scale representation “{}” after source changes.",layer.name,v.settings.name));
                None
            }
        })
    } else if style.generalize && tile_filter.is_none() {
        db.generalized_for_scale(table, geometry_column, &source_crs, scale_denominator)
            .unwrap_or_else(|e| {
                warnings.push(format!(
                    "layer “{}”: drew the geometry unsimplified, as its simplified copy could \
                     not be made: {e}",
                    layer.name
                ));
                None
            })
    } else {
        None
    };
    let source = TableSource {
        table,
        geometry_column,
        crs: &source_crs,
        generalized: generalized.as_deref(),
        extra_where: tile_filter.as_deref(),
        feature_id_column: tile_filter.as_ref().map(|_| "fid"),
        tile_geometry: tile_filter.is_some(),
    };
    let params = RenderParams {
        target_crs: &target_crs,
        scale_denominator,
        view_bbox: vp.extent,
        window: carto_data::layer_window(query_rect(&vp.extent), &source_crs, &target_crs),
    };
    // Per-feature overrides (#876), by rowid; none read for a layer without.
    let mut overrides =
        feature_overrides::by_rowid(db, layer, table, tile_filter.is_some(), &mut warnings)?;
    if let Some(variant) = layer
        .coverage
        .iter()
        .find(|v| Some(v.table.as_str()) == generalized.as_deref() && !v.drawings.is_empty())
    {
        // Resolve only the reviewed scale's keys. Explicit layer and frame
        // paths win, even when they are indexed by a different column.
        let mut keys = Vec::new();
        db.reserve_export_row_storage(&mut keys, variant.drawings.len())?;
        keys.extend(variant.drawings.keys().map(String::as_str));
        let existing: HashSet<_> = overrides.paths.iter().map(|(id, _)| *id).collect();
        for (key, row, count) in
            db.feature_key_counts(table, Some(&variant.settings.key_column), &keys)?
        {
            if count == 1
                && !existing.contains(&row)
                && let Some(path) = variant.drawings.get(&key)
            {
                overrides.paths.push((row, path));
            }
        }
    }
    let edit_paths = carto_data::style_query::RepresentationQuery::for_table(
        db,
        &source,
        overrides.paths.iter().copied(),
    )?;
    // One query per rule in its scale range, in rule order, so later rules
    // draw on top; none for the others. Every rule's features are read
    // before any is drawn, so that the vertex budget goes to those in view
    // first.
    let mut skipped = HashSet::new();
    let (mut repaired, mut unclippable) = (HashSet::new(), HashSet::new());
    let mut rules = Vec::new();
    for (rule_index, rule) in style
        .rules
        .iter()
        .enumerate()
        .filter(|(_, rule)| rule.applies_at(params.scale_denominator))
    {
        db.validate_export_symbol_count(rule.symbol.layers.len())?;
        let (rows, slots) = query_rule(
            db,
            &layer.name,
            rule,
            &source,
            &params,
            edit_paths.as_ref(),
            &mut warnings,
        )?;
        let row_count = rows.len();
        let converted = rows.into_iter().filter_map(|row| {
            // An invalid geometry GEOS could not clip as it is was
            // clipped once made valid, or else comes without one (#178).
            match row.repair {
                ClipRepair::None => {}
                ClipRepair::Repaired => {
                    repaired.insert(row.feature_id);
                }
                ClipRepair::Skipped => {
                    unclippable.insert(row.feature_id);
                    return None;
                }
            }
            // Features that do not survive projection come back with
            // non-finite coordinates; skip them rather than failing
            // the whole layer. Geographic layers are clipped to the
            // map projection's domain first (#12), so this is for
            // projections without a known domain and projected
            // layers.
            let geom: Option<Geometry<f64>> =
                serde_json::from_str::<geojson::Geometry>(&row.geojson)
                    .ok()
                    .and_then(|gj| gj.try_into().ok());
            let Some(geom) = geom else {
                skipped.insert(row.feature_id);
                return None;
            };
            Some(ReadFeature {
                id: row.feature_id,
                values: row.values,
                vertices: vertex_count(&geom),
                geom,
                drawn: true,
            })
        });
        let features = if db.export_row_limit_enabled() {
            let mut features = Vec::new();
            db.reserve_export_row_storage(&mut features, row_count)?;
            features.extend(converted);
            features
        } else {
            converted.collect()
        };
        rules.push(RuleFeatures {
            rule_index,
            rule,
            slots,
            features,
        });
    }
    let over_budget = apply_vertex_budget(&mut rules, budget, &vp.extent);
    overrides.resolve_visible_duplicates(
        db,
        table,
        layer.feature_overrides.key_column.as_deref(),
        rules
            .iter()
            .flat_map(|r| r.features.iter().filter(|f| f.drawn).map(|f| f.id)),
    )?;

    // With symbol levels, level `i` collects the `i`-th symbol layer
    // of every rule and feature, and the levels go into the layer's
    // group bottom to top once every rule is drawn.
    let mut levels: Vec<Group> = Vec::new();
    // The layer's labels, on their own: assembly adds them to the scene's
    // label pass.
    let mut labels = export
        .as_ref()
        .map_or_else(LabelPass::default, |(admission, _)| {
            LabelPass::for_export((*admission).clone())
        });
    let label_layer = labels.layer(layer, style.obstacle);
    let anchors = override_anchors(label_overrides, &source_crs, &target_crs, vp);
    let mut asset_problems: Vec<String> = Vec::new();
    for RuleFeatures {
        rule_index,
        rule,
        slots,
        features,
    } in &rules
    {
        if let Some((admission, _)) = &export {
            // Reports quote SQL and names, and SQL whitespace normalization
            // temporarily holds one slice per token. Admit these copies before
            // either template is constructed or an unusable value is reported.
            let names = (layer.name.len() as u64)
                .saturating_add(rule.name.len() as u64)
                .saturating_add(1024);
            let bytes = slots.iter().try_fold(0u64, |total, slot| {
                total.checked_add(
                    (slot.sql.len() as u64)
                        .saturating_mul(32)
                        .saturating_add(names.saturating_mul(4)),
                )
            });
            admission.charge(
                bytes
                    .ok_or_else(|| RenderError::Build("export diagnostic size overflow".into()))?,
                "style diagnostics",
            )?;
        }
        let mut template = if let Some((admission, cache)) = export.as_mut() {
            let base = cache.constants(&rule.symbol, assets, admission)?;
            SymbolTemplate::with_base(&rule.symbol, slots, base)
        } else {
            SymbolTemplate::new(&rule.symbol, slots, assets)
        };
        for problem in template.asset_problems() {
            if !asset_problems.contains(&problem) {
                asset_problems.push(problem);
            }
        }
        let mut label = labels.template(label_layer, *rule_index, &rule.symbol, slots);
        let uses_knockout = rule
            .symbol
            .layers
            .iter()
            .any(|layer| matches!(layer, SymbolLayer::Knockout(_)));
        let mut invalid_knockouts = 0;
        for feature in features.iter().filter(|f| f.drawn) {
            let fref = FeatureRef {
                layer: layer.id,
                feature_id: feature.id,
            };
            // A hidden feature draws neither its symbol nor its label; a
            // recoloured one its rule's symbol in the override's colours,
            // moved by its offset (#876).
            let over = overrides.appearance.get(&feature.id).copied();
            if over.is_some_and(|o| o.hidden) {
                continue;
            }
            let offset = feature_overrides::offset_of(over, offset_turn_deg);
            let symbol = feature_overrides::recolour(template.resolve(&feature.values), over);
            if uses_knockout && symbol.layers.iter().any(|layer| {
                matches!(layer, ResolvedLayer::Knockout { width: Some(w), .. } if !knockout_applies(&feature.geom, *w))
            }) {
                invalid_knockouts += 1;
            }
            if style.symbol_levels {
                if levels.len() < symbol.layers.len() {
                    levels.resize_with(symbol.layers.len(), Group::default);
                }
                for (level, resolved) in levels.iter_mut().zip(&symbol.layers) {
                    feature_overrides::push_moved(level, offset, |level| {
                        if let Some((admission, _)) = &export {
                            export_geometry::push(
                                level,
                                &feature.geom,
                                std::slice::from_ref(resolved),
                                vp,
                                fref,
                                admission,
                            )?;
                        } else {
                            push_geometry(
                                level,
                                &feature.geom,
                                std::slice::from_ref(resolved),
                                vp,
                                fref,
                            );
                        }
                        Ok(())
                    })?;
                }
            } else {
                feature_overrides::push_moved(&mut group, offset, |group| {
                    if let Some((admission, _)) = &export {
                        export_geometry::push(
                            group,
                            &feature.geom,
                            &symbol.layers,
                            vp,
                            fref,
                            admission,
                        )?;
                    } else {
                        push_geometry(group, &feature.geom, &symbol.layers, vp, fref);
                    }
                    Ok(())
                })?;
            }
            collect_label(
                &mut labels,
                &mut label,
                fref,
                &feature.geom,
                &feature.values,
                vp,
                label_overrides.get(&feature.id),
                anchors.get(&feature.id).copied(),
            );
            labels.export_result()?;
        }
        if invalid_knockouts > 0 {
            warnings.push(format!("layer “{}”, rule “{}”: knockout skipped unsupported parts of {invalid_knockouts} feature(s); use a positive width on lines or zero to erase polygon interiors. Point geometry cannot erase.", layer.name, rule.name));
        }
        template.report(&layer.name, &rule.name, &mut warnings);
        label.report(&layer.name, &rule.name, &mut warnings);
    }
    for problem in asset_problems {
        warnings.push(format!("layer “{}”: {problem}", layer.name));
    }
    for (i, mut level) in levels.into_iter().enumerate() {
        if !level.is_empty() {
            level.name = Some(format!("symbol level {}", i + 1));
            group.push(Item::Group(level));
        }
    }
    if !repaired.is_empty() {
        warnings.push(format!(
            "layer “{}”: repaired {} feature(s) with invalid geometry to clip them to the map \
             projection",
            layer.name,
            repaired.len()
        ));
    }
    if !unclippable.is_empty() {
        warnings.push(format!(
            "layer “{}”: skipped {} feature(s) with invalid geometry that could not be clipped \
             to the map projection",
            layer.name,
            unclippable.len()
        ));
    }
    if !skipped.is_empty() {
        warnings.push(format!(
            "layer “{}”: skipped {} unprojectable feature(s)",
            layer.name,
            skipped.len()
        ));
    }
    if let Some(over) = over_budget {
        warnings.push(over.warning(&layer.name, budget));
    }
    Ok(Fragment {
        items: group.items,
        labels: labels.into_layer_labels(),
        warnings,
        pending,
    })
}

/// The positions of a layer's label overrides (in `source_crs`, the
/// layer's) in output pixels, per feature id; a position that does not map
/// into the map CRS is left out, and its label placed as if it had none.
fn override_anchors(
    overrides: &BTreeMap<i64, LabelOverride>,
    source_crs: &str,
    target_crs: &str,
    vp: &Viewport,
) -> HashMap<i64, [f32; 2]> {
    let (ids, points): (Vec<i64>, Vec<[f64; 2]>) = overrides
        .iter()
        .filter_map(|(id, o)| Some((*id, o.position?)))
        .unzip();
    if ids.is_empty() {
        return HashMap::new();
    }
    let mapped = carto_data::transform_points(&points, source_crs, target_crs);
    ids.into_iter()
        .zip(mapped)
        .filter_map(|(id, p)| {
            let [x, y] = p?;
            let px = vp.to_px(x, y);
            px.iter().all(|v| v.is_finite()).then_some((id, px))
        })
        .collect()
}

/// A feature one rule's query read, ready to draw.
struct ReadFeature {
    id: i64,
    values: Vec<Option<SlotValue>>,
    geom: Geometry<f64>,
    vertices: usize,
    /// Cleared for a feature the vertex budget leaves out.
    drawn: bool,
}

/// What one rule of a layer draws, in drawing order.
struct RuleFeatures<'a> {
    rule_index: usize,
    rule: &'a Rule,
    slots: Vec<Slot>,
    features: Vec<ReadFeature>,
}

/// What a layer over its vertex budget drew, and left out.
#[derive(Debug, PartialEq)]
struct OverBudget {
    /// Coordinates drawn, by every rule: a feature two rules draw counts
    /// twice, as it is drawn twice.
    vertices: usize,
    /// Features left out that meet the view, and that lie around it, each
    /// counted once (by id) however many rules leave it out. A feature one
    /// rule leaves out counts even when another rule draws it: the canvas
    /// then lacks that rule's symbol for it, which zooming in or an export
    /// draws.
    in_view: usize,
    around: usize,
    /// The feature in view drawn, by every rule that draws it, although it
    /// alone holds more coordinates than the budget: its id and its
    /// coordinates.
    oversized: Option<(i64, usize)>,
}

impl OverBudget {
    fn warning(&self, layer: &str, budget: usize) -> String {
        let OverBudget {
            vertices,
            in_view,
            around,
            oversized,
        } = self;
        let mut drew = format!(
            "layer “{layer}”: drew {vertices} vertices, the most a layer draws on the canvas is \
             {budget}"
        );
        if let Some((id, n)) = oversized {
            drew = format!("{drew}, as feature {id} alone has {n} vertices and is drawn whole");
        }
        if *in_view > 0 {
            format!(
                "{drew}, and left out {in_view} feature(s) in view and {around} around it; zoom \
                 in to see them (exports draw them all)"
            )
        } else if *around > 0 {
            format!("{drew}, and left out {around} feature(s) just outside the view")
        } else {
            drew
        }
    }
}

/// Clear [`ReadFeature::drawn`] of the features beyond `budget` coordinates:
/// those that meet `view` come first, in drawing order, until the next would
/// take the layer over the budget; then, if they all fit, the others the
/// same way. `None` when every feature fits.
///
/// A feature in view that alone holds more than the budget would never be
/// drawn, at any zoom that shows it, so the first such feature in the
/// layer's drawing order, rule after rule, is drawn even so, by every rule
/// that draws it, and the layer is full after it; any other such feature is
/// left out by every rule. Until generalization (#11) simplifies such
/// features, a layer can draw that one feature beyond its budget, but is
/// never blank because of it.
fn apply_vertex_budget(
    rules: &mut [RuleFeatures],
    budget: usize,
    view: &Bbox,
) -> Option<OverBudget> {
    let total: usize = rules
        .iter()
        .flat_map(|r| &r.features)
        .map(|f| f.vertices)
        .sum();
    if total <= budget {
        return None;
    }
    let inside: Vec<Vec<bool>> = rules
        .iter()
        .map(|r| r.features.iter().map(|f| meets(&f.geom, view)).collect())
        .collect();
    let mut vertices = 0usize;
    let mut full = false;
    let mut oversized: Option<(i64, usize)> = None;
    for in_view in [true, false] {
        for (rule, inside) in rules.iter_mut().zip(&inside) {
            for (feature, &meets_view) in rule.features.iter_mut().zip(inside) {
                if meets_view != in_view {
                    continue;
                }
                let alone_over = in_view
                    && feature.vertices > budget
                    && oversized.is_none_or(|(id, _)| id == feature.id);
                if alone_over {
                    oversized = Some((feature.id, feature.vertices));
                    vertices += feature.vertices;
                    full = true;
                } else if full || vertices + feature.vertices > budget {
                    full = true;
                    feature.drawn = false;
                } else {
                    vertices += feature.vertices;
                }
            }
        }
    }
    let mut left_out = [HashSet::new(), HashSet::new()];
    for (rule, inside) in rules.iter().zip(&inside) {
        for (feature, &meets_view) in rule.features.iter().zip(inside) {
            if !feature.drawn {
                left_out[usize::from(!meets_view)].insert(feature.id);
            }
        }
    }
    Some(OverBudget {
        vertices,
        in_view: left_out[0].len(),
        around: left_out[1].len(),
        oversized,
    })
}

/// Whether the bounding box of `geom` meets `view`.
fn meets(geom: &Geometry<f64>, view: &Bbox) -> bool {
    let (mut min, mut max) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    each_coord(geom, &mut |c| {
        min = [min[0].min(c.x), min[1].min(c.y)];
        max = [max[0].max(c.x), max[1].max(c.y)];
    });
    min[0] <= view.max_x && max[0] >= view.min_x && min[1] <= view.max_y && max[1] >= view.min_y
}

/// Call `f` with every coordinate that bounds `geom`: all but those of
/// polygon holes.
fn each_coord(geom: &Geometry<f64>, f: &mut dyn FnMut(Coord<f64>)) {
    match geom {
        Geometry::Point(p) => f(p.0),
        Geometry::MultiPoint(mp) => mp.0.iter().for_each(|p| f(p.0)),
        Geometry::Line(l) => {
            f(l.start);
            f(l.end);
        }
        Geometry::LineString(l) => l.0.iter().for_each(|c| f(*c)),
        Geometry::MultiLineString(ml) => ml.0.iter().flat_map(|l| &l.0).for_each(|c| f(*c)),
        Geometry::Polygon(p) => p.exterior().0.iter().for_each(|c| f(*c)),
        Geometry::MultiPolygon(mp) => {
            mp.0.iter()
                .flat_map(|p| &p.exterior().0)
                .for_each(|c| f(*c))
        }
        Geometry::Rect(r) => {
            f(r.min());
            f(r.max());
        }
        Geometry::Triangle(t) => t.to_array().into_iter().for_each(f),
        Geometry::GeometryCollection(gc) => gc.0.iter().for_each(|g| each_coord(g, f)),
    }
}

/// How many coordinates `geom` has: what a feature costs to draw.
fn vertex_count(geom: &Geometry<f64>) -> usize {
    let rings = |p: &Polygon<f64>| {
        p.exterior().0.len() + p.interiors().iter().map(|r| r.0.len()).sum::<usize>()
    };
    match geom {
        Geometry::Point(_) => 1,
        Geometry::MultiPoint(mp) => mp.0.len(),
        Geometry::Line(_) => 2,
        Geometry::LineString(l) => l.0.len(),
        Geometry::MultiLineString(ml) => ml.0.iter().map(|l| l.0.len()).sum(),
        Geometry::Polygon(p) => rings(p),
        Geometry::MultiPolygon(mp) => mp.0.iter().map(rings).sum(),
        Geometry::Rect(_) | Geometry::Triangle(_) => 4,
        Geometry::GeometryCollection(gc) => gc.0.iter().map(vertex_count).sum(),
    }
}

/// Run `rule`'s compiled query: the features to draw and the slots their
/// values belong to.
///
/// SQL that DuckDB rejects does not fail the render. A failed query is
/// retried without the SQL properties, which then take their defaults, and
/// if that fails too, without the filter: when only the filter was at fault
/// the rule draws nothing. Each case adds one warning, which ends with the
/// [first line](first_line) of DuckDB's message. When even the bare
/// geometry query fails the problem is not the style (a missing table, a
/// CRS DuckDB cannot use) and the error is returned.
fn query_rule(
    db: &Database,
    layer_name: &str,
    rule: &Rule,
    source: &TableSource,
    params: &RenderParams,
    edits: Option<&carto_data::style_query::RepresentationQuery>,
    warnings: &mut Vec<String>,
) -> Result<(Vec<StyledRow>, Vec<Slot>), RenderError> {
    let query = |rule: &Rule| {
        let compiled = style_query::compile(rule, source, params);
        let mut rows = db.query_styled(&compiled)?;
        if let Some(edits) = edits {
            // Edited paths use their own source-CRS window and projection
            // before style evaluation. Other rows keep their R-tree plan.
            let edited_source = TableSource {
                generalized: None,
                ..*source
            };
            let edited =
                style_query::compile_representation(rule, &edited_source, params, Some(edits));
            rows.retain(|r| !edits.replaces(r.feature_id));
            let replacements = db.query_styled(&edited)?;
            db.reserve_export_row_storage(&mut rows, replacements.len())?;
            rows.extend(replacements);
            rows.sort_unstable_by_key(|r| r.feature_id);
        }
        Ok::<_, DataError>((rows, compiled.slots))
    };
    let mut error = match query(rule) {
        Ok(result) => return Ok(result),
        Err(DataError::Db(e)) => e,
        Err(e) => return Err(e.into()),
    };
    let constant = Rule {
        symbol: Symbol::default(),
        ..rule.clone()
    };
    let slots = style_query::compile(rule, source, params).slots;
    if !slots.is_empty() {
        match query(&constant) {
            Ok((rows, _)) => {
                let mut properties: Vec<String> = Vec::new();
                for slot in &slots {
                    if !properties.contains(&slot.property.label()) {
                        properties.push(slot.property.label());
                    }
                }
                warnings.push(format!(
                    "layer “{layer_name}”: the SQL of rule “{}” failed, so it is drawn with the \
                     default {}: {}",
                    rule.name,
                    properties.join(", "),
                    first_line(&error)
                ));
                return Ok((rows, Vec::new()));
            }
            Err(DataError::Db(e)) => error = e,
            Err(e) => return Err(e.into()),
        }
    }
    if rule.filter.is_none() {
        return Err(DataError::Db(error).into());
    }
    let bare = Rule {
        filter: None,
        ..constant
    };
    query(&bare)?;
    warnings.push(format!(
        "layer “{layer_name}”: the filter of rule “{}” failed, so the rule draws nothing: {}",
        rule.name,
        first_line(&error)
    ));
    Ok((Vec::new(), Vec::new()))
}

/// The first line of a DuckDB error, its class and message (`Binder Error:
/// Referenced column "x" not found in FROM clause!`): a render warning is
/// one line, and the lines DuckDB adds below it (`LINE 1:` with the
/// compiled query, a `^` under the error's position, candidate names) show
/// the generated SQL rather than the style's.
fn first_line(error: &impl std::fmt::Display) -> String {
    let message = error.to_string();
    message
        .lines()
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_string()
}

/// A property's style SQL on one line, as a warning quotes it: every run of
/// whitespace, line breaks included, becomes one space. Style SQL is often
/// written over several lines (a `CASE` with a `WHEN` per line), and a
/// warning is one line.
pub(crate) fn sql_on_one_line(sql: &str) -> String {
    sql.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A feature's unusable value, as a warning quotes it: `NULL`, the number,
/// or the text in quotes. Control characters in the text (a line break in
/// the data) and the Unicode line and paragraph separators are escaped
/// (`\n`, `\u{2028}`), so the warning stays one line and still shows the
/// value as it is.
pub(crate) fn example_value(value: Option<&SlotValue>) -> String {
    match value {
        None => "NULL".to_string(),
        Some(SlotValue::Text(s)) => {
            let mut quoted = String::with_capacity(s.len() + 6);
            quoted.push('“');
            for c in s.chars() {
                if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') {
                    quoted.extend(c.escape_default());
                } else {
                    quoted.push(c);
                }
            }
            quoted.push('”');
            quoted
        }
        Some(SlotValue::Number(n)) => n.to_string(),
    }
}

/// What one feature is drawn with: its rule's symbol layers, bottom to top,
/// with every property resolved to a value. `layers[i]` is the symbol's
/// `layers[i]`, so a [`Slot::layer`] indexes both.
#[derive(Debug, Clone, PartialEq)]
struct ResolvedSymbol {
    layers: Vec<ResolvedLayer>,
}

/// One resolved symbol layer.
#[derive(Debug, Clone, PartialEq)]
enum ResolvedLayer {
    Fill(Paint),
    Hatch(Hatch),
    Pattern(Result<Paint, String>),
    Stroke(LineSymbol),
    Knockout {
        width: Option<f32>,
        feather: f32,
    },
    Marker(Marker),
    SvgMarker(SvgMarker),
    /// A label, which the label pass draws (`crate::labels`); here it only
    /// keeps the indices of the symbol's layers.
    Label,
}

#[derive(Debug, Clone, PartialEq)]
struct Hatch {
    color: Color,
    width: f32,
    spacing: f64,
    angle_deg: f64,
    cross: bool,
    background: Option<Color>,
}

/// A resolved stroke symbol layer: the display list's stroke, and what is
/// done to a line before it is drawn (`StrokeSymbol`).
#[derive(Debug, Clone, PartialEq)]
struct LineSymbol {
    stroke: Stroke,
    /// Points to the left of the line.
    offset: f32,
    smooth: u8,
    arrows: Option<Arrows>,
}

impl LineSymbol {
    /// Whether the line drawn differs from the feature's outline, so that a
    /// polygon's stroke cannot share its fill's path.
    fn reshapes(&self) -> bool {
        self.offset != 0.0 || self.smooth > 0
    }

    /// No heap-backed paint or geometry transformation accompanies this path.
    fn is_plain(&self) -> bool {
        !self.reshapes()
            && self.arrows.is_none()
            && self.stroke.dash.is_none()
            && self.stroke.paint.gradient.is_none()
            && self.stroke.paint.pattern.is_none()
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Marker {
    shape: MarkerShape,
    /// Diameter in points.
    size: f32,
    fill: Paint,
    stroke: Option<Stroke>,
    /// Degrees clockwise.
    rotation: f32,
    placement: MarkerPlacement,
    offset: f32,
    smooth: u8,
}

#[derive(Debug, Clone, PartialEq)]
struct SvgMarker {
    /// The asset's symbol; `None` when the package has no such asset.
    symbol: Option<ParsedSymbol>,
    /// The longer side of the symbol's box, in points.
    size: f32,
    /// Degrees clockwise.
    rotation: f32,
    placement: MarkerPlacement,
    offset: f32,
    smooth: u8,
    /// Recolour the symbol's fills and strokes; `None` keeps its own.
    fill: Option<Color>,
    stroke: Option<Color>,
}

/// Values for SQL properties that give nothing usable for a feature.
const DEFAULT_FILL: Color = Color::rgb(200, 200, 200);
const DEFAULT_STROKE: Color = Color::BLACK;
const DEFAULT_STROKE_WIDTH: f64 = 1.0;
const DEFAULT_MARKER_SIZE: f64 = 6.0;
const DEFAULT_MARKER_FILL: Color = Color::BLACK;

fn color_of(e: &Expr<Color>, fallback: Color) -> Color {
    e.constant().copied().unwrap_or(fallback)
}

fn number_of(e: &Expr<f64>, fallback: f64) -> f64 {
    e.constant().copied().unwrap_or(fallback)
}

/// A paint of `color`, with `gradient`'s constants resolved: a stop whose
/// colour is SQL takes `color` until the feature's value is set.
fn paint_of(color: Color, gradient: Option<&GradientSpec>) -> Paint {
    Paint {
        tagged: None,
        overprint: false,
        pattern: None,
        color,
        gradient: gradient.map(|g| Box::new(gradient_of(g, color))),
    }
}

/// The display-list gradient of `spec` (in [bounding-box
/// units](carto_core::display_list::GradientUnits::Bounds)), SQL stop
/// colours at `fallback`.
fn gradient_of(spec: &GradientSpec, fallback: Color) -> Gradient {
    let stops = spec
        .stops
        .iter()
        .take(GradientSpec::MAX_STOPS)
        .map(|stop| GradientStop {
            offset: stop.offset.clamp(0.0, 1.0) as f32,
            color: color_of(&stop.color, fallback),
        })
        .collect();
    match spec.kind {
        GradientShape::Linear { angle_deg } => Gradient::linear_at_angle(angle_deg, stops),
        GradientShape::Radial => Gradient::radial_in_bounds(stops),
    }
}

fn stroke_of(s: &StrokeSymbol) -> Stroke {
    let color = color_of(&s.color, DEFAULT_STROKE);
    let mut stroke = Stroke::new(color, number_of(&s.width, DEFAULT_STROKE_WIDTH) as f32);
    stroke.paint = paint_of(color, s.gradient.as_ref());
    stroke.cap = s.cap;
    stroke.join = s.join;
    stroke.dash = s
        .dash
        .as_ref()
        .map(|d| d.iter().map(|v| *v as f32).collect());
    stroke
}

/// Stop `n` of `paint`'s gradient, if it has one with that many stops.
fn stop_mut(paint: &mut Paint, n: u8) -> Option<&mut GradientStop> {
    paint.gradient.as_mut()?.stops.get_mut(usize::from(n))
}

fn line_symbol_of(s: &StrokeSymbol) -> LineSymbol {
    LineSymbol {
        stroke: stroke_of(s),
        offset: number_of(&s.offset, 0.0) as f32,
        smooth: s.smooth,
        arrows: s.arrows.clone(),
    }
}

impl ResolvedSymbol {
    /// The constants of `symbol`, with SQL properties at their defaults and
    /// SVG markers' symbols from `assets`.
    fn constants(symbol: &Symbol, assets: &Assets) -> Self {
        let layers = symbol
            .layers
            .iter()
            .map(|layer| match layer {
                SymbolLayer::Fill(f) => ResolvedLayer::Fill(paint_of(
                    color_of(&f.color, DEFAULT_FILL),
                    f.gradient.as_ref(),
                )),
                SymbolLayer::Hatch(h) => ResolvedLayer::Hatch(Hatch {
                    color: color_of(&h.color, DEFAULT_STROKE),
                    width: number_of(&h.width, 0.5) as f32,
                    spacing: h.spacing,
                    angle_deg: h.angle_deg,
                    cross: h.cross,
                    background: h.background.as_ref().map(|e| color_of(e, DEFAULT_FILL)),
                }),
                SymbolLayer::Pattern(p) => ResolvedLayer::Pattern((|| {
                    let asset = assets
                        .get(&p.asset)
                        .ok_or_else(|| format!("asset “{}” is not in the package", p.asset))?;
                    let tile = crate::pattern::tile_for(&p.asset, asset, p.scale);
                    let image = tile
                        .as_ref()
                        .as_ref()
                        .map_err(|e| format!("pattern “{}”: {e}", p.asset))?;
                    Ok(Paint {
                        tagged: None,
                        overprint: false,
                        color: Color::WHITE.with_alpha((p.opacity * 255.0).round() as u8),
                        gradient: None,
                        pattern: Some(carto_core::display_list::Pattern {
                            image: std::sync::Arc::new(image.clone()),
                            scale: if carto_core::Asset::kind(&p.asset) == "svg" {
                                1.0
                            } else {
                                p.scale as f32
                            },
                            origin: carto_core::display_list::PatternOrigin::Page,
                        }),
                    })
                })()),
                SymbolLayer::Stroke(s) => ResolvedLayer::Stroke(line_symbol_of(s)),
                SymbolLayer::Knockout(k) => ResolvedLayer::Knockout {
                    width: k
                        .width_pt
                        .constant()
                        .and_then(|w| carto_core::style::KnockoutSymbol::drawing_width(*w)),
                    feather: k.feather_pt as f32,
                },
                SymbolLayer::Marker(m) => ResolvedLayer::Marker(Marker {
                    shape: m.shape,
                    size: number_of(&m.size, DEFAULT_MARKER_SIZE) as f32,
                    fill: color_of(&m.fill, DEFAULT_MARKER_FILL).into(),
                    // Validation refuses a gradient on a marker's outline.
                    stroke: m.stroke.as_ref().map(|s| Stroke {
                        paint: Paint::from(color_of(&s.color, DEFAULT_STROKE)),
                        ..stroke_of(s)
                    }),
                    rotation: number_of(&m.rotation, 0.0) as f32,
                    placement: m.placement,
                    offset: number_of(&m.offset, 0.0) as f32,
                    smooth: m.smooth,
                }),
                SymbolLayer::SvgMarker(m) => ResolvedLayer::SvgMarker(SvgMarker {
                    symbol: assets
                        .get(&m.asset)
                        .map(|asset| svg_symbol::symbol_for(&m.asset, asset)),
                    size: number_of(&m.size, DEFAULT_MARKER_SIZE) as f32,
                    rotation: number_of(&m.rotation, 0.0) as f32,
                    placement: m.placement,
                    offset: number_of(&m.offset, 0.0) as f32,
                    smooth: m.smooth,
                    // SQL colours keep the file's until a feature's value
                    // is set.
                    fill: m.fill.as_ref().and_then(|e| e.constant().copied()),
                    stroke: m.stroke.as_ref().and_then(|e| e.constant().copied()),
                }),
                SymbolLayer::Label(_) => ResolvedLayer::Label,
            })
            .collect();
        ResolvedSymbol { layers }
    }

    /// Set one property of symbol layer `layer` to a value read from SQL.
    /// A property the layer does not have is ignored.
    fn set(&mut self, layer: usize, property: Property, value: Value) {
        use ResolvedLayer as L;
        let Some(target) = self.layers.get_mut(layer) else {
            return;
        };
        match (target, property, value) {
            (L::Fill(f), Property::FillColor, Value::Color(c)) => f.color = c,
            (L::Hatch(h), Property::HatchColor, Value::Color(c)) => h.color = c,
            (L::Hatch(h), Property::HatchWidth, Value::Length(w)) => h.width = w,
            (L::Hatch(h), Property::HatchBackground, Value::Color(c)) => h.background = Some(c),
            (L::Fill(f), Property::FillGradientStop(n), Value::Color(c)) => {
                if let Some(stop) = stop_mut(f, n) {
                    stop.color = c;
                }
            }
            (L::Stroke(s), Property::StrokeColor, Value::Color(c)) => s.stroke.paint.color = c,
            (L::Stroke(s), Property::StrokeGradientStop(n), Value::Color(c)) => {
                if let Some(stop) = stop_mut(&mut s.stroke.paint, n) {
                    stop.color = c;
                }
            }
            (L::Stroke(s), Property::StrokeWidth, Value::Length(w)) => s.stroke.width = w,
            (L::Stroke(s), Property::StrokeOffset, Value::Length(d)) => s.offset = d,
            (L::Marker(m), Property::MarkerSize, Value::Length(size)) => m.size = size,
            (L::Marker(m), Property::MarkerOffset, Value::Length(offset)) => m.offset = offset,
            (L::Marker(m), Property::MarkerFill, Value::Color(c)) => m.fill.color = c,
            (L::Marker(m), Property::MarkerStrokeColor, Value::Color(c)) => {
                if let Some(s) = &mut m.stroke {
                    s.paint.color = c;
                }
            }
            (L::Marker(m), Property::MarkerStrokeWidth, Value::Length(w)) => {
                if let Some(s) = &mut m.stroke {
                    s.width = w;
                }
            }
            (L::Knockout { width, .. }, Property::KnockoutWidth, Value::Length(w)) => {
                *width = Some(w)
            }
            (L::Marker(m), Property::MarkerRotation, Value::Angle(a)) => m.rotation = a,
            (L::SvgMarker(m), Property::SvgMarkerSize, Value::Length(size)) => m.size = size,
            (L::SvgMarker(m), Property::SvgMarkerOffset, Value::Length(offset)) => {
                m.offset = offset
            }
            (L::SvgMarker(m), Property::SvgMarkerRotation, Value::Angle(a)) => m.rotation = a,
            (L::SvgMarker(m), Property::SvgMarkerFill, Value::Color(c)) => m.fill = Some(c),
            (L::SvgMarker(m), Property::SvgMarkerStroke, Value::Color(c)) => m.stroke = Some(c),
            _ => {}
        }
    }

    /// Give a gradient stop that got no usable value from SQL the colour
    /// of its fill or stroke, once every slot is set: the colour that SQL
    /// may have set for this feature too.
    fn stop_falls_back(&mut self, layer: usize, property: Property) {
        let paint = match (self.layers.get_mut(layer), property) {
            (Some(ResolvedLayer::Fill(f)), Property::FillGradientStop(n)) => Some((f, n)),
            (Some(ResolvedLayer::Stroke(s)), Property::StrokeGradientStop(n)) => {
                Some((&mut s.stroke.paint, n))
            }
            _ => None,
        };
        if let Some((paint, n)) = paint {
            let color = paint.color;
            if let Some(stop) = stop_mut(paint, n) {
                stop.color = color;
            }
        }
    }
}

/// Whether `gradient` is set and has a stop `n`.
fn has_stop(gradient: Option<&GradientSpec>, n: u8) -> bool {
    gradient.is_some_and(|g| usize::from(n) < g.stops.len().min(GradientSpec::MAX_STOPS))
}

/// Whether `property` is a property of symbol layer `layer`.
fn has_property(layer: &SymbolLayer, property: Property) -> bool {
    match property {
        Property::FillColor => matches!(layer, SymbolLayer::Fill(_)),
        Property::KnockoutWidth => matches!(layer, SymbolLayer::Knockout(_)),
        Property::HatchColor | Property::HatchWidth => matches!(layer, SymbolLayer::Hatch(_)),
        Property::HatchBackground => {
            matches!(layer, SymbolLayer::Hatch(h) if h.background.is_some())
        }
        Property::FillGradientStop(n) => {
            matches!(layer, SymbolLayer::Fill(f) if has_stop(f.gradient.as_ref(), n))
        }
        Property::StrokeGradientStop(n) => {
            matches!(layer, SymbolLayer::Stroke(s) if has_stop(s.gradient.as_ref(), n))
        }
        Property::StrokeColor | Property::StrokeWidth | Property::StrokeOffset => {
            matches!(layer, SymbolLayer::Stroke(_))
        }
        Property::MarkerSize
        | Property::MarkerFill
        | Property::MarkerRotation
        | Property::MarkerOffset => {
            matches!(layer, SymbolLayer::Marker(_))
        }
        Property::MarkerStrokeColor | Property::MarkerStrokeWidth => {
            matches!(layer, SymbolLayer::Marker(m) if m.stroke.is_some())
        }
        Property::SvgMarkerSize | Property::SvgMarkerRotation | Property::SvgMarkerOffset => {
            matches!(layer, SymbolLayer::SvgMarker(_))
        }
        Property::SvgMarkerFill => matches!(layer, SymbolLayer::SvgMarker(m) if m.fill.is_some()),
        Property::SvgMarkerStroke => {
            matches!(layer, SymbolLayer::SvgMarker(m) if m.stroke.is_some())
        }
        // Resolved by the label pass's own template (`crate::labels`).
        Property::LabelText
        | Property::LabelSize
        | Property::LabelColor
        | Property::LabelPriority
        | Property::LabelHaloColor
        | Property::LabelHaloWidth => false,
    }
}

/// A usable property value.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Value {
    Color(Color),
    /// Points: finite, and non-negative but for an offset.
    Length(f32),
    /// Degrees: finite.
    Angle(f32),
}

impl Value {
    /// `value` as a value of `property`'s kind, if it is a usable one: a
    /// colour `Color::from_hex` accepts, a finite angle, or a finite length,
    /// non-negative unless it is an offset (which goes either way).
    fn parse(property: Property, value: Option<&SlotValue>) -> Option<Value> {
        let signed = matches!(
            property,
            Property::StrokeOffset | Property::MarkerOffset | Property::SvgMarkerOffset
        );
        match (property.is_color(), value?) {
            (true, SlotValue::Text(s)) => Color::from_hex(s).ok().map(Value::Color),
            (false, SlotValue::Number(n)) if property == Property::KnockoutWidth => {
                carto_core::style::KnockoutSymbol::drawing_width(*n).map(Value::Length)
            }
            (false, SlotValue::Number(n))
                if matches!(
                    property,
                    Property::MarkerRotation | Property::SvgMarkerRotation
                ) =>
            {
                // Whole turns off first, so a large angle keeps its
                // precision in f32.
                n.is_finite()
                    .then(|| Value::Angle(n.rem_euclid(360.0) as f32))
            }
            (false, SlotValue::Number(n)) if n.is_finite() && (signed || *n >= 0.0) => {
                Some(Value::Length(*n as f32))
            }
            _ => None,
        }
    }
}

/// A rule's symbol prepared for per-feature resolution: its constants are
/// resolved once, and each [`Slot`] is applied on top, to the symbol layer
/// it indexes, from the feature's values. Unusable values (`NULL`, a
/// malformed colour, a negative width) keep the default and are counted for
/// [`report`](Self::report).
struct SymbolTemplate<'a> {
    slots: &'a [Slot],
    /// The index and asset of each SVG marker of the symbol, for
    /// [`asset_problems`](Self::asset_problems).
    svg_assets: Vec<(usize, String)>,
    base: ResolvedSymbol,
    /// Per slot: whether it indexes a symbol layer that has its property,
    /// as every slot of the rule's own compiled query does.
    active: Vec<bool>,
    /// Per slot: features with an unusable value, and the first such value.
    invalid: Vec<(usize, String)>,
    resolved: usize,
}

impl<'a> SymbolTemplate<'a> {
    fn new(symbol: &Symbol, slots: &'a [Slot], assets: &Assets) -> Self {
        Self::with_base(symbol, slots, ResolvedSymbol::constants(symbol, assets))
    }
    fn with_base(symbol: &Symbol, slots: &'a [Slot], base: ResolvedSymbol) -> Self {
        let active = slots
            .iter()
            .map(|slot| {
                symbol
                    .layers
                    .get(slot.layer)
                    .is_some_and(|layer| has_property(layer, slot.property))
            })
            .collect();
        SymbolTemplate {
            slots,
            svg_assets: symbol
                .layers
                .iter()
                .enumerate()
                .filter_map(|(i, l)| match l {
                    SymbolLayer::SvgMarker(m) => Some((i, m.asset.clone())),
                    _ => None,
                })
                .collect(),
            base,
            active,
            invalid: vec![(0, String::new()); slots.len()],
            resolved: 0,
        }
    }

    /// What is wrong with the assets of the symbol's SVG markers, one line
    /// per asset and problem, without the layer's name: a missing asset,
    /// one that is no SVG, and what of one is drawn simplified.
    fn asset_problems(&self) -> Vec<String> {
        let mut out = self
            .base
            .layers
            .iter()
            .filter_map(|layer| match layer {
                ResolvedLayer::Pattern(Err(e)) => Some(e.clone()),
                _ => None,
            })
            .collect::<Vec<_>>();
        for (i, asset) in &self.svg_assets {
            let Some(ResolvedLayer::SvgMarker(r)) = self.base.layers.get(*i) else {
                continue;
            };
            match r.symbol.as_deref() {
                None => out.push(format!("asset “{asset}” is not in the package")),
                Some(Err(e)) => out.push(format!("asset “{asset}” is not a usable SVG: {e}")),
                Some(Ok(symbol)) => out.extend(
                    symbol
                        .warnings
                        .iter()
                        .map(|w| format!("SVG marker “{asset}”: {w}")),
                ),
            }
        }
        out
    }

    /// The symbol for one feature, from its row's values (one per slot).
    /// Borrowed when no slot applies, so constant styles cost no copy.
    fn resolve(&mut self, values: &[Option<SlotValue>]) -> Cow<'_, ResolvedSymbol> {
        self.resolved += 1;
        if !self.active.contains(&true) {
            return Cow::Borrowed(&self.base);
        }
        let mut symbol = self.base.clone();
        let mut fallen_back = Vec::new();
        for (i, slot) in self.slots.iter().enumerate() {
            if !self.active[i] {
                continue;
            }
            let value = values.get(i).and_then(Option::as_ref);
            match Value::parse(slot.property, value) {
                Some(v) => symbol.set(slot.layer, slot.property, v),
                None => {
                    let (count, example) = &mut self.invalid[i];
                    if *count == 0 {
                        *example = example_value(value);
                    }
                    *count += 1;
                    fallen_back.push(slot);
                }
            }
        }
        for slot in fallen_back {
            symbol.stop_falls_back(slot.layer, slot.property);
        }
        Cow::Owned(symbol)
    }

    /// One warning per property that had unusable values, on one line
    /// whatever lines its SQL and the example value span.
    fn report(&self, layer_name: &str, rule_name: &str, warnings: &mut Vec<String>) {
        for (slot, (count, example)) in self.slots.iter().zip(&self.invalid) {
            if *count > 0 {
                let instead = match slot.property {
                    Property::FillGradientStop(_) => "the fill color",
                    Property::StrokeGradientStop(_) => "the stroke color",
                    _ => "the default",
                };
                warnings.push(format!(
                    "layer “{layer_name}”: {count} of {} features of rule “{rule_name}” got no \
                     usable {} from `{}` (e.g. {example}) and use {instead}",
                    self.resolved,
                    slot.property.label(),
                    sql_on_one_line(&slot.sql),
                ));
            }
        }
    }
}

/// What one display-list item of a feature is drawn with: one symbol layer,
/// or a fill and the stroke right above it, which one path item draws (fill,
/// then stroke) as well as two would, unless the stroke is smoothed or
/// offset and so follows another path than the fill.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Pass<'a> {
    fill: Option<&'a Paint>,
    stroke: Option<&'a LineSymbol>,
    marker: Option<PassMarker<'a>>,
    hatch: Option<&'a Hatch>,
    knockout: Option<(f32, f32)>,
}

/// The marker a [`Pass`] draws: a shape, or an SVG marker with its symbol.
#[derive(Debug, Clone, Copy, PartialEq)]
enum PassMarker<'a> {
    Shape(&'a Marker),
    Svg(&'a SvgMarker, &'a SvgSymbol),
}

impl PassMarker<'_> {
    fn placement(&self) -> MarkerPlacement {
        match self {
            PassMarker::Shape(m) => m.placement,
            PassMarker::Svg(m, _) => m.placement,
        }
    }

    fn reshape(&self, points: Vec<[f32; 2]>, closed: bool) -> Vec<[f32; 2]> {
        let (offset, smooth) = match self {
            Self::Shape(m) => (m.offset, m.smooth),
            Self::Svg(m, _) => (m.offset, m.smooth),
        };
        reshape_line(points, offset, smooth, closed)
    }

    /// How far the marker reaches from its anchor, at most.
    fn reach(&self) -> f32 {
        match self {
            PassMarker::Shape(m) => m.size + m.stroke.as_ref().map_or(0.0, |s| s.width.max(0.0)),
            // The box's half diagonal is under its longer side, its strokes
            // (rarely wider than the box) aside.
            PassMarker::Svg(m, _) => 2.0 * m.size,
        }
    }
}

/// The passes that draw `layers`, bottom to top.
fn passes(layers: &[ResolvedLayer]) -> Vec<Pass<'_>> {
    let mut out = Vec::with_capacity(layers.len());
    append_passes(layers, &mut out);
    out
}

fn append_passes<'a>(layers: &'a [ResolvedLayer], out: &mut Vec<Pass<'a>>) {
    let mut i = 0;
    while i < layers.len() {
        let pass = match (&layers[i], layers.get(i + 1)) {
            (ResolvedLayer::Fill(fill), Some(ResolvedLayer::Stroke(stroke)))
                if !stroke.reshapes() =>
            {
                i += 1;
                Pass {
                    fill: Some(fill),
                    stroke: Some(stroke),
                    ..Default::default()
                }
            }
            (ResolvedLayer::Fill(fill), _) => Pass {
                fill: Some(fill),
                ..Default::default()
            },
            (ResolvedLayer::Hatch(hatch), _) => Pass {
                hatch: Some(hatch),
                ..Default::default()
            },
            (ResolvedLayer::Pattern(Ok(fill)), _) => Pass {
                fill: Some(fill),
                ..Default::default()
            },
            (ResolvedLayer::Pattern(Err(_)), _) => {
                i += 1;
                continue;
            }
            (ResolvedLayer::Knockout { width, feather }, _) => Pass {
                knockout: width.map(|w| (w, *feather)),
                ..Default::default()
            },
            (ResolvedLayer::Stroke(stroke), _) => Pass {
                stroke: Some(stroke),
                ..Default::default()
            },
            (ResolvedLayer::Marker(marker), _) => Pass {
                marker: Some(PassMarker::Shape(marker)),
                ..Default::default()
            },
            (ResolvedLayer::SvgMarker(marker), _) => match marker.symbol.as_deref() {
                Some(Ok(symbol)) => Pass {
                    marker: Some(PassMarker::Svg(marker, symbol)),
                    ..Default::default()
                },
                // Missing or unreadable: reported once for the layer.
                _ => {
                    i += 1;
                    continue;
                }
            },
            // Drawn by the label pass.
            (ResolvedLayer::Label, _) => {
                i += 1;
                continue;
            }
        };
        out.push(pass);
        i += 1;
    }
}

/// Draw one feature with `layers`, one symbol layer (or merged fill and
/// stroke, see [`Pass`]) at a time over all of its parts. Polygons take
/// fills and strokes, lines strokes, and every geometry markers, where the
/// marker's placement puts them (`crate::markers`); a symbol layer that
/// does not apply to the geometry draws nothing.
fn push_geometry(
    group: &mut Group,
    geom: &Geometry<f64>,
    layers: &[ResolvedLayer],
    vp: &Viewport,
    fref: FeatureRef,
) {
    for pass in passes(layers) {
        push_pass(group, geom, &pass, vp, fref);
    }
}

fn push_pass(
    group: &mut Group,
    geom: &Geometry<f64>,
    pass: &Pass,
    vp: &Viewport,
    fref: FeatureRef,
) {
    match geom {
        Geometry::Point(p) => push_point(group, p, pass, vp, fref),
        Geometry::MultiPoint(mp) => {
            mp.0.iter()
                .for_each(|p| push_point(group, p, pass, vp, fref))
        }
        Geometry::LineString(ls) => push_lines(group, std::slice::from_ref(ls), pass, vp, fref),
        Geometry::MultiLineString(mls) => push_lines(group, &mls.0, pass, vp, fref),
        Geometry::Polygon(poly) => push_polygons(group, std::slice::from_ref(poly), pass, vp, fref),
        Geometry::MultiPolygon(mp) => push_polygons(group, &mp.0, pass, vp, fref),
        Geometry::GeometryCollection(gc) => {
            gc.0.iter()
                .for_each(|g| push_pass(group, g, pass, vp, fref))
        }
        Geometry::Line(l) => {
            let ls = LineString::from(vec![l.start, l.end]);
            push_lines(group, std::slice::from_ref(&ls), pass, vp, fref)
        }
        Geometry::Rect(r) => {
            let poly = r.to_polygon();
            push_polygons(group, std::slice::from_ref(&poly), pass, vp, fref)
        }
        Geometry::Triangle(t) => {
            let poly = t.to_polygon();
            push_polygons(group, std::slice::from_ref(&poly), pass, vp, fref)
        }
    }
}

fn ring_px(coords: &[Coord<f64>], vp: &Viewport) -> Vec<[f32; 2]> {
    coords
        .iter()
        .filter(|c| c.x.is_finite() && c.y.is_finite())
        .map(|c| vp.to_px(c.x, c.y))
        .collect()
}

/// The line a stroke draws along `points` (in points): smoothed, then
/// offset (`StrokeSymbol`).
fn reshape(points: Vec<[f32; 2]>, line: &LineSymbol, closed: bool) -> Vec<[f32; 2]> {
    reshape_line(points, line.offset, line.smooth, closed)
}

fn reshape_line(points: Vec<[f32; 2]>, offset: f32, smooth: u8, closed: bool) -> Vec<[f32; 2]> {
    if offset == 0.0 && smooth == 0 {
        return points;
    }
    let smoothed = chaikin(&points, smooth, closed);
    offset_polyline(&smoothed, offset, closed)
}

fn push_polygons(
    group: &mut Group,
    polys: &[Polygon<f64>],
    pass: &Pass,
    vp: &Viewport,
    fref: FeatureRef,
) {
    if let Some(marker) = pass.marker {
        let parts: Vec<Vec<Vec<[f32; 2]>>> = polys
            .iter()
            .map(|poly| {
                std::iter::once(poly.exterior())
                    .chain(poly.interiors())
                    .map(|ring| {
                        let points = ring_px(&ring.0, vp);
                        if marker.placement() == MarkerPlacement::Point {
                            points
                        } else {
                            marker.reshape(points, true)
                        }
                    })
                    .collect()
            })
            .collect();
        let anchors = match marker.placement() {
            MarkerPlacement::Point => largest_part_pole(&parts, vp).into_iter().collect(),
            _ => line_anchors(parts.iter().flatten(), marker, vp),
        };
        push_markers(group, marker, &anchors, fref);
        return;
    }
    if pass.fill.is_none()
        && pass.stroke.is_none()
        && pass.hatch.is_none()
        && pass.knockout.is_none()
    {
        return;
    }
    let mut path = Path {
        fill_rule: FillRule::EvenOdd,
        ..Default::default()
    };
    for poly in polys {
        for ring in std::iter::once(poly.exterior()).chain(poly.interiors()) {
            let points = ring_px(&ring.0, vp);
            // A merged fill and stroke never reshapes (`passes`); a stroke
            // alone draws the reshaped outline, the fill keeping its own.
            let points = match (pass.fill, pass.stroke) {
                (None, Some(line)) => reshape(points, line, true),
                _ => points,
            };
            path.add_ring(&points);
        }
    }
    if let Some((width, feather)) = pass.knockout {
        push_knockout(group, path, width, feather, fref);
        return;
    }
    if let Some(hatch) = pass.hatch {
        if let Some(bounds) = path.bounds() {
            let mut clipped = Group {
                clip: Some(path.clone()),
                ..Default::default()
            };
            if let Some(background) = hatch.background {
                clipped.push(Item::Path(PathItem {
                    path,
                    fill: Some(background.into()),
                    stroke: None,
                    feature: Some(fref),
                }));
            }
            clipped.push(Item::Path(PathItem {
                path: crate::hatch::lines(bounds, hatch.spacing, hatch.angle_deg, hatch.cross),
                fill: None,
                stroke: Some(Stroke::new(hatch.color, hatch.width)),
                feature: Some(fref),
            }));
            group.push(Item::Group(clipped));
        }
        return;
    }
    if !path.is_empty() {
        group.push(Item::Path(PathItem {
            path,
            fill: pass.fill.cloned(),
            stroke: pass.stroke.map(|l| l.stroke.clone()),
            feature: Some(fref),
        }));
    }
}

/// Storage can be admitted before the shared plain-line builder runs. A path
/// retains all parts, while projected point storage is reused between parts.
#[derive(Default)]
struct PlainLineBuffers {
    path: Path,
    points: Vec<[f32; 2]>,
}

fn plain_line_path(
    lines: &[LineString<f64>],
    vp: &Viewport,
    mut buffers: PlainLineBuffers,
) -> Path {
    for part in lines {
        buffers.points.clear();
        buffers.points.extend(
            part.0
                .iter()
                .filter(|c| c.x.is_finite() && c.y.is_finite())
                .map(|c| vp.to_px(c.x, c.y)),
        );
        buffers.path.add_polyline(&buffers.points);
    }
    buffers.path
}

fn knockout_applies(geom: &Geometry<f64>, width: f32) -> bool {
    match geom {
        Geometry::Point(_) | Geometry::MultiPoint(_) => false,
        Geometry::Line(_) | Geometry::LineString(_) | Geometry::MultiLineString(_) => width > 0.,
        Geometry::GeometryCollection(collection) => collection
            .0
            .iter()
            .all(|part| knockout_applies(part, width)),
        _ => true,
    }
}

fn push_knockout(group: &mut Group, path: Path, width: f32, feather: f32, feature: FeatureRef) {
    if path.is_empty() {
        return;
    }
    let mut erase = Group {
        knockout: true,
        ..Group::default()
    };
    if feather > 0.0 {
        erase.effects.push(carto_core::display_list::Effect::Blur {
            sigma: feather * 0.5,
        });
    }
    erase.push(Item::Path(PathItem {
        path,
        fill: (width == 0.0).then(|| Color::BLACK.into()),
        stroke: (width > 0.0).then(|| Stroke::new(Color::BLACK, width)),
        feature: Some(feature),
    }));
    group.push(Item::Group(erase));
}

fn push_line_path(group: &mut Group, path: Path, stroke: &Stroke, fref: FeatureRef) {
    if !path.is_empty() {
        group.push(Item::Path(PathItem {
            path,
            fill: None,
            stroke: Some(stroke.clone()),
            feature: Some(fref),
        }));
    }
}

fn push_lines(
    group: &mut Group,
    lines: &[LineString<f64>],
    pass: &Pass,
    vp: &Viewport,
    fref: FeatureRef,
) {
    if let Some(marker) = pass.marker {
        let parts: Vec<Vec<[f32; 2]>> = lines
            .iter()
            .map(|l| marker.reshape(ring_px(&l.0, vp), false))
            .collect();
        let anchors = match marker.placement() {
            // The midpoint of the longest part, as one marker per point.
            MarkerPlacement::Point => parts
                .iter()
                .max_by(|a, b| markers::length(a).total_cmp(&markers::length(b)))
                .and_then(|line| markers::midpoint(line))
                .map(|a| Anchor {
                    direction: 0.0,
                    ..a
                })
                .into_iter()
                .collect(),
            _ => line_anchors(parts.iter(), marker, vp),
        };
        push_markers(group, marker, &anchors, fref);
        return;
    }
    if let Some((width, feather)) = pass.knockout {
        if width > 0.0 {
            let path = plain_line_path(lines, vp, PlainLineBuffers::default());
            push_knockout(group, path, width, feather, fref);
        }
        return;
    }
    let Some(line) = pass.stroke else { return };
    if line.is_plain() {
        let path = plain_line_path(lines, vp, PlainLineBuffers::default());
        push_line_path(group, path, &line.stroke, fref);
        return;
    }
    let mut path = Path::new();
    let mut heads = Vec::new();
    for part in lines {
        let mut points = reshape(ring_px(&part.0, vp), line, false);
        if let Some(arrows) = &line.arrows {
            points = cut_arrow_heads(points, arrows, &line.stroke, &mut heads);
        }
        path.add_polyline(&points);
    }
    // A gradient spans the line's bounding box; a head, in a box of its
    // own, takes the line's colour where it sits instead.
    let line_bounds = path.bounds();
    push_line_path(group, path, &line.stroke, fref);
    for mut head in heads {
        if line.stroke.paint.gradient.is_some()
            && let Some([x0, y0, x1, y1]) = head.path.bounds()
        {
            let at = [(x0 + x1) / 2.0, (y0 + y1) / 2.0];
            let paint = solid_at(&line.stroke.paint, line_bounds, at);
            if let Some(fill) = &mut head.fill {
                *fill = paint.clone();
            }
            if let Some(stroke) = &mut head.stroke {
                stroke.paint = paint;
            }
        }
        group.push(Item::Path(PathItem {
            feature: Some(fref),
            ..head
        }));
    }
}

/// The solid colour `paint` has at `at` on an item whose path has
/// `bounds`: its gradient's colour there, or its colour when it has no
/// gradient that [applies](Gradient::applies_to). Colours between stops are
/// interpolated in sRGB, unpremultiplied, as the backends draw them.
fn solid_at(paint: &Paint, bounds: Option<[f32; 4]>, at: [f32; 2]) -> Paint {
    let Some(gradient) = paint.gradient_for(bounds) else {
        return Paint::from(paint.color);
    };
    let q = match (gradient.units, bounds) {
        (GradientUnits::Bounds, Some([x0, y0, x1, y1])) => {
            [(at[0] - x0) / (x1 - x0), (at[1] - y0) / (y1 - y0)]
        }
        _ => at,
    };
    let t = match gradient.kind {
        GradientKind::Linear { start, end } => {
            let d = [end[0] - start[0], end[1] - start[1]];
            let len2 = d[0] * d[0] + d[1] * d[1];
            if len2 > 0.0 {
                ((q[0] - start[0]) * d[0] + (q[1] - start[1]) * d[1]) / len2
            } else {
                0.0
            }
        }
        GradientKind::Radial { center, radius } if radius > 0.0 => {
            (q[0] - center[0]).hypot(q[1] - center[1]) / radius
        }
        GradientKind::Radial { .. } => 0.0,
    };
    Paint::from(stop_color(&gradient.stops, t.clamp(0.0, 1.0)))
}

/// The colour of `stops` (ascending, at least one) at `t`: the end colours
/// continue past the first and last stops.
fn stop_color(stops: &[GradientStop], t: f32) -> Color {
    let Some(i) = stops.iter().position(|s| s.offset >= t) else {
        return stops.last().map_or(Color::BLACK, |s| s.color);
    };
    if i == 0 {
        return stops[0].color;
    }
    let (a, b) = (stops[i - 1], stops[i]);
    let span = b.offset - a.offset;
    let f = if span > 0.0 {
        (t - a.offset) / span
    } else {
        1.0
    };
    let mix = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * f).round() as u8;
    Color {
        r: mix(a.color.r, b.color.r),
        g: mix(a.color.g, b.color.g),
        b: mix(a.color.b, b.color.b),
        a: mix(a.color.a, b.color.a),
    }
}

/// The arrow heads `arrows` asks for on the line `points`, added to `heads`
/// (without their feature), and the line to draw with them: a filled head
/// ([`Arrows::closed`]) takes its length off the line, so that the head's
/// tip is where the line ended; an open one, two stroked sides, leaves the
/// line as it is, running into its tip. A head is `size × width` long, but
/// no longer than the line (or half of it, with a head at each end), and
/// as wide at its base as it is long. A stroke that draws no line gets no
/// heads.
fn cut_arrow_heads(
    mut points: Vec<[f32; 2]>,
    arrows: &Arrows,
    stroke: &Stroke,
    heads: &mut Vec<PathItem>,
) -> Vec<[f32; 2]> {
    let count = usize::from(arrows.start) + usize::from(arrows.end);
    if count == 0 || points.len() < 2 || !stroke.is_drawn() {
        return points;
    }
    let total = length(&points);
    let head = (arrows.size as f32 * stroke.width).min(total / count as f32);
    if head.is_nan() || head <= 0.0 {
        return points;
    }
    let mut add_head = |points: &[[f32; 2]]| -> Option<Vec<[f32; 2]>> {
        // Its base is where the line is `head` from its end, so that the
        // head follows a curved end, not just its last (short) segment.
        let tip = *points.last()?;
        let (trimmed, base) = match trim_end(points, head) {
            Some(t) => t,
            None => (vec![points[0]], points[0]),
        };
        let corners = arrow_head(tip, [tip[0] - base[0], tip[1] - base[1]], head, head / 2.0);
        heads.push(if arrows.closed {
            PathItem {
                path: Path::polygon(&corners),
                fill: Some(stroke.paint.clone()),
                stroke: None,
                feature: None,
            }
        } else {
            PathItem {
                path: Path::polyline(&corners),
                fill: None,
                stroke: Some(Stroke {
                    dash: None,
                    ..stroke.clone()
                }),
                feature: None,
            }
        });
        Some(trimmed)
    };
    if arrows.end
        && let Some(trimmed) = add_head(&points)
        && arrows.closed
    {
        points = trimmed;
    }
    if arrows.start {
        points.reverse();
        if let Some(trimmed) = add_head(&points)
            && arrows.closed
        {
            points = trimmed;
        }
        points.reverse();
    }
    points
}

fn push_point(group: &mut Group, p: &Point<f64>, pass: &Pass, vp: &Viewport, fref: FeatureRef) {
    let Some(marker) = pass.marker else {
        return;
    };
    let at = vp.to_px(p.x(), p.y());
    push_markers(group, marker, &[Anchor { at, direction: 0.0 }], fref);
}

/// One marker per anchor, turned by the marker's rotation and, when an
/// interval placement aligns it, by the line's direction: a path item for
/// a shape, a group of the symbol's path items for an SVG marker, each
/// path carrying the feature.
fn push_markers(group: &mut Group, marker: PassMarker, anchors: &[Anchor], fref: FeatureRef) {
    let align = matches!(
        marker.placement(),
        MarkerPlacement::Interval { align: true, .. }
    );
    let turn = |anchor: &Anchor| if align { anchor.direction } else { 0.0 };
    match marker {
        PassMarker::Shape(marker) => {
            for anchor in anchors {
                let rotation = marker.rotation + turn(anchor);
                group.push(Item::Path(PathItem {
                    path: marker_path(marker.shape, anchor.at, marker.size, rotation),
                    fill: Some(marker.fill.clone()),
                    stroke: marker.stroke.clone(),
                    feature: Some(fref),
                }));
            }
        }
        PassMarker::Svg(marker, symbol) => {
            if marker.size.is_nan() || marker.size <= 0.0 {
                return;
            }
            for anchor in anchors {
                let rotation = marker.rotation + turn(anchor);
                let items = symbol
                    .place(anchor.at, marker.size, rotation, marker.fill, marker.stroke)
                    .map(|p| {
                        Item::Path(PathItem {
                            path: p.path,
                            fill: p.fill.map(Paint::from),
                            stroke: p.stroke.map(|s| Stroke {
                                paint: s.color.into(),
                                width: s.width,
                                cap: s.cap,
                                join: s.join,
                                dash: s.dash,
                            }),
                            feature: Some(fref),
                        })
                    })
                    .collect::<Vec<_>>();
                if !items.is_empty() {
                    group.push(Item::Group(Group {
                        items,
                        ..Group::default()
                    }));
                }
            }
        }
    }
}

/// Where vertex and interval placements put markers on `lines` (lines, or
/// polygon rings), in pixels; only those within the area the scene reads
/// around the view ([`query_rect`]), grown by the marker, are made.
fn line_anchors<'a>(
    lines: impl Iterator<Item = &'a Vec<[f32; 2]>>,
    marker: PassMarker,
    vp: &Viewport,
) -> Vec<Anchor> {
    let (w, h) = (vp.width_px as f32, vp.height_px as f32);
    let reach = marker.reach();
    let clip = [-w - reach, -h - reach, 2.0 * w + reach, 2.0 * h + reach];
    let mut out = Vec::new();
    for line in lines {
        match marker.placement() {
            MarkerPlacement::Vertices => out.extend(markers::vertices(line, &clip)),
            MarkerPlacement::Interval {
                spacing, offset, ..
            } => out.extend(markers::along(line, spacing as f32, offset as f32, &clip)),
            MarkerPlacement::Point => {}
        }
    }
    out
}

/// The pole of inaccessibility of the largest of `parts` (each its exterior
/// ring, then its holes) within the view, where a polygon's point-placed
/// marker goes, as the label pass places a polygon's label.
///
/// The rings are clipped to the view first: polylabel's cost grows with the
/// polygon's size in pixels, and a country or a lake at street scale is
/// 1e7 px across, which would take seconds on every scene build. Clipped,
/// the pole also lands on the visible part rather than off screen.
fn largest_part_pole(parts: &[Vec<Vec<[f32; 2]>>], vp: &Viewport) -> Option<Anchor> {
    let view = [0.0, 0.0, vp.width_px as f32, vp.height_px as f32];
    let area = |rings: &Vec<Vec<[f32; 2]>>| {
        let mut rings = rings.iter().map(|r| carto_labels::ring_area(r));
        let outer = rings.next().unwrap_or(0.0);
        outer - rings.sum::<f32>()
    };
    let rings = parts
        .iter()
        .filter_map(|part| {
            let (exterior, holes) = part.split_first()?;
            let exterior = carto_labels::clip_ring(exterior, &view);
            if exterior.len() < 3 {
                return None;
            }
            let mut rings = vec![exterior];
            rings.extend(
                holes
                    .iter()
                    .map(|hole| carto_labels::clip_ring(hole, &view))
                    .filter(|hole| hole.len() >= 3),
            );
            Some(rings)
        })
        .max_by(|a, b| area(a).total_cmp(&area(b)))?;
    let at = carto_labels::pole(&rings)?;
    Some(Anchor { at, direction: 0.0 })
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::{FillSymbol, MarkerShape, MarkerSymbol};

    fn sql<T>(s: &str) -> Expr<T> {
        Expr::Sql { sql: s.into() }
    }

    fn slot(layer: usize, property: Property) -> Slot {
        Slot {
            layer,
            property,
            sql: "x".into(),
        }
    }

    fn text(s: &str) -> Option<SlotValue> {
        Some(SlotValue::Text(s.into()))
    }

    const RED: Color = Color::rgb(255, 0, 0);

    #[test]
    fn hatch_clips_holes_and_preserves_feature_identity() {
        let style = carto_core::VectorStyle::from_json(
            r##"{"rules":[{"name":"hatch","symbol":{"layers":[
            {"type":"hatch","color":"#000","width":1,"spacing":4,"angle_deg":45,"background":"#f00"}
        ]}}]}"##,
        )
        .unwrap();
        let resolved = ResolvedSymbol::constants(&style.rules[0].symbol, &Assets::new());
        let poly = Polygon::new(
            LineString::from(vec![(0., 0.), (20., 0.), (20., 20.), (0., 20.), (0., 0.)]),
            vec![LineString::from(vec![
                (5., 5.),
                (15., 5.),
                (15., 15.),
                (5., 15.),
                (5., 5.),
            ])],
        );
        let vp = Viewport::fit(Bbox::new(0., 0., 20., 20.), 20, 20);
        let fref = FeatureRef {
            layer: carto_core::LayerId::new(),
            feature_id: 42,
        };
        let mut group = Group::default();
        push_geometry(
            &mut group,
            &Geometry::Polygon(poly),
            &resolved.layers,
            &vp,
            fref,
        );
        let Item::Group(clip) = &group.items[0] else {
            panic!("one clipped group per feature")
        };
        assert!(clip.id.is_none());
        assert_eq!(clip.clip.as_ref().unwrap().fill_rule, FillRule::EvenOdd);
        for item in &clip.items {
            let Item::Path(p) = item else { panic!() };
            assert_eq!(p.feature, Some(fref));
        }
        let [_, Item::Path(hatches)] = &clip.items[..] else {
            panic!("background and hatches")
        };
        assert_eq!(
            hatches.path.commands.len(),
            18,
            "nine lines at 4 pt spacing"
        );
        assert_eq!(hatches.stroke.as_ref().unwrap().width, 1.0);
        let pixels = crate::raster::render_rgba(
            &DisplayList {
                root: group,
                ..Default::default()
            },
            20,
            20,
            Some(Color::WHITE),
        )
        .unwrap();
        assert_eq!(
            &pixels[(10 * 20 + 10) * 4..(10 * 20 + 11) * 4],
            &[255, 255, 255, 255]
        );
        assert_ne!(
            &pixels[(2 * 20 + 2) * 4..(2 * 20 + 3) * 4],
            &[255, 255, 255, 255]
        );
        assert!(
            pixels[(18 * 20 + 1) * 4] < 100,
            "the black diagonal is drawn over the red background"
        );
    }

    #[test]
    fn templates_apply_slot_values_over_constants() {
        let symbol = Symbol {
            layers: vec![
                SymbolLayer::Fill(FillSymbol {
                    color: sql("ramp"),
                    gradient: None,
                }),
                SymbolLayer::Stroke(StrokeSymbol {
                    color: RED.into(),
                    width: sql("w"),
                    dash: Some(vec![2.0, 1.0]),
                    ..Default::default()
                }),
            ],
        };
        let slots = [slot(0, Property::FillColor), slot(1, Property::StrokeWidth)];
        let mut template = SymbolTemplate::new(&symbol, &slots, &Assets::new());

        let a = template
            .resolve(&[text("#21908c"), Some(SlotValue::Number(2.5))])
            .into_owned();
        assert_eq!(fill(&a, 0), &Paint::from(Color::rgb(0x21, 0x90, 0x8c)));
        let outline = stroke(&a, 1);
        assert_eq!((outline.paint.color, outline.width), (RED, 2.5));
        assert_eq!(outline.dash, Some(vec![2.0, 1.0]), "constants are kept");

        // Unusable values keep the defaults and are reported once per property.
        let b = template
            .resolve(&[None, Some(SlotValue::Number(-1.0))])
            .into_owned();
        assert_eq!(fill(&b, 0), &Paint::from(DEFAULT_FILL));
        assert_eq!(stroke(&b, 1).width, DEFAULT_STROKE_WIDTH as f32);
        let c = template
            .resolve(&[text("teal"), Some(SlotValue::Number(f64::NAN))])
            .into_owned();
        assert_eq!(fill(&c, 0), &Paint::from(DEFAULT_FILL));
        template.resolve(&[text("#fff"), Some(SlotValue::Number(0.0))]);
        // Table data, not just style JSON: a multibyte character where a
        // byte-wise parser would split it is unusable, not a panic.
        let d = template
            .resolve(&[text("#aéaaa"), Some(SlotValue::Number(1.0))])
            .into_owned();
        assert_eq!(fill(&d, 0), &Paint::from(DEFAULT_FILL));

        let mut warnings = Vec::new();
        template.report("Countries", "pop", &mut warnings);
        assert_eq!(
            warnings,
            [
                "layer “Countries”: 3 of 5 features of rule “pop” got no usable fill color \
                 from `x` (e.g. NULL) and use the default",
                "layer “Countries”: 2 of 5 features of rule “pop” got no usable stroke width \
                 from `x` (e.g. -1) and use the default",
            ]
        );
    }

    #[test]
    fn templates_without_slots_are_the_constants() {
        let symbol = carto_core::VectorStyle::default_point().rules[0]
            .symbol
            .clone();
        let mut template = SymbolTemplate::new(&symbol, &[], &Assets::new());
        assert!(
            matches!(template.resolve(&[]), Cow::Borrowed(_)),
            "constant styles are not copied per feature"
        );
        let r = template.resolve(&[]).into_owned();
        let marker = marker(&r, 0);
        assert_eq!(marker.size, 6.0);
        assert_eq!(marker.fill.color, Color::rgb(0xe5, 0x39, 0x35));
        let mut warnings = Vec::new();
        template.report("Places", "default", &mut warnings);
        assert!(warnings.is_empty());
    }

    /// A warning is one line even when the style's SQL spans several, as
    /// a `CASE` often does, or the unusable value has a line break.
    #[test]
    fn unusable_value_warnings_are_one_line() {
        let case = "CASE WHEN pop > 10 THEN '#ff0000'\n\
                    \t WHEN pop > 5\r\n  THEN '#00ff00' END\n";
        let symbol = Symbol {
            layers: vec![
                SymbolLayer::Fill(FillSymbol {
                    color: sql(case),
                    gradient: None,
                }),
                SymbolLayer::Stroke(StrokeSymbol {
                    color: sql("c"),
                    width: 1.0.into(),
                    ..Default::default()
                }),
            ],
        };
        let slots = [
            Slot {
                layer: 0,
                property: Property::FillColor,
                sql: case.into(),
            },
            Slot {
                layer: 1,
                property: Property::StrokeColor,
                sql: "  name ||\n  '#'  ".into(),
            },
        ];
        let mut template = SymbolTemplate::new(&symbol, &slots, &Assets::new());
        template.resolve(&[None, text("Graz\n#\u{2028}\u{7}")]);
        let mut warnings = Vec::new();
        template.report("Places", "default", &mut warnings);
        assert_eq!(
            warnings,
            [
                "layer “Places”: 1 of 1 features of rule “default” got no usable fill color \
                 from `CASE WHEN pop > 10 THEN '#ff0000' WHEN pop > 5 THEN '#00ff00' END` \
                 (e.g. NULL) and use the default",
                "layer “Places”: 1 of 1 features of rule “default” got no usable stroke color \
                 from `name || '#'` (e.g. “Graz\\n#\\u{2028}\\u{7}”) and use the default",
            ]
        );
        for w in &warnings {
            assert_eq!(w.lines().count(), 1, "{w}");
        }
    }

    /// Stop colours from SQL vary per feature; an unusable one takes the
    /// feature's fill colour (itself perhaps from SQL), with one warning
    /// that names the stop.
    #[test]
    fn gradient_stops_resolve_per_feature_and_fall_back_to_the_colour() {
        use carto_core::display_list::{GradientKind, GradientUnits};
        use carto_core::{GradientShape, GradientSpec, StopSpec};
        let symbol = Symbol {
            layers: vec![
                SymbolLayer::Fill(FillSymbol {
                    color: sql("fill"),
                    gradient: Some(GradientSpec {
                        kind: GradientShape::Linear { angle_deg: 90.0 },
                        stops: vec![
                            StopSpec {
                                offset: 0.0,
                                color: Color::WHITE.into(),
                            },
                            StopSpec {
                                offset: 1.0,
                                color: sql("CASE WHEN name_len > 10 THEN '#0d47a1' END"),
                            },
                        ],
                    }),
                }),
                SymbolLayer::Stroke(StrokeSymbol {
                    gradient: Some(GradientSpec {
                        kind: GradientShape::Radial,
                        stops: vec![
                            StopSpec {
                                offset: 0.25,
                                color: sql("s"),
                            },
                            StopSpec {
                                offset: 0.75,
                                color: RED.into(),
                            },
                        ],
                    }),
                    ..StrokeSymbol::default()
                }),
            ],
        };
        let slots = [
            slot(0, Property::FillColor),
            Slot {
                sql: "CASE WHEN name_len > 10\n THEN '#0d47a1' END".into(),
                ..slot(0, Property::FillGradientStop(1))
            },
            slot(1, Property::StrokeGradientStop(0)),
        ];
        let mut template = SymbolTemplate::new(&symbol, &slots, &Assets::new());
        let stops = |p: &Paint| -> Vec<(f32, Color)> {
            let g = p.gradient.as_ref().expect("a gradient");
            g.stops.iter().map(|s| (s.offset, s.color)).collect()
        };

        let long = template
            .resolve(&[text("#90caf9"), text("#0d47a1"), text("#00ff00")])
            .into_owned();
        let f = fill(&long, 0);
        assert_eq!(f.color, Color::rgb(0x90, 0xca, 0xf9));
        assert_eq!(
            stops(f),
            [(0.0, Color::WHITE), (1.0, Color::rgb(0x0d, 0x47, 0xa1))]
        );
        let g = f.gradient.as_ref().unwrap();
        assert_eq!(g.units, GradientUnits::Bounds);
        assert!(matches!(g.kind, GradientKind::Linear { start, end }
            if start == [0.5, 1.0] && end[1].abs() < 1e-6));
        let s = &stroke(&long, 1).paint;
        assert_eq!(s.color, Color::BLACK);
        assert_eq!(stops(s), [(0.25, Color::rgb(0, 255, 0)), (0.75, RED)]);
        assert!(matches!(
            s.gradient.as_ref().unwrap().kind,
            GradientKind::Radial { .. }
        ));

        // A short name: the CASE gives NULL, and the stop takes this
        // feature's fill colour.
        let short = template
            .resolve(&[text("#123456"), None, text("not a colour")])
            .into_owned();
        assert_eq!(
            stops(fill(&short, 0)),
            [(0.0, Color::WHITE), (1.0, Color::rgb(0x12, 0x34, 0x56))]
        );
        assert_eq!(stops(&stroke(&short, 1).paint)[0], (0.25, Color::BLACK));
        template.resolve(&[text("#123456"), None, text("#000")]);

        let mut warnings = Vec::new();
        template.report("Lakes", "l", &mut warnings);
        assert_eq!(
            warnings,
            [
                "layer “Lakes”: 2 of 3 features of rule “l” got no usable fill gradient stop 2 \
                 color from `CASE WHEN name_len > 10 THEN '#0d47a1' END` (e.g. NULL) and use \
                 the fill color",
                "layer “Lakes”: 1 of 3 features of rule “l” got no usable stroke gradient stop 1 \
                 color from `x` (e.g. “not a colour”) and use the stroke color",
            ]
        );

        // Constants alone: the stops are resolved once, an SQL stop at the
        // layer's colour until a feature sets it.
        let constants = ResolvedSymbol::constants(&symbol, &Assets::new());
        assert_eq!(
            stops(fill(&constants, 0)),
            [(0.0, Color::WHITE), (1.0, DEFAULT_FILL)]
        );
        // A stop slot for a stop the gradient does not have is ignored.
        assert!(!has_property(
            &symbol.layers[0],
            Property::FillGradientStop(2)
        ));
        assert!(!has_property(
            &symbol.layers[0],
            Property::StrokeGradientStop(0)
        ));
        assert!(has_property(
            &symbol.layers[1],
            Property::StrokeGradientStop(1)
        ));
    }

    #[test]
    fn slot_values_go_to_the_layer_they_index() {
        // Two fills, both drawn: a value for the first leaves the second alone.
        let symbol = Symbol {
            layers: vec![
                SymbolLayer::Fill(FillSymbol {
                    color: sql("a"),
                    gradient: None,
                }),
                SymbolLayer::Fill(FillSymbol {
                    color: RED.into(),
                    gradient: None,
                }),
                SymbolLayer::Marker(MarkerSymbol {
                    shape: MarkerShape::Circle,
                    size: sql("s"),
                    fill: Color::WHITE.into(),
                    stroke: Some(StrokeSymbol {
                        color: sql("c"),
                        width: 2.0.into(),
                        ..Default::default()
                    }),
                    rotation: sql("r"),
                    placement: MarkerPlacement::Point,
                    offset: 0.0.into(),
                    smooth: 0,
                }),
            ],
        };
        let slots = [
            slot(0, Property::FillColor),
            slot(2, Property::MarkerSize),
            slot(2, Property::MarkerStrokeColor),
        ];
        let mut template = SymbolTemplate::new(&symbol, &slots, &Assets::new());
        let r = template
            .resolve(&[
                text("#000000"),
                Some(SlotValue::Number(9.0)),
                text("#00ff00"),
            ])
            .into_owned();
        assert_eq!(fill(&r, 0), &Paint::from(Color::BLACK));
        assert_eq!(fill(&r, 1), &Paint::from(RED));
        let m = marker(&r, 2);
        assert_eq!(m.size, 9.0);
        assert_eq!(
            m.stroke.as_ref().unwrap().paint.color,
            Color::rgb(0, 255, 0)
        );

        // A slot that does not match its layer (not one `compile` makes) is
        // ignored rather than written into another layer.
        let stray = [slot(1, Property::StrokeWidth), slot(7, Property::FillColor)];
        let mut template = SymbolTemplate::new(&symbol, &stray, &Assets::new());
        let r = template
            .resolve(&[Some(SlotValue::Number(3.0)), text("#000000")])
            .into_owned();
        assert_eq!(r, ResolvedSymbol::constants(&symbol, &Assets::new()));
        let mut warnings = Vec::new();
        template.report("Places", "default", &mut warnings);
        assert!(warnings.is_empty());
    }

    fn fill_layer(c: Color) -> ResolvedLayer {
        ResolvedLayer::Fill(Paint::from(c))
    }

    fn stroke_layer(width: f32) -> ResolvedLayer {
        ResolvedLayer::Stroke(LineSymbol {
            stroke: Stroke::new(Color::BLACK, width),
            offset: 0.0,
            smooth: 0,
            arrows: None,
        })
    }

    fn marker_layer(size: f32) -> ResolvedLayer {
        placed_marker(MarkerShape::Circle, size, MarkerPlacement::Point)
    }

    fn placed_marker(shape: MarkerShape, size: f32, placement: MarkerPlacement) -> ResolvedLayer {
        ResolvedLayer::Marker(Marker {
            shape,
            size,
            fill: Paint::from(RED),
            stroke: None,
            rotation: 0.0,
            placement,
            offset: 0.0,
            smooth: 0,
        })
    }

    /// The paths `layers` draws for `geom` in a 200 × 100 view of 100 × 50
    /// map units (2 px per unit, y down).
    fn drawn_paths(geom: &Geometry<f64>, layers: &[ResolvedLayer]) -> Vec<PathItem> {
        let vp = Viewport::fit(Bbox::new(0.0, 0.0, 100.0, 50.0), 200, 100);
        let fref = FeatureRef {
            layer: carto_core::LayerId::new(),
            feature_id: 7,
        };
        let mut group = Group::default();
        push_geometry(&mut group, geom, layers, &vp, fref);
        group
            .items
            .into_iter()
            .map(|item| match item {
                Item::Path(p) => {
                    assert_eq!(p.feature, Some(fref), "markers carry their feature");
                    p
                }
                other => panic!("not a path: {other:?}"),
            })
            .collect()
    }

    fn centre(p: &PathItem) -> [f32; 2] {
        let b = p.path.bounds().unwrap();
        [(b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0]
    }

    fn close(a: [f32; 2], b: [f32; 2]) -> bool {
        (a[0] - b[0]).abs() < 0.5 && (a[1] - b[1]).abs() < 0.5
    }

    /// A polygon's point-placed marker goes on its part in view, and a
    /// polygon millions of pixels across (a country at street scale) costs
    /// no more than one that fits: its rings are clipped to the view before
    /// the pole is found, as the label pass does (unclipped, polylabel took
    /// seconds here).
    #[test]
    fn polygon_markers_at_deep_zoom_go_on_the_part_in_view() {
        // A 2000-gon of radius `r` map units round `centre`; the view is
        // 0..100 × 0..50 units, 200 × 100 px.
        let disc = |centre: (f64, f64), r: f64| {
            let n = 2000;
            let ring: Vec<(f64, f64)> = (0..=n)
                .map(|i| {
                    let a = std::f64::consts::TAU * f64::from(i) / f64::from(n);
                    (centre.0 + r * a.cos(), centre.1 + r * a.sin())
                })
                .collect();
            Geometry::Polygon(Polygon::new(LineString::from(ring), vec![]))
        };
        let pole_of = |geom: &Geometry<f64>| {
            let start = std::time::Instant::now();
            let drawn = drawn_paths(geom, &[marker_layer(4.0)]);
            let elapsed = start.elapsed();
            assert!(elapsed.as_secs_f64() < 1.0, "took {elapsed:?}");
            assert_eq!(drawn.len(), 1);
            centre(&drawn[0])
        };

        // 2e7 px across, covering the view, its centre 1e7 px to the right:
        // the marker is as far from the view's edges as can be (on its
        // midline, any x from 50 to 150 px), not at the polygon's pole.
        let c = pole_of(&disc((5e6, 25.0), 5e6));
        assert!(
            (49.5..=150.5).contains(&c[0]) && (c[1] - 50.0).abs() < 0.5,
            "{c:?}"
        );
        // Its edge through the middle of the view: on the left half, in view.
        let c = pole_of(&disc((-5e6, 25.0), 5e6 + 50.0));
        assert!(
            (0.0..100.0).contains(&c[0]) && (0.0..=100.0).contains(&c[1]),
            "{c:?}"
        );
        // Wholly out of view: no marker.
        let off = drawn_paths(&disc((5e6, 25.0), 1e3), &[marker_layer(4.0)]);
        assert!(off.is_empty(), "{off:?}");
    }

    /// A marker's shape is drawn (a square was drawn as a circle), turned
    /// by its rotation.
    #[test]
    fn markers_draw_their_shape_and_rotation() {
        let point = Geometry::Point(Point::new(50.0, 25.0));
        let square = drawn_paths(
            &point,
            &[placed_marker(
                MarkerShape::Square,
                8.0,
                MarkerPlacement::Point,
            )],
        );
        assert_eq!(square.len(), 1);
        assert_eq!(
            square[0].path,
            marker_path(MarkerShape::Square, [100.0, 50.0], 8.0, 0.0)
        );
        assert_ne!(square[0].path, Path::circle(100.0, 50.0, 4.0));
        let mut turned = placed_marker(MarkerShape::Triangle, 8.0, MarkerPlacement::Point);
        if let ResolvedLayer::Marker(m) = &mut turned {
            m.rotation = 90.0;
        }
        let triangle = drawn_paths(&point, &[turned]);
        assert_eq!(
            triangle[0].path,
            marker_path(MarkerShape::Triangle, [100.0, 50.0], 8.0, 90.0)
        );
    }

    /// Markers on lines and polygons: point placement at a line's
    /// midpoint and a polygon's pole, vertex placement at every vertex,
    /// interval placement along lines and rings, turned to the line when
    /// aligned.
    #[test]
    fn markers_go_on_lines_and_polygons_by_placement() {
        // 100 px right, then 40 px down (y up in the map).
        let line = Geometry::LineString(LineString::from(vec![
            (10.0, 40.0),
            (60.0, 40.0),
            (60.0, 20.0),
        ]));
        let mid = drawn_paths(&line, &[marker_layer(4.0)]);
        assert_eq!(mid.len(), 1);
        assert!(
            close(centre(&mid[0]), [90.0, 20.0]),
            "{:?}",
            centre(&mid[0])
        );

        let vertices = drawn_paths(
            &line,
            &[placed_marker(
                MarkerShape::X,
                4.0,
                MarkerPlacement::Vertices,
            )],
        );
        let at: Vec<_> = vertices.iter().map(centre).collect();
        assert_eq!(at.len(), 3);
        assert!(
            close(at[0], [20.0, 20.0]) && close(at[2], [120.0, 60.0]),
            "{at:?}"
        );

        let interval = |align| MarkerPlacement::Interval {
            spacing: 12.0,
            align,
            offset: 0.0,
        };
        // 140 px of line: markers at 0, 12, … 132.
        let ticks = drawn_paths(
            &line,
            &[placed_marker(MarkerShape::Bar, 6.0, interval(true))],
        );
        assert_eq!(ticks.len(), 12);
        let size = |p: &PathItem| {
            let b = p.path.bounds().unwrap();
            [b[2] - b[0], b[3] - b[1]]
        };
        // Across the line: upright on the horizontal run, lying on the
        // vertical one.
        assert!(close(size(&ticks[0]), [1.5, 6.0]), "{:?}", size(&ticks[0]));
        assert!(
            close(size(&ticks[11]), [6.0, 1.5]),
            "{:?}",
            size(&ticks[11])
        );
        let unaligned = drawn_paths(
            &line,
            &[placed_marker(MarkerShape::Bar, 6.0, interval(false))],
        );
        assert!(close(size(&unaligned[11]), [1.5, 6.0]));

        // A square ring with a hole; a second, smaller part.
        let ring = |x0: f64, y0: f64, s: f64| {
            LineString::from(vec![
                (x0, y0),
                (x0 + s, y0),
                (x0 + s, y0 + s),
                (x0, y0 + s),
                (x0, y0),
            ])
        };
        let polygons = Geometry::MultiPolygon(
            vec![
                Polygon::new(ring(70.0, 0.0, 5.0), vec![]),
                Polygon::new(ring(10.0, 10.0, 30.0), vec![ring(11.0, 11.0, 4.0)]),
            ]
            .into(),
        );
        let pole = drawn_paths(&polygons, &[marker_layer(4.0)]);
        assert_eq!(pole.len(), 1, "one marker, in the largest part");
        let c = centre(&pole[0]);
        assert!(
            (20.0..=80.0).contains(&c[0]) && (20.0..=80.0).contains(&c[1]),
            "{c:?}"
        );
        let corners = drawn_paths(
            &polygons,
            &[placed_marker(
                MarkerShape::Diamond,
                2.0,
                MarkerPlacement::Vertices,
            )],
        );
        assert_eq!(corners.len(), 12, "four per ring, holes included");
        // Every 12 px round the small part's 40 px ring (4), the large
        // part's 240 px one (20, its start marked once) and the hole's 32 px
        // one (3).
        let along = drawn_paths(
            &polygons,
            &[placed_marker(MarkerShape::Star, 2.0, interval(true))],
        );
        assert_eq!(along.len(), 4 + 20 + 3);
        // A point takes one marker whatever the placement.
        let point = Geometry::Point(Point::new(5.0, 5.0));
        assert_eq!(
            drawn_paths(
                &point,
                &[placed_marker(MarkerShape::Star, 2.0, interval(true))]
            )
            .len(),
            1
        );
    }

    /// Rotation from SQL: any finite angle, negative ones included; a
    /// `NULL` keeps the constant's default and is reported.
    #[test]
    fn rotation_reads_sql() {
        let symbol = Symbol {
            layers: vec![SymbolLayer::Marker(MarkerSymbol {
                rotation: sql("bearing"),
                ..MarkerSymbol::new(MarkerShape::Triangle, 6.0.into(), RED.into())
            })],
        };
        let slots = [slot(0, Property::MarkerRotation)];
        let mut t = SymbolTemplate::new(&symbol, &slots, &Assets::new());
        let rotation = |s: &ResolvedSymbol| match &s.layers[0] {
            ResolvedLayer::Marker(m) => m.rotation,
            other => panic!("{other:?}"),
        };
        assert_eq!(
            rotation(&t.resolve(&[Some(SlotValue::Number(-45.0))])),
            315.0
        );
        assert_eq!(
            rotation(&t.resolve(&[Some(SlotValue::Number(720.0 + 30.0))])),
            30.0
        );
        assert_eq!(rotation(&t.resolve(&[None])), 0.0);
        let mut warnings = Vec::new();
        t.report("l", "r", &mut warnings);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("marker rotation"), "{warnings:?}");
    }

    /// Each pass as (fill, stroke width, marker size).
    fn pass_summary(layers: &[ResolvedLayer]) -> Vec<(Option<Color>, Option<f32>, Option<f32>)> {
        passes(layers)
            .iter()
            .map(|p| {
                (
                    p.fill.map(|f| f.color),
                    p.stroke.map(|s| s.stroke.width),
                    p.marker.map(|m| match m {
                        PassMarker::Shape(m) => m.size,
                        PassMarker::Svg(m, _) => m.size,
                    }),
                )
            })
            .collect()
    }

    #[test]
    fn a_fill_merges_with_the_stroke_right_above_it() {
        let white = Color::WHITE;
        assert_eq!(
            pass_summary(&[fill_layer(RED), stroke_layer(1.0)]),
            [(Some(RED), Some(1.0), None)],
            "the default polygon symbol stays one item per feature"
        );
        // A stroke under a fill, two strokes (a casing), a fill on a fill:
        // one pass per layer, in order.
        assert_eq!(
            pass_summary(&[
                stroke_layer(6.0),
                stroke_layer(4.0),
                fill_layer(RED),
                fill_layer(white),
                stroke_layer(1.0),
                marker_layer(5.0),
                fill_layer(RED),
            ]),
            [
                (None, Some(6.0), None),
                (None, Some(4.0), None),
                (Some(RED), None, None),
                (Some(white), Some(1.0), None),
                (None, None, Some(5.0)),
                (Some(RED), None, None),
            ]
        );
        assert!(passes(&[]).is_empty());
    }

    /// Every symbol layer draws, bottom to top, whatever its kind: a stroke
    /// under a fill is no longer drawn over it, and both strokes of a casing
    /// draw.
    #[test]
    fn features_draw_every_symbol_layer_in_order() {
        let vp = Viewport::fit(Bbox::new(0.0, 0.0, 100.0, 50.0), 200, 100);
        let fref = FeatureRef {
            layer: carto_core::LayerId::new(),
            feature_id: 1,
        };
        let square = Geometry::Polygon(Polygon::new(
            LineString::from(vec![(10.0, 10.0), (40.0, 10.0), (40.0, 40.0), (10.0, 10.0)]),
            vec![],
        ));
        let road = Geometry::LineString(LineString::from(vec![(0.0, 0.0), (90.0, 40.0)]));
        let place = Geometry::MultiPoint(vec![Point::new(5.0, 5.0), Point::new(9.0, 9.0)].into());
        let layers = [
            stroke_layer(6.0),
            fill_layer(RED),
            stroke_layer(4.0),
            marker_layer(5.0),
        ];
        let drawn = |geom: &Geometry<f64>| {
            let mut group = Group::default();
            push_geometry(&mut group, geom, &layers, &vp, fref);
            group
                .items
                .iter()
                .map(|item| match item {
                    Item::Path(p) => (
                        p.fill.as_ref().map(|f| f.color),
                        p.stroke.as_ref().map(|s| s.width),
                    ),
                    other => panic!("not a path: {other:?}"),
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            drawn(&square),
            [(None, Some(6.0)), (Some(RED), Some(4.0)), (Some(RED), None)],
            "polygons take fills and strokes, merging a fill with the stroke above it, and \
             a marker"
        );
        assert_eq!(
            drawn(&road),
            [(None, Some(6.0)), (None, Some(4.0)), (Some(RED), None)],
            "lines take strokes and a marker"
        );
        assert_eq!(
            drawn(&place),
            [(Some(RED), None), (Some(RED), None)],
            "points take markers, one per part"
        );
    }

    fn fill(r: &ResolvedSymbol, i: usize) -> &Paint {
        match &r.layers[i] {
            ResolvedLayer::Fill(p) => p,
            other => panic!("layer {i} is not a fill: {other:?}"),
        }
    }

    fn stroke(r: &ResolvedSymbol, i: usize) -> &Stroke {
        match &r.layers[i] {
            ResolvedLayer::Stroke(s) => &s.stroke,
            other => panic!("layer {i} is not a stroke: {other:?}"),
        }
    }

    fn marker(r: &ResolvedSymbol, i: usize) -> &Marker {
        match &r.layers[i] {
            ResolvedLayer::Marker(m) => m,
            other => panic!("layer {i} is not a marker: {other:?}"),
        }
    }

    fn line_layer(width: f32, offset: f32, smooth: u8, arrows: Option<Arrows>) -> ResolvedLayer {
        ResolvedLayer::Stroke(LineSymbol {
            stroke: Stroke::new(RED, width),
            offset,
            smooth,
            arrows,
        })
    }

    fn paths(group: &Group) -> Vec<&PathItem> {
        group
            .items
            .iter()
            .map(|item| match item {
                Item::Path(p) => p,
                other => panic!("not a path: {other:?}"),
            })
            .collect()
    }

    fn points_of(path: &Path) -> Vec<[f32; 2]> {
        path.commands
            .iter()
            .filter_map(|c| match c {
                carto_core::display_list::PathCmd::MoveTo(p)
                | carto_core::display_list::PathCmd::LineTo(p) => Some(*p),
                _ => None,
            })
            .collect()
    }

    /// A one-point-per-unit viewport over 0..100 × 0..100, `y` flipped.
    fn unit_view() -> Viewport {
        Viewport::fit(Bbox::new(0.0, 0.0, 100.0, 100.0), 100, 100)
    }

    fn fref() -> FeatureRef {
        FeatureRef {
            layer: carto_core::LayerId::new(),
            feature_id: 7,
        }
    }

    #[test]
    fn cap_join_and_offset_come_from_the_style() {
        let symbol = Symbol {
            layers: vec![SymbolLayer::Stroke(StrokeSymbol {
                cap: carto_core::LineCap::Butt,
                join: carto_core::LineJoin::Bevel,
                offset: sql("-width_m"),
                smooth: 2,
                arrows: Some(Arrows::default()),
                ..Default::default()
            })],
        };
        let slots = [slot(0, Property::StrokeOffset)];
        let mut template = SymbolTemplate::new(&symbol, &slots, &Assets::new());
        let line = |r: &ResolvedSymbol| match &r.layers[0] {
            ResolvedLayer::Stroke(l) => l.clone(),
            other => panic!("not a stroke: {other:?}"),
        };
        let a = line(&template.resolve(&[Some(SlotValue::Number(-2.5))]));
        assert_eq!(a.stroke.cap, carto_core::LineCap::Butt);
        assert_eq!(a.stroke.join, carto_core::LineJoin::Bevel);
        assert_eq!(
            (a.offset, a.smooth, a.arrows),
            (-2.5, 2, Some(Arrows::default())),
            "an offset may be negative"
        );
        let b = line(&template.resolve(&[Some(SlotValue::Number(f64::INFINITY))]));
        assert_eq!(b.offset, 0.0, "an unusable offset is none");
        let mut warnings = Vec::new();
        template.report("rivers", "r", &mut warnings);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("stroke offset"), "{warnings:?}");
    }

    /// An offset stroke follows another path than its polygon's fill, so
    /// the two are drawn apart; an unchanged one still shares the fill's.
    #[test]
    fn an_offset_outline_leaves_the_fill_where_it_is() {
        let vp = unit_view();
        let square = Geometry::Polygon(Polygon::new(
            LineString::from(vec![(10.0, 10.0), (50.0, 10.0), (50.0, 50.0), (10.0, 50.0)]),
            vec![],
        ));
        let mut group = Group::default();
        let layers = [fill_layer(Color::WHITE), line_layer(1.0, 2.0, 0, None)];
        push_geometry(&mut group, &square, &layers, &vp, fref());
        let items = paths(&group);
        assert_eq!(items.len(), 2, "{items:?}");
        assert!(items[0].fill.is_some() && items[0].stroke.is_none());
        assert!(items[1].fill.is_none() && items[1].stroke.is_some());
        let fill = points_of(&items[0].path);
        assert_eq!(fill[0], [10.0, 90.0], "the fill is the polygon");
        // Counter-clockwise on the map: left is inside.
        assert_eq!(points_of(&items[1].path)[0], [12.0, 88.0]);
        assert!(items.iter().all(|p| p.feature.is_some()));

        let mut merged = Group::default();
        let layers = [fill_layer(Color::WHITE), line_layer(1.0, 0.0, 0, None)];
        push_geometry(&mut merged, &square, &layers, &vp, fref());
        assert_eq!(paths(&merged).len(), 1);
    }

    /// A filled head per end, carrying the feature, its tip where the line
    /// ended, and the line stopping at its base; an open head leaves the line
    /// whole and is stroked without dashes.
    #[test]
    fn arrow_heads_end_the_line() {
        let vp = unit_view();
        let road = Geometry::LineString(LineString::from(vec![(10.0, 50.0), (60.0, 50.0)]));
        let closed = Arrows {
            start: true,
            end: true,
            size: 4.0,
            closed: true,
        };
        let mut group = Group::default();
        push_geometry(
            &mut group,
            &road,
            &[line_layer(2.0, 0.0, 0, Some(closed.clone()))],
            &vp,
            fref(),
        );
        let items = paths(&group);
        assert_eq!(items.len(), 3, "the line and two heads: {items:?}");
        assert_eq!(points_of(&items[0].path), [[18.0, 50.0], [52.0, 50.0]]);
        let end = points_of(&items[1].path);
        assert_eq!(end, [[52.0, 46.0], [60.0, 50.0], [52.0, 54.0]]);
        let start = points_of(&items[2].path);
        assert_eq!(start[1], [10.0, 50.0], "{start:?}");
        for head in &items[1..] {
            assert_eq!(head.fill, Some(Paint::from(RED)));
            assert!(head.stroke.is_none());
            assert_eq!(head.feature.map(|f| f.feature_id), Some(7));
        }

        let open = Arrows {
            start: false,
            closed: false,
            ..closed
        };
        let mut dashed = line_layer(2.0, 0.0, 0, Some(open));
        if let ResolvedLayer::Stroke(l) = &mut dashed {
            l.stroke.dash = Some(vec![3.0, 1.0]);
        }
        let mut group = Group::default();
        push_geometry(&mut group, &road, &[dashed], &vp, fref());
        let items = paths(&group);
        assert_eq!(items.len(), 2);
        assert_eq!(points_of(&items[0].path), [[10.0, 50.0], [60.0, 50.0]]);
        assert!(items[0].stroke.as_ref().unwrap().dash.is_some());
        let head = items[1];
        assert_eq!(
            points_of(&head.path),
            [[52.0, 46.0], [60.0, 50.0], [52.0, 54.0]]
        );
        assert!(head.fill.is_none());
        let stroke = head.stroke.as_ref().unwrap();
        assert_eq!((stroke.width, &stroke.dash), (2.0, &None));

        // A line shorter than its heads: they share it.
        let short = Geometry::LineString(LineString::from(vec![(10.0, 50.0), (14.0, 50.0)]));
        let mut group = Group::default();
        push_geometry(
            &mut group,
            &short,
            &[line_layer(2.0, 0.0, 0, Some(closed))],
            &vp,
            fref(),
        );
        let heads: Vec<_> = paths(&group)
            .into_iter()
            .filter(|p| p.fill.is_some())
            .map(|p| points_of(&p.path))
            .collect();
        assert_eq!(heads.len(), 2);
        assert_eq!(heads[0][0], [12.0, 49.0]);
        // Polygons get none.
        let square = Geometry::Polygon(Polygon::new(
            LineString::from(vec![(10.0, 10.0), (50.0, 10.0), (50.0, 50.0), (10.0, 10.0)]),
            vec![],
        ));
        let mut group = Group::default();
        let arrows = Some(Arrows::default());
        push_geometry(
            &mut group,
            &square,
            &[line_layer(2.0, 0.0, 0, arrows)],
            &vp,
            fref(),
        );
        assert_eq!(paths(&group).len(), 1);
    }

    #[test]
    fn smoothing_rounds_the_drawn_line_and_keeps_its_ends() {
        let vp = unit_view();
        let road = Geometry::LineString(LineString::from(vec![
            (10.0, 10.0),
            (50.0, 50.0),
            (90.0, 10.0),
        ]));
        let mut group = Group::default();
        push_geometry(
            &mut group,
            &road,
            &[line_layer(1.0, 0.0, 2, None)],
            &vp,
            fref(),
        );
        let points = points_of(&paths(&group)[0].path);
        assert_eq!(points.len(), 6);
        assert_eq!(points[0], [10.0, 90.0]);
        assert_eq!(points[5], [90.0, 90.0]);
        assert!(!points.contains(&[50.0, 50.0]), "the corner is cut");
    }

    /// A stroke's offset moves the line, never its label, which the label
    /// pass places from the feature's own geometry.
    /// A gradient stroke keeps its gradient when it is offset, smoothed and
    /// given heads; a head, in a box of its own, is painted the solid
    /// colour the line's gradient has where it sits.
    #[test]
    fn gradient_strokes_take_offsets_and_heads() {
        let vp = unit_view();
        // A diagonal, so that the line's bounding box has an area.
        let road = Geometry::LineString(LineString::from(vec![
            (10.0, 10.0),
            (40.0, 30.0),
            (90.0, 90.0),
        ]));
        let gradient = Gradient::linear_at_angle(
            0.0,
            vec![
                GradientStop {
                    offset: 0.0,
                    color: Color::rgb(0, 0, 0),
                },
                GradientStop {
                    offset: 1.0,
                    color: Color::rgb(200, 100, 0),
                },
            ],
        );
        let arrows = Arrows {
            start: true,
            end: true,
            ..Arrows::default()
        };
        for closed in [true, false] {
            let mut layer = line_layer(
                1.0,
                1.5,
                2,
                Some(Arrows {
                    closed,
                    ..arrows.clone()
                }),
            );
            if let ResolvedLayer::Stroke(l) = &mut layer {
                l.stroke.paint.gradient = Some(Box::new(gradient.clone()));
            }
            let mut group = Group::default();
            push_geometry(&mut group, &road, &[layer], &vp, fref());
            let items = paths(&group);
            assert_eq!(items.len(), 3, "the line and two heads: {items:?}");
            let line = items[0].stroke.as_ref().unwrap();
            assert_eq!(line.paint.gradient.as_deref(), Some(&gradient));
            let paint = |p: &PathItem| match (&p.fill, &p.stroke) {
                (Some(fill), None) if closed => fill.clone(),
                (None, Some(stroke)) if !closed => stroke.paint.clone(),
                other => panic!("head painted {other:?}"),
            };
            let (end, start) = (paint(items[1]), paint(items[2]));
            assert!(end.gradient.is_none() && start.gradient.is_none());
            // Left to right: dark at the start, near the end colour at the
            // end, red over green throughout.
            assert!(start.color.r < 40, "{start:?}");
            assert!(end.color.r > 160, "{end:?}");
            assert!(end.color.r > end.color.g && end.color.b == 0, "{end:?}");
        }
    }

    /// Marker geometry is reshaped before choosing interval positions and
    /// directions, with the same pipeline as the casing and inner stroke.
    #[test]
    fn reshaped_markers_sit_on_the_drawn_stroke() {
        let vp = unit_view();
        let feature = fref();
        let line = LineString::from(vec![(10.0, 50.0), (50.0, 50.0), (50.0, 90.0)]);
        let geometries = [
            Geometry::LineString(line),
            Geometry::Polygon(Polygon::new(
                LineString::from(vec![(10.0, 10.0), (60.0, 10.0), (60.0, 60.0), (10.0, 60.0)]),
                vec![],
            )),
        ];
        let symbol = std::sync::Arc::new(SvgSymbol::parse(
            br#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"><rect width="20" height="10" fill="black"/></svg>"#,
        ));
        for geom in &geometries {
            for placement in [
                MarkerPlacement::Interval {
                    spacing: 10.0,
                    align: true,
                    offset: 2.0,
                },
                MarkerPlacement::Vertices,
            ] {
                for svg in [false, true] {
                    let mut marker = placed_marker(MarkerShape::Bar, 4.0, placement);
                    if svg {
                        marker = ResolvedLayer::SvgMarker(SvgMarker {
                            symbol: Some(symbol.clone()),
                            size: 4.0,
                            rotation: 0.0,
                            placement,
                            fill: None,
                            stroke: None,
                            offset: 3.0,
                            smooth: 2,
                        });
                    } else if let ResolvedLayer::Marker(m) = &mut marker {
                        m.offset = 3.0;
                        m.smooth = 2;
                    }
                    let mut inner = line_layer(1.0, 3.0, 2, None);
                    if let ResolvedLayer::Stroke(l) = &mut inner {
                        l.stroke.dash = Some(vec![6.0, 6.0]);
                    }
                    let mut group = Group::default();
                    push_geometry(
                        &mut group,
                        geom,
                        &[line_layer(3.0, 3.0, 2, None), inner, marker],
                        &vp,
                        feature,
                    );
                    let mut drawn = Vec::new();
                    for item in &group.items {
                        match item {
                            Item::Path(p) => drawn.push(p),
                            Item::Group(g) => drawn.extend(paths(g)),
                            other => panic!("not a marker or stroke: {other:?}"),
                        }
                    }
                    assert_eq!(drawn[0].path, drawn[1].path, "casing and dashes align");
                    let mut stroke = points_of(&drawn[0].path);
                    assert!(stroke.len() > 4, "stroke really is smoothed");
                    if matches!(geom, Geometry::Polygon(_)) {
                        stroke.push(stroke[0]);
                    }
                    assert!(drawn.len() > 7, "many markers on every part");
                    for marker in &drawn[2..] {
                        let at = centre(marker);
                        let distance = stroke
                            .windows(2)
                            .map(|s| {
                                let d = [s[1][0] - s[0][0], s[1][1] - s[0][1]];
                                let len2 = d[0] * d[0] + d[1] * d[1];
                                let t = if len2 > 0.0 {
                                    (((at[0] - s[0][0]) * d[0] + (at[1] - s[0][1]) * d[1]) / len2)
                                        .clamp(0.0, 1.0)
                                } else {
                                    0.0
                                };
                                (at[0] - s[0][0] - t * d[0]).hypot(at[1] - s[0][1] - t * d[1])
                            })
                            .fold(f32::INFINITY, f32::min);
                        assert!(
                            distance < 0.5,
                            "{placement:?}, SVG {svg}: marker {at:?} is {distance} pt off stroke"
                        );
                        assert_eq!(marker.feature, Some(feature));
                    }
                }
            }
        }
    }

    #[test]
    fn marker_offset_sql_is_signed_and_falls_back_to_zero() {
        let symbol = Symbol {
            layers: vec![
                SymbolLayer::Marker(MarkerSymbol {
                    offset: sql("-width"),
                    smooth: 2,
                    ..MarkerSymbol::new(MarkerShape::Bar, 4.0.into(), RED.into())
                }),
                SymbolLayer::SvgMarker(carto_core::SvgMarkerSymbol {
                    offset: sql("-width"),
                    smooth: 2,
                    ..carto_core::SvgMarkerSymbol::new("bar.svg", 4.0.into())
                }),
            ],
        };
        let slots = [
            slot(0, Property::MarkerOffset),
            slot(1, Property::SvgMarkerOffset),
        ];
        let mut template = SymbolTemplate::new(&symbol, &slots, &Assets::new());
        for (value, expected) in [
            (Some(SlotValue::Number(-3.0)), -3.0),
            (None, 0.0),
            (Some(SlotValue::Number(f64::INFINITY)), 0.0),
        ] {
            let resolved = template.resolve(&[value.clone(), value]);
            assert_eq!(marker(&resolved, 0).offset, expected);
            assert_eq!(marker(&resolved, 0).smooth, 2);
            let ResolvedLayer::SvgMarker(m) = &resolved.layers[1] else {
                panic!("SVG marker")
            };
            assert_eq!((m.offset, m.smooth), (expected, 2));
        }
    }

    /// Existing styles keep markers on feature geometry unless they opt
    /// into reshaping; a sibling stroke does not change marker settings.
    #[test]
    fn markers_along_a_reshaped_stroke_follow_the_feature() {
        let vp = unit_view();
        let rail = Geometry::LineString(LineString::from(vec![
            (10.0, 50.0),
            (50.0, 50.0),
            (50.0, 90.0),
        ]));
        let ticks = placed_marker(
            MarkerShape::Bar,
            4.0,
            MarkerPlacement::Interval {
                spacing: 10.0,
                align: true,
                offset: 0.0,
            },
        );
        let corners = placed_marker(MarkerShape::Circle, 2.0, MarkerPlacement::Vertices);
        let layers = [
            line_layer(2.0, 3.0, 4, Some(Arrows::default())),
            ticks,
            corners,
        ];
        let mut group = Group::default();
        push_geometry(&mut group, &rail, &layers, &vp, fref());
        let items = paths(&group);
        // The stroke and its head come first.
        assert!(items.len() > 2 + 3, "{items:?}");
        for m in &items[2..] {
            let [x, y] = centre(m);
            let on_line = ((y - 50.0).abs() < 0.5 && (9.5..=50.5).contains(&x))
                || ((x - 50.0).abs() < 0.5 && (9.5..=50.5).contains(&y));
            assert!(on_line, "a marker off the feature at {x}, {y}");
        }
        // The same on a polygon's ring, its outline offset and smoothed.
        let square = Geometry::Polygon(Polygon::new(
            LineString::from(vec![(10.0, 10.0), (50.0, 10.0), (50.0, 50.0), (10.0, 50.0)]),
            vec![],
        ));
        let corners = placed_marker(MarkerShape::Circle, 2.0, MarkerPlacement::Vertices);
        let mut group = Group::default();
        push_geometry(
            &mut group,
            &square,
            &[line_layer(1.0, -2.0, 3, None), corners],
            &vp,
            fref(),
        );
        let items = paths(&group);
        let at: Vec<_> = items[1..].iter().map(|p| centre(p)).collect();
        assert!(
            at.iter().any(|&p| close(p, [10.0, 90.0]))
                && at.iter().any(|&p| close(p, [50.0, 50.0])),
            "{at:?}"
        );
    }

    /// SVG markers share the shape markers' placements and alignment: along
    /// a line drawn by a smoothed, offset stroke with arrow heads, each sits
    /// on the feature's own line and turns with it.
    #[test]
    fn svg_markers_along_a_reshaped_stroke_follow_the_feature() {
        let vp = unit_view();
        let rail = Geometry::LineString(LineString::from(vec![
            (10.0, 50.0),
            (50.0, 50.0),
            (50.0, 90.0),
        ]));
        // A bar twice as wide as it is tall, centred in its canvas.
        let symbol: ParsedSymbol = std::sync::Arc::new(SvgSymbol::parse(
            br#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"><rect width="20" height="10" fill="black"/></svg>"#,
        ));
        let svg = ResolvedLayer::SvgMarker(SvgMarker {
            symbol: Some(symbol),
            size: 4.0,
            rotation: 0.0,
            placement: MarkerPlacement::Interval {
                spacing: 10.0,
                align: true,
                offset: 0.0,
            },
            fill: None,
            stroke: None,
            offset: 0.0,
            smooth: 0,
        });
        let layers = [line_layer(2.0, 3.0, 4, Some(Arrows::default())), svg];
        let mut group = Group::default();
        push_geometry(&mut group, &rail, &layers, &vp, fref());
        let markers: Vec<&PathItem> = group
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Group(g) => Some(paths(g)),
                _ => None,
            })
            .flatten()
            .collect();
        assert!(markers.len() >= 6, "{group:?}");
        let (mut along, mut down) = (0, 0);
        for m in markers {
            let [x, y] = centre(m);
            let b = m.path.bounds().unwrap();
            let (w, h) = (b[2] - b[0], b[3] - b[1]);
            if (y - 50.0).abs() < 0.5 && (9.5..=50.5).contains(&x) && w > h {
                along += 1;
            } else if (x - 50.0).abs() < 0.5 && (9.5..=50.5).contains(&y) && h > w {
                down += 1;
            } else {
                panic!("a marker off the feature or not aligned: {x}, {y}, {w} × {h}");
            }
        }
        assert!(along > 0 && down > 0, "{along} along, {down} down");
    }

    #[test]
    fn a_geometry_offset_and_layer_effect_leave_placed_labels_unchanged() {
        let Some(db) = test_db() else {
            return;
        };
        let rivers = r#"{"type":"FeatureCollection","features":[
          {"type":"Feature","properties":{"name":"Long River"},"geometry":{"type":"LineString","coordinates":[[1,10],[20,12],[39,10]]}}
        ]}"#;
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("rivers.geojson");
        std::fs::write(&path, rivers).unwrap();
        db.import_vector(&path, "rivers").unwrap();
        let style = |offset: f64| {
            carto_core::VectorStyle::from_json(&format!(
                r##"{{"rules": [{{"name": "r", "symbol": {{"layers": [
                  {{"type": "stroke", "color": "#1565c0", "width": 1, "offset": {offset}}},
                  {{"type": "label", "text": {{"sql": "name"}}, "placement": {{"type": "line"}}}}]}}}}]}}"##
            ))
            .unwrap()
        };
        let vp = Viewport::fit(Bbox::new(0.0, 0.0, 40.0, 22.0), 400, 220);
        let mut project = Project::new("labels");
        project.crs = carto_core::Crs::WGS84;
        project.layers.push(table_layer("rivers", style(0.0)));
        let mut draw = |offset: f64, effects| {
            project.layers[0].effects = effects;
            if let LayerKind::Vector { style: s, .. } = &mut project.layers[0].kind {
                *s = style(offset);
            }
            build_scene(&db, &project, &vp).unwrap()
        };
        let plain = draw(0.0, vec![]);
        let offset = draw(8.0, vec![]);
        let glow = carto_core::art::Effect::new(carto_core::art::EffectKind::InnerGlow(
            carto_core::art::effects::EdgeLight {
                size_pt: 5.0,
                choke: 0.5,
                opacity: 0.75,
                color: carto_core::color::ColorValue::rgb(Color::WHITE),
                blend: Default::default(),
            },
        ));
        let lit = draw(0.0, vec![glow]);
        let line = |dl: &DisplayList| {
            let Item::Group(g) = &dl.root.items[0] else {
                panic!("the layer's group");
            };
            points_of(&paths(g)[0].path)
        };
        assert_ne!(line(&plain), line(&offset), "the offset moves the line");
        let labels = |dl: &DisplayList| {
            let Some(Item::Group(g)) = dl.root.items.last() else {
                panic!("the labels group");
            };
            format!("{:?}", g.items)
        };
        assert!(labels(&plain).contains("Long River"), "{}", labels(&plain));
        assert_eq!(labels(&plain), labels(&offset));
        let Item::Group(features) = &lit.root.items[0] else {
            panic!("the feature group")
        };
        assert_eq!(features.effects.len(), 1);
        assert_eq!(
            plain.root.items.last(),
            lit.root.items.last(),
            "placed lettering keeps its original colour, shape and position"
        );
    }

    #[test]
    fn scale_denominator_is_ground_over_paper() {
        // 1 000 km across 1 000 points (0.3528 m of paper).
        let vp = Viewport::fit(Bbox::new(0.0, 0.0, 1_000_000.0, 500_000.0), 1000, 500);
        let expected = 1_000_000.0 / (1000.0 * 0.0254 / 72.0);
        assert!((vp.scale_denominator(None) - expected).abs() < 1e-6);
        // 10° of longitude at the equator, in degrees.
        let geo = Viewport::fit(Bbox::new(0.0, 0.0, 10.0, 5.0), 1000, 500);
        let expected = 10.0 * 111_320.0 / (1000.0 * 0.0254 / 72.0);
        assert!((geo.scale_denominator(Some(1.0)) - expected).abs() < 1e-6);
    }

    /// A map in a geographic CRS counting in grads (NTF Paris, EPSG:4807)
    /// has the scale of the same view in degrees (#179), not 10 % more.
    #[test]
    fn scale_denominator_of_a_map_in_grads_is_that_in_degrees() {
        let per_unit = |crs: &str| carto_data::geographic_degrees_per_unit(crs);
        let grads = per_unit("EPSG:4807");
        assert!(grads.is_some_and(|d| (d - 0.9).abs() < 1e-9), "{grads:?}");
        assert_eq!(per_unit("EPSG:4326"), Some(1.0));
        assert_eq!(per_unit("EPSG:3857"), None);
        // 10° across, which is 11.11 grads.
        let degrees = Viewport::fit(Bbox::new(0.0, 0.0, 10.0, 5.0), 1000, 500);
        let in_grads = Viewport::fit(Bbox::new(0.0, 0.0, 10.0 / 0.9, 5.0 / 0.9), 1000, 500);
        let a = degrees.scale_denominator(per_unit("EPSG:4326"));
        let b = in_grads.scale_denominator(grads);
        assert!((b / a - 1.0).abs() < 1e-3, "{a} vs {b}");
    }

    /// Each layer's group carries its opacity and blend mode, and a layer
    /// outside its scale range is left out, with everything in it.
    #[test]
    fn layer_groups_carry_blend_and_scale_range() {
        use carto_core::display_list::BlendMode;
        let db = match Database::open_in_memory() {
            Ok(db) => db,
            Err(e) => {
                eprintln!("skipped: spatial extension unavailable ({e})");
                return;
            }
        };
        // About 1 : 2 835 000 in Web Mercator metres.
        let vp = Viewport::fit(Bbox::new(0.0, 0.0, 1_000_000.0, 500_000.0), 1000, 500);
        let scale = vp.scale_denominator(None);
        let group = |name: &str, min: Option<f64>, max: Option<f64>, children| {
            let mut g = Layer::group(name, children);
            (g.min_scale, g.max_scale) = (min, max);
            g
        };
        let mut shaded = group("shaded", Some(scale), Some(scale), Vec::new());
        shaded.opacity = 0.5;
        shaded.blend = BlendMode::Multiply;
        let mut project = Project::new("t");
        project.layers = vec![
            shaded,
            group("zoom out to see", Some(scale * 2.0), None, Vec::new()),
            group("zoom in to see", None, Some(scale / 2.0), Vec::new()),
            group(
                "outer",
                None,
                Some(scale / 2.0),
                vec![group("inner", None, None, Vec::new())],
            ),
            group(
                "kept",
                Some(scale / 2.0),
                Some(scale * 2.0),
                vec![group("hidden inside", Some(scale * 2.0), None, Vec::new())],
            ),
        ];
        let dl = build_scene(&db, &project, &vp).unwrap();
        let groups: Vec<&Group> = dl
            .root
            .items
            .iter()
            .map(|i| match i {
                Item::Group(g) => g,
                other => panic!("{other:?}"),
            })
            .collect();
        let names: Vec<_> = groups.iter().map(|g| g.name.as_deref().unwrap()).collect();
        assert_eq!(names, ["shaded", "kept"]);
        assert_eq!(
            (groups[0].opacity, groups[0].blend),
            (0.5, BlendMode::Multiply)
        );
        assert_eq!(groups[1].blend, BlendMode::Normal);
        assert!(
            groups[1].items.is_empty(),
            "the child out of range is left out"
        );
    }

    fn test_db() -> Option<Database> {
        match Database::open_in_memory() {
            Ok(db) => Some(db),
            Err(e) => {
                eprintln!("skipped: spatial extension unavailable ({e})");
                None
            }
        }
    }

    fn table_layer(table: &str, style: carto_core::VectorStyle) -> Layer {
        Layer::vector(
            table,
            VectorSource::Table {
                table: table.into(),
                geometry_column: "geom".into(),
                crs: carto_core::Crs::WGS84,
                derived: None,
            },
            style,
        )
    }

    /// The feature ids of a layer's items, in drawing order.
    fn drawn_ids(items: &[Item]) -> Vec<i64> {
        items
            .iter()
            .filter_map(|item| match item {
                Item::Path(p) => p.feature.map(|f| f.feature_id),
                _ => None,
            })
            .collect()
    }

    /// A file-backed vector layer is not drawn yet; the scene has an empty
    /// group for it and exactly one warning naming it, and the table-backed
    /// layers beside it draw as before (#218).
    #[test]
    fn a_file_backed_vector_layer_warns_once_by_name() {
        let Some(db) = test_db() else {
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("squares.geojson");
        std::fs::write(
            &path,
            r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},"geometry":{"type":"Polygon","coordinates":[[[0,0],[10,0],[10,10],[0,10],[0,0]]]}}]}"#,
        )
        .unwrap();
        db.import_vector(&path, "squares").unwrap();
        let mut project = Project::new("file");
        project.crs = carto_core::Crs::WGS84;
        project.layers.push(table_layer(
            "squares",
            carto_core::VectorStyle::default_polygon(),
        ));
        project.layers.push(Layer::vector(
            "Squares from disk",
            VectorSource::File {
                path: path.clone(),
                layer: None,
                crs: None,
            },
            carto_core::VectorStyle::default_polygon(),
        ));
        let vp = Viewport::fit(Bbox::new(-5.0, -5.0, 15.0, 15.0), 200, 200);
        let dl = build_scene(&db, &project, &vp).unwrap();
        let file_warnings: Vec<_> = dl
            .warnings
            .iter()
            .filter(|w| w.contains("Squares from disk"))
            .collect();
        assert_eq!(file_warnings.len(), 1, "{:?}", dl.warnings);
        assert!(
            file_warnings[0].contains("squares.geojson"),
            "{file_warnings:?}"
        );
        assert_eq!(dl.warnings.len(), 1, "{:?}", dl.warnings);
        let groups: Vec<&Group> = dl
            .root
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Group(g) => Some(g),
                _ => None,
            })
            .collect();
        assert_eq!(drawn_ids(&groups[0].items), [0], "the table layer draws");
        assert_eq!(groups[1].name.as_deref(), Some("Squares from disk"));
        assert!(groups[1].items.is_empty());
    }

    /// No visible layer draws nothing in silence: every kind the renderer
    /// cannot draw yet, at any depth of the tree, gets one warning naming
    /// it; hidden layers and those out of scale range get none. Raster
    /// layers draw (#212): their fragment carries their own warnings.
    #[test]
    fn every_undrawable_visible_layer_warns_once() {
        let raster = || carto_core::RasterSource::File {
            path: "dem.tif".into(),
            managed: None,
        };
        let file = |name: &str| {
            Layer::vector(
                name,
                VectorSource::File {
                    path: "roads.geojson".into(),
                    layer: Some("roads".into()),
                    crs: None,
                },
                carto_core::VectorStyle::default_line(),
            )
        };
        let mut hidden = file("Hidden file");
        hidden.visible = false;
        let mut out_of_range = Layer::new(
            "Far relief",
            LayerKind::Terrain {
                document: carto_core::terrain::TerrainDocument::from_legacy(
                    raster(),
                    carto_core::terrain::LegacyTerrainPipeline::default(),
                ),
            },
        );
        out_of_range.max_scale = Some(1.0);
        let mut project = Project::new("undrawable");
        project.layers = vec![
            Layer::raster("Imagery", raster(), carto_core::RasterStyle::default()),
            Layer::group(
                "Base",
                vec![
                    file("Roads file"),
                    Layer::new(
                        "Relief",
                        LayerKind::Terrain {
                            document: carto_core::terrain::TerrainDocument::from_legacy(
                                raster(),
                                carto_core::terrain::LegacyTerrainPipeline::default(),
                            ),
                        },
                    ),
                    hidden,
                    out_of_range,
                ],
            ),
        ];
        let vp = Viewport::fit(Bbox::new(0.0, 0.0, 10.0, 10.0), 100, 100);
        let dl = assemble(&project, &vp, true, None, Vec::new(), &mut |_| None);
        assert_eq!(dl.warnings.len(), 2, "{:?}", dl.warnings);
        for (name, kind) in [("Roads file", "roads.geojson"), ("Relief", "terrain")] {
            let matching: Vec<_> = dl
                .warnings
                .iter()
                .filter(|w| w.contains(&format!("“{name}”")))
                .collect();
            assert_eq!(matching.len(), 1, "{name}: {:?}", dl.warnings);
            assert!(matching[0].contains(kind), "{matching:?}");
        }
    }

    /// A raster layer draws one image over the view; one whose file cannot
    /// be read draws nothing and warns with GDAL's message, and the scene
    /// still builds.
    #[test]
    fn raster_layers_draw_an_image_or_warn() {
        let Some(db) = test_db() else {
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("gradient.tif");
        carto_data::raster::test_rasters::write_gradient(&path);
        let mut project = Project::new("rasters");
        project.crs = carto_core::Crs::WGS84;
        project.layers = vec![
            Layer::raster(
                "dem",
                carto_core::RasterSource::File {
                    path,
                    managed: None,
                },
                carto_core::RasterStyle::default(),
            ),
            Layer::raster(
                "gone",
                carto_core::RasterSource::File {
                    path: tmp.path().join("gone.tif"),
                    managed: None,
                },
                carto_core::RasterStyle::default(),
            ),
        ];
        let vp = Viewport::fit(Bbox::new(-8.0, 0.0, 40.0, 32.0), 120, 80);
        let dl = build_scene(&db, &project, &vp).unwrap();
        let groups: Vec<&Group> = dl
            .root
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Group(g) => Some(g),
                _ => None,
            })
            .collect();
        let [Item::Image(image)] = groups[0].items.as_slice() else {
            panic!("{:?}", groups[0].items);
        };
        assert_eq!((image.width, image.height), (240, 160));
        assert_eq!(image.dest, [0.0, 0.0, 120.0, 80.0]);
        // West of the raster is transparent, on it opaque.
        let alpha = |x: usize, y: usize| image.rgba[(y * 240 + x) * 4 + 3];
        assert_eq!(alpha(10, 80), 0);
        assert_eq!(alpha(120, 80), 255);
        assert!(groups[1].items.is_empty());
        assert_eq!(dl.warnings.len(), 1, "{:?}", dl.warnings);
        let w = &dl.warnings[0];
        assert!(w.starts_with("layer “gone”: could not read "), "{w}");
        assert!(w.contains("gone.tif"), "{w}");
    }

    /// A layer reads what lies within one view size around the view. Over
    /// its vertex budget it draws the features in view first, then those
    /// around it, each until the next would take it over the budget, in
    /// drawing order, and warns with the features it left out of every rule.
    #[test]
    fn layers_read_around_the_view_and_spend_their_vertex_budget_on_it_first() {
        let Some(db) = test_db() else {
            return;
        };
        // 5-coordinate squares in table order: A just outside the view,
        // within one view of it; B and C in view; D far beyond it.
        let squares = r#"{"type":"FeatureCollection","features":[
          {"type":"Feature","properties":{"name":"A"},"geometry":{"type":"Polygon","coordinates":[[[41,20],[51,20],[51,30],[41,30],[41,20]]]}},
          {"type":"Feature","properties":{"name":"B"},"geometry":{"type":"Polygon","coordinates":[[[0,0],[10,0],[10,10],[0,10],[0,0]]]}},
          {"type":"Feature","properties":{"name":"C"},"geometry":{"type":"Polygon","coordinates":[[[20,20],[30,20],[30,30],[20,30],[20,20]]]}},
          {"type":"Feature","properties":{"name":"D"},"geometry":{"type":"Polygon","coordinates":[[[150,0],[160,0],[160,10],[150,10],[150,0]]]}}
        ]}"#;
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("squares.geojson");
        std::fs::write(&path, squares).unwrap();
        db.import_vector(&path, "squares").unwrap();
        // C is drawn by a second rule.
        let mut style = carto_core::VectorStyle::default_polygon();
        let mut second = style.rules[0].clone();
        style.rules[0].filter = Some("name <> 'C'".into());
        second.name = "second".into();
        second.filter = Some("name = 'C'".into());
        style.rules.push(second);
        let mut project = Project::new("budget");
        project.crs = carto_core::Crs::WGS84;
        project.layers.push(table_layer("squares", style));
        let vp = Viewport::fit(Bbox::new(0.0, 0.0, 40.0, 40.0), 400, 400);
        let layer = &project.layers[0];
        let fragment = |budget| {
            build_fragment(&db, &project, layer, &vp, budget, &Assets::new(), None).unwrap()
        };
        let (a, b, c) = (0, 1, 2);

        // The first rule's A and B, then the second rule's C; D is not read.
        let all = fragment(usize::MAX);
        assert_eq!(drawn_ids(&all.items), [a, b, c]);
        assert!(all.warnings.is_empty(), "{:?}", all.warnings);
        let fifteen = fragment(15);
        assert_eq!(drawn_ids(&fifteen.items), [a, b, c]);
        assert!(fifteen.warnings.is_empty());

        // B and C in view fit; A around it does not.
        let ten = fragment(10);
        assert_eq!(drawn_ids(&ten.items), [b, c]);
        assert_eq!(
            ten.warnings,
            [
                "layer “squares”: drew 10 vertices, the most a layer draws on the canvas is 10, \
                 and left out 1 feature(s) just outside the view"
            ]
        );
        // Only B fits: C, of the second rule, and A are left out, although
        // A comes first in the table.
        let nine = fragment(9);
        assert_eq!(drawn_ids(&nine.items), [b]);
        assert_eq!(
            nine.warnings,
            [
                "layer “squares”: drew 5 vertices, the most a layer draws on the canvas is 9, and \
                 left out 1 feature(s) in view and 1 around it; zoom in to see them (exports \
                 draw them all)"
            ]
        );
    }

    /// The vertex budget is the canvas's: exports draw every feature. On the
    /// canvas a feature in view that alone holds more than the budget is
    /// drawn too, rather than leave its layer blank at every zoom (#115),
    /// and the warning names it.
    #[test]
    fn exports_draw_layers_beyond_the_vertex_budget() {
        let Some(db) = test_db() else {
            return;
        };
        // One line one coordinate over the budget.
        db.execute_batch(&format!(
            "CREATE TABLE line AS SELECT ST_MakeLine(list(ST_Point(i / 1e5, i % 2 / 1e3) \
             ORDER BY i)) AS geom FROM range({}) r(i)",
            VERTEX_BUDGET + 1
        ))
        .unwrap();
        let mut project = Project::new("dense");
        project.crs = carto_core::Crs::WGS84;
        // As stored: simplified for the scale (#11) the zigzag would be a
        // handful of coordinates.
        let style = carto_core::VectorStyle {
            generalize: false,
            ..carto_core::VectorStyle::default_line()
        };
        project.layers.push(table_layer("line", style));
        let vp = Viewport::fit(Bbox::new(-1.0, -1.0, 21.0, 1.0), 400, 200);

        let export = build_scene(&db, &project, &vp).unwrap();
        assert!(export.warnings.is_empty(), "{:?}", export.warnings);
        assert_eq!(export.root.leaf_count(), 1);
        let canvas = build_fragment(
            &db,
            &project,
            &project.layers[0],
            &vp,
            VERTEX_BUDGET,
            &Assets::new(),
            None,
        )
        .unwrap();
        assert_eq!(drawn_ids(&canvas.items), [0], "the line is on the canvas");
        let n = VERTEX_BUDGET + 1;
        assert_eq!(
            canvas.warnings,
            [format!(
                "layer “line”: drew {n} vertices, the most a layer draws on the canvas is \
                 {VERTEX_BUDGET}, as feature 0 alone has {n} vertices and is drawn whole"
            )]
        );

        // Simplified for the scale, the zigzag (1e-3° high, under the
        // tolerance) fits the budget.
        project.layers[0] = table_layer("line", carto_core::VectorStyle::default_line());
        let canvas = build_fragment(
            &db,
            &project,
            &project.layers[0],
            &vp,
            VERTEX_BUDGET,
            &Assets::new(),
            None,
        )
        .unwrap();
        assert_eq!(drawn_ids(&canvas.items), [0]);
        assert!(canvas.warnings.is_empty(), "{:?}", canvas.warnings);
    }

    /// `build_scene_with` without labels draws the layers `build_scene` draws
    /// and no label group; its vertex budget is the canvas's.
    #[test]
    fn scene_options_skip_the_label_pass_and_cap_layers() {
        let Some(db) = test_db() else {
            return;
        };
        let points = r#"{"type":"FeatureCollection","features":[
          {"type":"Feature","properties":{"name":"Alpha"},"geometry":{"type":"Point","coordinates":[5,5]}},
          {"type":"Feature","properties":{"name":"Beta"},"geometry":{"type":"Point","coordinates":[25,25]}}
        ]}"#;
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("points.geojson");
        std::fs::write(&path, points).unwrap();
        db.import_vector(&path, "points").unwrap();
        let style = carto_core::VectorStyle::from_json(
            r##"{"rules": [{"name": "places", "symbol": {"layers": [
              {"type": "marker", "shape": "circle", "size": 6, "fill": "#e53935"},
              {"type": "label", "text": {"sql": "name"}, "size": 11}]}}]}"##,
        )
        .unwrap();
        let mut project = Project::new("labels");
        project.crs = carto_core::Crs::WGS84;
        project.layers.push(table_layer("points", style));
        let vp = Viewport::fit(Bbox::new(0.0, 0.0, 30.0, 30.0), 400, 400);
        let names = |dl: &DisplayList| -> Vec<Option<String>> {
            dl.root
                .items
                .iter()
                .filter_map(|i| match i {
                    Item::Group(g) => Some(g.name.clone()),
                    _ => None,
                })
                .collect()
        };

        let full = build_scene(&db, &project, &vp).unwrap();
        assert_eq!(
            names(&full),
            [Some("points".to_string()), Some("labels".to_string())]
        );
        let preview = SceneOptions {
            vertex_budget: 1,
            labels: false,
            ..SceneOptions::default()
        };
        let bare = build_scene_with(&db, &project, &vp, preview).unwrap();
        assert_eq!(names(&bare), [Some("points".to_string())]);
        let Item::Group(layer) = &bare.root.items[0] else {
            panic!("a layer group");
        };
        assert_eq!(
            drawn_ids(&layer.items),
            [0],
            "one point within the budget of 1"
        );
        assert_eq!(bare.warnings.len(), 1, "{:?}", bare.warnings);
    }

    /// A line of `n` coordinates at `x`: in [`budget_by_rule`]'s view below
    /// 10.
    fn line(id: i64, n: usize, x: f64) -> ReadFeature {
        ReadFeature {
            id,
            values: Vec::new(),
            geom: Geometry::LineString(LineString::from(
                (0..n).map(|i| (x, i as f64 / n as f64)).collect::<Vec<_>>(),
            )),
            vertices: n,
            drawn: true,
        }
    }

    /// Spend a budget of 12 coordinates, in a view of 0…10 on both axes, on
    /// a layer with one rule per list of `features`, in that order: the ids
    /// each rule draws, and what the layer drew and left out.
    fn budget_by_rule(features: Vec<Vec<ReadFeature>>) -> (Vec<Vec<i64>>, Option<OverBudget>) {
        let rule = carto_core::VectorStyle::default_line().rules.remove(0);
        let mut rules: Vec<RuleFeatures> = features
            .into_iter()
            .map(|features| RuleFeatures {
                rule_index: 0,
                rule: &rule,
                slots: Vec::new(),
                features,
            })
            .collect();
        let over = apply_vertex_budget(&mut rules, 12, &Bbox::new(0.0, 0.0, 10.0, 10.0));
        let drawn = rules
            .iter()
            .map(|r| {
                r.features
                    .iter()
                    .filter(|f| f.drawn)
                    .map(|f| f.id)
                    .collect()
            })
            .collect();
        (drawn, over)
    }

    /// A feature in view that alone holds more than the budget is drawn
    /// even so, after the features in view before it that fit: the first
    /// such feature only, and the layer is full after it. Around the view
    /// it is left out like any other.
    #[test]
    fn one_feature_in_view_over_the_budget_on_its_own_is_drawn_even_so() {
        let budget = |features| {
            let (drawn, over) = budget_by_rule(vec![features]);
            (drawn.concat(), over)
        };

        // 1 and 2 fit; 3 alone holds 20 > 12 and is drawn whole; 4 after it
        // in view, and 5 around the view, are left out.
        let (drawn, over) = budget(vec![
            line(1, 4, 1.0),
            line(2, 4, 2.0),
            line(3, 20, 3.0),
            line(4, 2, 4.0),
            line(5, 2, 50.0),
        ]);
        assert_eq!(drawn, [1, 2, 3]);
        let over = over.unwrap();
        assert_eq!(
            over,
            OverBudget {
                vertices: 28,
                in_view: 1,
                around: 1,
                oversized: Some((3, 20)),
            }
        );
        assert_eq!(
            over.warning("lines", 12),
            "layer “lines”: drew 28 vertices, the most a layer draws on the canvas is 12, as \
             feature 3 alone has 20 vertices and is drawn whole, and left out 1 feature(s) in \
             view and 1 around it; zoom in to see them (exports draw them all)"
        );

        // 2 does not fit after 1, which fills the layer; 3 is drawn even so,
        // and 6, over the budget too, is not.
        let (drawn, over) = budget(vec![
            line(1, 8, 1.0),
            line(2, 8, 2.0),
            line(3, 20, 3.0),
            line(6, 30, 6.0),
        ]);
        assert_eq!(drawn, [1, 3]);
        assert_eq!(over.unwrap().oversized, Some((3, 20)));

        // Around the view it is left out.
        let (drawn, over) = budget(vec![line(1, 4, 1.0), line(7, 20, 50.0)]);
        assert_eq!(drawn, [1]);
        assert_eq!(
            over,
            Some(OverBudget {
                vertices: 4,
                in_view: 0,
                around: 1,
                oversized: None,
            })
        );
    }

    /// A layer reads one list of features per rule, so a feature appears
    /// once for every rule that selects it (#9). The first feature in view
    /// over the budget on its own, in the layer's drawing order across its
    /// rules, is drawn by every rule that draws it, and no other such
    /// feature by any (#115). `vertices` counts every copy drawn; a feature
    /// left out counts once however many rules leave it out, and counts
    /// even when another rule draws it.
    #[test]
    fn the_oversized_feature_is_drawn_by_every_rule_and_left_out_features_count_once() {
        // 1 fits; 3 alone holds 20 > 12 and both rules draw it. 6, over the
        // budget too, is left out, as are 4 in view and 5 around it, each by
        // both rules and counted once.
        let (drawn, over) = budget_by_rule(vec![
            vec![
                line(1, 4, 1.0),
                line(3, 20, 3.0),
                line(4, 2, 4.0),
                line(5, 2, 50.0),
            ],
            vec![
                line(3, 20, 3.0),
                line(6, 30, 6.0),
                line(4, 2, 4.0),
                line(5, 2, 50.0),
            ],
        ]);
        assert_eq!(drawn, [vec![1, 3], vec![3]]);
        let over = over.unwrap();
        assert_eq!(
            over,
            OverBudget {
                vertices: 44,
                in_view: 2,
                around: 1,
                oversized: Some((3, 20)),
            }
        );
        assert_eq!(
            over.warning("lines", 12),
            "layer “lines”: drew 44 vertices, the most a layer draws on the canvas is 12, as \
             feature 3 alone has 20 vertices and is drawn whole, and left out 2 feature(s) in \
             view and 1 around it; zoom in to see them (exports draw them all)"
        );

        // The first in the layer's drawing order, not in each rule's: 3,
        // first met in the second rule once the first has filled the layer,
        // is drawn even so; the third rule meets 6 before its own copy of 3,
        // and still draws 3 and leaves out 6.
        let (drawn, over) = budget_by_rule(vec![
            vec![line(1, 8, 1.0), line(2, 8, 2.0)],
            vec![line(3, 20, 3.0)],
            vec![line(6, 30, 6.0), line(3, 20, 3.0)],
        ]);
        assert_eq!(drawn, [vec![1], vec![3], vec![3]]);
        assert_eq!(
            over,
            Some(OverBudget {
                vertices: 48,
                in_view: 2,
                around: 0,
                oversized: Some((3, 20)),
            })
        );

        // 2 fits in the first rule but not in the second, which 7 fills (12
        // of 12): 2 counts once as left out in view, as the canvas lacks the
        // second rule's symbol for it.
        let (drawn, over) = budget_by_rule(vec![
            vec![line(1, 4, 1.0), line(2, 4, 2.0)],
            vec![line(7, 4, 7.0), line(2, 4, 2.0)],
        ]);
        assert_eq!(drawn, [vec![1, 2], vec![7]]);
        assert_eq!(
            over,
            Some(OverBudget {
                vertices: 12,
                in_view: 1,
                around: 0,
                oversized: None,
            })
        );
    }

    /// A geographic layer draws the same features on the canvas and in an
    /// export whatever its CRS is called (#115): in a polar stereographic
    /// map whose window has the pole in the middle of a cell of its sample
    /// grid, P lies nearer the pole than the window reaches but for the
    /// geographic rules, which take the pole when it is in view.
    #[test]
    fn geographic_layers_draw_alike_whatever_their_crs_string() {
        let Some(db) = test_db() else {
            return;
        };
        // Small squares around P (100° E, 89.9° N), Q and R, all in view.
        db.execute_batch(
            "CREATE TABLE polar AS SELECT name, ST_Buffer(ST_Point(x, y), 0.05, 1) AS geom \
             FROM (VALUES ('P', 100, 89.9), ('Q', 0, 85), ('R', 135, 84)) t(name, x, y)",
        )
        .unwrap();
        let wgs84_wkt = r#"GEOGCS["WGS 84",DATUM["WGS_1984",SPHEROID["WGS 84",6378137,298.257223563]],PRIMEM["Greenwich",0],UNIT["degree",0.0174532925199433]]"#;
        // The window, three times the view, has samples every 300 km, at
        // ±150 km around the pole: they reach about 88° N, 89° padded.
        let vp = Viewport::fit(Bbox::new(-650e3, -650e3, 950e3, 950e3), 400, 400);
        for crs in [
            carto_core::Crs::WGS84,
            carto_core::Crs::Epsg { code: 4283 },
            carto_core::Crs::Proj {
                definition: wgs84_wkt.into(),
            },
        ] {
            let mut project = Project::new("polar");
            project.crs = carto_core::Crs::Epsg { code: 3413 };
            project.layers.push(Layer::vector(
                "polar",
                VectorSource::Table {
                    table: "polar".into(),
                    geometry_column: "geom".into(),
                    crs: crs.clone(),
                    derived: None,
                },
                carto_core::VectorStyle::default_polygon(),
            ));
            let layer = &project.layers[0];
            let canvas = build_fragment(
                &db,
                &project,
                layer,
                &vp,
                VERTEX_BUDGET,
                &Assets::new(),
                None,
            )
            .unwrap();
            assert_eq!(drawn_ids(&canvas.items), [0, 1, 2], "{crs:?} on the canvas");
            let export = build_scene(&db, &project, &vp).unwrap();
            let Some(Item::Group(group)) = export.root.items.first() else {
                panic!("{export:?}")
            };
            assert_eq!(drawn_ids(&group.items), [0, 1, 2], "{crs:?} in an export");
        }
    }

    #[test]
    fn vertex_counts() {
        let square = Polygon::new(
            LineString::from(vec![(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 0.0)]),
            vec![LineString::from(vec![(0.2, 0.2), (0.4, 0.2), (0.2, 0.2)])],
        );
        assert_eq!(vertex_count(&Geometry::Polygon(square.clone())), 7);
        let gc = Geometry::GeometryCollection(
            vec![
                Geometry::Point(Point::new(0.0, 0.0)),
                Geometry::MultiPolygon(vec![square.clone(), square].into()),
            ]
            .into(),
        );
        assert_eq!(vertex_count(&gc), 15);
    }

    #[test]
    fn viewport_maps_corners() {
        let vp = Viewport::fit(Bbox::new(0.0, 0.0, 100.0, 50.0), 200, 100);
        assert_eq!(vp.to_px(0.0, 50.0), [0.0, 0.0]);
        assert_eq!(vp.to_px(100.0, 0.0), [200.0, 100.0]);
        assert_eq!(vp.scale(), 2.0);
    }

    #[test]
    fn viewport_fit_pads_narrow_extent() {
        let vp = Viewport::fit(Bbox::new(0.0, 0.0, 10.0, 10.0), 200, 100);
        assert_eq!(vp.extent.width(), 20.0);
        assert_eq!(vp.extent.center(), [5.0, 5.0]);
    }

    #[test]
    fn transform_to_maps_a_built_scene_into_a_panned_and_zoomed_view() {
        let built = Viewport::fit(Bbox::new(0.0, 0.0, 100.0, 50.0), 200, 100);
        // Pan right/down and zoom in 2.5× around another point.
        let live = Viewport::fit(Bbox::new(30.0, 5.0, 70.0, 25.0), 200, 100);
        let t = built.transform_to(&live);
        assert!((t.scale - 2.5).abs() < 1e-12);
        for (x, y) in [(0.0, 0.0), (30.0, 25.0), (70.0, 5.0), (55.5, 12.25)] {
            let [bx, by] = built.to_px(x, y);
            let [lx, ly] = live.to_px(x, y);
            let [tx, ty] = t.apply([bx as f64, by as f64]);
            assert!((tx - lx as f64).abs() < 1e-3, "x of ({x}, {y})");
            assert!((ty - ly as f64).abs() < 1e-3, "y of ({x}, {y})");
        }
        assert_eq!(built.transform_to(&built), ViewTransform::IDENTITY);
    }

    #[test]
    fn then_scale_goes_from_points_to_pixels() {
        let t = ViewTransform {
            scale: 1.5,
            translate: [10.0, -4.0],
        }
        .then_scale(2.0);
        assert_eq!(t.apply([2.0, 3.0]), [26.0, 1.0]);
    }
}
