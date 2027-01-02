//! A session is one open project: the [`Project`] model, its undo
//! [`History`], the project [`Database`] and rendering. The UniFFI layer and
//! the CLI are both thin wrappers over it, so every capability exists once.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use carto_core::StyleError;
use carto_core::command::{
    AddLayer, Command, CommandError, GroupLayers, History, MoveLayer, RemoveLayer, RenameLayer,
    SetCrs, SetLayerAssistantProtection, SetLayerBlend, SetLayerLocked, SetLayerOpacity,
    SetLayerScaleRange, SetLayerVisibility, SetView, UngroupLayers,
};
use carto_core::command::{ClearLabelOverrides, SetLabelOverride, SetRasterStyle, SetStyle};
use carto_core::display_list::{
    BlendMode, DisplayList, FeatureRef as DrawnFeature, Group, Item, TextItem,
};
use carto_core::library;
use carto_core::package::{Manifest, PackageError};
use carto_core::{
    Asset, Assets, Crs, Layer, LayerId, LayerKind, Project, RasterSource, RasterStyle,
    VectorSource, VectorStyle, View,
};
use carto_data::{DataError, Database, GeoTiffLayout, GeoTiffWriter, sanitize_table_name};
#[cfg(test)]
use carto_render::build_scene;
use carto_render::metal::with_shared_renderer;
use carto_render::{
    DEFAULT_TILE, JPEG_MAX_SIDE, JpegError, PngWriter, RenderError, SampleDepth, SceneCache,
    SceneOptions, Strip, StripRenderer, ViewTransform, Viewport, build_scene_with, has_alpha,
    map_scale_denominator, render_tiled, write_jpeg, write_svg,
};
use serde::{Deserialize, Serialize};

mod vector_import;
pub mod local {
    pub use crate::joins::sheet::{
        PreparedSheetJoin, ReviewedTableCopy, SheetCapture, WorkbookLink,
    };
    pub use crate::vector_import::local::*;
}
pub use vector_import::{LayerImportSummary, PreparedVectorImport, VectorImportSnapshot};

pub mod acs;
pub mod capabilities;
mod constraint_edits;
use constraint_edits::EditIntent;
mod data_commands;
mod database_files;
mod database_read;
pub use database_files::{default_table_name, import_into_database, query_database};
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub use database_read::QueryTestConfiguration;
pub use database_read::{CompletedDatabaseQuery, DatabaseQueryInvocation};
pub mod delivery;
pub mod derived;
pub mod derived_terrain;
pub mod gpx;
pub mod map_export;
pub mod measurement;
mod pmtiles;
pub mod policy;
pub mod profile;
pub mod publish;
pub mod raster_prepare;
pub mod scene_appearance;
pub mod scene_compat;
pub mod scene_feature;
pub mod scene_glb;
pub mod scene_links;
pub mod scene_probe;
pub mod scene_profile;
pub mod scene_repair;
pub mod scene_surface;
pub(crate) use scene_surface::{scene_compare, scene_labels, scene_routes};
pub mod scene_transfer;
pub mod scene_view;
pub mod terrain;
mod terrain_assets;
pub mod terrain_execution;
pub mod terrain_frame;
pub mod terrain_masks;
pub mod terrain_render;
pub mod terrain_scene;
pub mod thematic;
pub use terrain_assets::{
    ManagedAssetLease, TerrainAssetStore, TerrainSourceCheck, TerrainSourceOwnership,
    TerrainSourceVerification,
};
mod package_io;
mod prepared_data;
mod publication;
pub use package_io::{
    CompatibilityStatus, PackageCompatibility, PackageContents, PackageWriteSnapshot,
    PreparedPackageRead, PreparedPackageWrite, StampState,
};
mod tile_layers;
mod vector_tiles;
pub use carto_data::pmtiles::{PmtilesInfo, PmtilesVectorLayer, TileType};
pub use pmtiles::{PmtilesSpec, PreparedPmtiles, prepare_pmtiles, tiles_info};
pub use tile_layers::TileLayerSpec;
mod joins;
pub use vector_tiles::{NO_CANVAS_VIEW, TileLayerStatus, TileSourceSummary, VectorTileSpec};
mod projection;
pub use carto_data::JoinSummary;
pub use data_commands::{AddColumn, DropColumn, JoinColumns, SetColumn};
use data_commands::{DataLink, UNDO_TABLE_PREFIX, drop_undo_tables};

pub use carto_core::library::{ColorRamp, RampKind, Swatch, SymbolLayerKind};
/// The style model, for callers that convert it (the UniFFI layer's typed
/// style records).
pub use carto_core::style;
pub use carto_core::{Bbox, TileUrl};

/// Set the packaged app's native resources before creating any session.
pub fn initialize_bundled_runtime(directory: &Path) -> Result<(), SessionError> {
    Ok(carto_data::runtime::initialize_bundled_runtime(directory)?)
}

/// A raster source copied while the session is locked. Metadata reads and
/// style preparation may block on HTTP, so run them after releasing the lock.
#[derive(Clone, Debug, PartialEq)]
pub struct RasterSourceSnapshot {
    source: RasterSource,
    package_dir: Option<PathBuf>,
    style: RasterStyle,
}

impl RasterSourceSnapshot {
    pub fn read_info(&self) -> Result<RasterInfo, SessionError> {
        Ok(
            carto_data::RasterReader::open_source(&self.source, self.package_dir.as_deref())?
                .info()
                .clone(),
        )
    }

    /// Validate outside the session lock. An unavailable source retains the
    /// existing behavior: validate the style without a known band count.
    pub fn prepare_style(self, style: RasterStyle) -> Result<PreparedRasterStyle, SessionError> {
        style.validate(None)?;
        let bands = self.read_info().ok().map(|info| info.bands);
        self.validated_style(style, bands)
    }

    /// A band choice made against the inspector must still exist on disk.
    /// Leave offline, unverified edits to the existing programmatic API.
    pub fn prepare_inspected_style(
        self,
        style: RasterStyle,
    ) -> Result<PreparedRasterStyle, SessionError> {
        style.validate(None)?;
        let count = self.read_info()?.bands;
        self.validated_style(style, Some(count))
    }

    fn validated_style(
        self,
        style: RasterStyle,
        bands: Option<u32>,
    ) -> Result<PreparedRasterStyle, SessionError> {
        style.validate(bands)?;
        Ok(PreparedRasterStyle {
            source: self,
            style,
        })
    }
}

/// A style validated against one snapshot; application checks that the
/// source and previous style still match before recording an undo step.
pub struct PreparedRasterStyle {
    source: RasterSourceSnapshot,
    style: RasterStyle,
}

/// A raster's plain metadata ready to add to a session. Dataset and CRS
/// handles stay on the preparation thread; committing needs no source I/O.
pub struct PreparedRasterImport {
    path: PathBuf,
    info: RasterInfo,
}

/// Open and validate a raster before taking the engine mutex.
pub fn prepare_raster_import(path: &Path) -> Result<PreparedRasterImport, SessionError> {
    let is_url = path
        .to_str()
        .is_some_and(|p| p.starts_with("http://") || p.starts_with("https://"));
    let path = if is_url {
        path.to_path_buf()
    } else {
        // A missing file keeps its path, for GDAL's message below.
        path.canonicalize()
            .or_else(|_| std::path::absolute(path))
            .map_err(|e| SessionError::Other(format!("{}: {e}", path.display())))?
    };
    let reader = carto_data::RasterReader::open(&path)?;
    Ok(PreparedRasterImport {
        path: reader.path().to_path_buf(),
        info: reader.info().clone(),
    })
}

/// Whether `path` is a raster to add with
/// [`Session::import_raster`](Session::import_raster) rather than a vector
/// file to import: GDAL opens it as a raster with bands, and finds no vector
/// layers in it (a GeoPackage with both is imported as vector).
pub fn is_raster_file(path: &Path) -> bool {
    carto_data::raster_info(path).is_ok_and(|r| r.bands > 0)
        && carto_data::vector_layer_count(&carto_data::gdal_path(path)).map_or(true, |n| n == 0)
}

/// What kind of data a file holds, as [`file_kind`] tells it apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    /// Vector layers, for [`Session::import_vector`].
    Vector,
    /// A raster with bands and no vector layers, for
    /// [`Session::import_raster`].
    Raster,
    /// Neither as GDAL opens it (missing, unreadable, or a format only
    /// DuckDB reads, such as GeoParquet).
    Unknown,
}

/// Whether the file at `path` is a raster ([`is_raster_file`]), a vector
/// file GDAL finds layers in, or neither. Opens the file and counts its
/// layers; it reads no features. [`Session::import_file`] routes on
/// [`is_raster_file`] alone.
pub fn file_kind(path: &Path) -> FileKind {
    if is_raster_file(path) {
        FileKind::Raster
    } else if carto_data::vector_layer_count(&carto_data::gdal_path(path)).is_ok_and(|n| n > 0) {
        FileKind::Vector
    } else {
        FileKind::Unknown
    }
}

/// What GDAL reports about the raster at `path` (an `http(s)://` URL through
/// `/vsicurl/`): size, bands, georeferencing; for the raster inspector's
/// band popups.
pub fn raster_info(path: &Path) -> Result<RasterInfo, SessionError> {
    Ok(carto_data::raster_info(path)?)
}
pub use carto_core::{Color, LabelOverride, SimpleLabel, SimpleStyle};
pub use carto_data::ColumnInfo;
pub use carto_data::RasterInfo;
pub use carto_data::TiffCompression;
pub use carto_data::{CellValue, MAX_PAGE_ROWS, SortSpec, TablePage, TableQuery, TableRow};
pub use carto_data::{CrsEntry, CrsKind};
pub use carto_render::metal::MetalTarget;
pub use carto_render::svg::{LinkedImage, SvgDocument, SvgImages, SvgOptions, SvgUnit};
pub use carto_render::{FrameKind, SceneObserver};
pub use projection::{CrsSuggestion, horizontal_unit, search_crs};

#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    #[error("{0}")]
    Constraint(String),
    #[error(transparent)]
    Terrain(#[from] carto_terrain::TerrainReadError),
    #[error(transparent)]
    Package(#[from] PackageError),
    #[error(transparent)]
    Data(#[from] DataError),
    /// Opening/initializing an inspected standalone database failed before user
    /// SQL ran. Preserve the path and cause instead of blaming `/query`.
    #[error("opening database {} read-only: {error}", path.display())]
    DatabaseOpen {
        path: PathBuf,
        #[source]
        error: DataError,
    },
    #[error(transparent)]
    Render(#[from] RenderError),
    #[error(transparent)]
    Command(#[from] CommandError),
    #[error("invalid project JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("the project has no database yet")]
    NoDatabase,
    /// Legacy raster jobs have no prepared Final terrain source. Never return
    /// a successful partial map; shared map previews/exports prepare that IR.
    #[error(
        "visible terrain requires a prepared Final scene; use carto export, render.png.render or Engine.render_map_png"
    )]
    PreparedTerrainRequired,
    #[error("layer not found: {0}")]
    LayerNotFound(String),
    /// No page of the project has the id (#837).
    #[error("page not found: {0}")]
    PageNotFound(String),
    /// No artwork node of the project has the id (#837).
    #[error("artwork not found: {0}")]
    ArtNotFound(String),
    #[error("{0}")]
    Other(String),
    #[error(transparent)]
    Style(#[from] StyleError),
    #[error("layer {0} is not a vector layer")]
    NotVectorLayer(String),
    #[error("layer {0} is not a raster layer")]
    NotRasterLayer(String),
    /// The layer, or a group it is in, is locked; the message names it.
    #[error("{0}")]
    Locked(String),
    /// Terrain authoring is read-only for this document
    /// (`set_terrain_edit_permission(false)`); distinct from a lock so an
    /// agent is told `prerequisite.terrain_writable`, not to unlock a layer.
    #[error("document is read-only")]
    TerrainReadOnly,
    /// The message carries the cause (the field is not a `source`), so the
    /// app, which only sees the message, can tell the user why.
    #[error("writing {}: {error}", path.display())]
    Write {
        path: PathBuf,
        error: std::io::Error,
    },
    #[error("{message}; private preparation remains at {} for recovery", recovery_directory.display())]
    PrivatePreparation {
        message: String,
        recovery_directory: PathBuf,
    },
    /// An export stopped by its progress callback; it left no file.
    #[error("the export was cancelled")]
    Cancelled,
    /// The document changed since the caller read it (#496): a commit
    /// checked against `expected` found the project, or the layer, at
    /// `actual`.
    #[error("document changed: expected revision {expected}, now {actual}")]
    StaleRevision { expected: u64, actual: u64 },
    /// The job admission hook (#325) refused a new job.
    #[error("the job was refused: {reason}")]
    JobRefused { reason: String },
    /// No job of this session has the id.
    #[error("job not found: {0}")]
    JobNotFound(String),
    /// The caller's input is refused, each problem at the JSON pointer of
    /// the argument it is about (an unknown style preset at `/preset_id`, a
    /// style patch's problems under `/style` and `/patch`); `invoke`
    /// reports it as a `validation_error` (#327).
    #[error("{}", validation_messages(.0))]
    Validation(Vec<ValidationProblem>),
    /// An acquisition (#336) did not publish; the text is its job's
    /// diagnostic.
    #[error(transparent)]
    Acquisition(#[from] acquisition::AcquisitionFailure),
    /// No swatch of the document has the id (#854).
    #[error("swatch not found: {0}")]
    SwatchNotFound(String),
}

fn validation_messages(problems: &[ValidationProblem]) -> String {
    problems
        .iter()
        .map(|p| p.message.as_str())
        .collect::<Vec<_>>()
        .join("; ")
}

/// A style preset of the library, as [`Session::list_style_presets`]
/// lists it: what a picker shows and `apply_style_preset` takes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StylePresetSummary {
    pub id: String,
    pub name: String,
    pub description: String,
    /// `polygon`, `line` or `point`: the geometry it is made for.
    pub geometry: String,
}

/// One row of the layer tree, as [`Session::list_layers`] lists it: depth
/// One of the package's assets, as [`Session::list_assets`] lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetInfo {
    /// What styles call it, e.g. `pin.svg`.
    pub name: String,
    /// Its size in bytes.
    pub bytes: u64,
    /// `svg`, `png`, `jpeg` or `other`, by its extension.
    pub kind: String,
}

/// first, in drawing order (first drawn first, at the bottom), each group
/// followed by its children.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayerSummary {
    /// Credits supplied by a tile source, displayed with the layer.
    pub attribution: Option<String>,
    pub id: String,
    pub name: String,
    pub kind: String,
    pub visible: bool,
    pub depth: u32,
    /// The group the layer is in; `None` at the top level.
    pub parent_id: Option<String>,
    pub opacity: f32,
    /// Blend mode name, e.g. `normal`, `multiply` (see [`blend_modes`]).
    pub blend: String,
    /// Whether this layer itself is locked; anything in a locked group is
    /// locked too.
    pub locked: bool,
    /// Whether this layer itself is protected from the assistant (the
    /// assistant asks before changing it); anything in a protected group is
    /// protected too.
    pub assistant_protected: bool,
    /// Scale range as scale denominators: the layer draws between 1 :
    /// `min_scale` and 1 : `max_scale`; `None` leaves that end open.
    pub min_scale: Option<f64>,
    pub max_scale: Option<f64>,
    /// Where a catalog layer's data came from (#57); `None` for other
    /// layers. [`Session::layer_source`] gives the whole record.
    pub source: Option<LayerSourceSummary>,
}

/// What [`Session::describe_layer`] tells about a vector layer's table:
/// the columns style SQL can use, and what the layer reads.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LayerSchema {
    pub table: String,
    pub geometry_column: String,
    /// The first feature's geometry type (`POLYGON`, `MULTIPOLYGON`, …);
    /// `None` when the table has no geometry.
    pub geometry_type: Option<String>,
    /// The CRS of the geometry column, e.g. `EPSG:4326`.
    pub crs: String,
    pub row_count: i64,
    /// Every column in table order, the geometry column included, with
    /// DuckDB's type name (`VARCHAR`, `BIGINT`, `GEOMETRY('EPSG:4326')`).
    pub columns: Vec<ColumnInfo>,
    /// Keys observed in a tile layer's properties JSON (up to 100), each typed JSON.
    pub json_properties: Vec<ColumnInfo>,
}

/// What a piece of style SQL is, for [`Session::check_style_sql`]: a rule's
/// filter, or an expression giving a colour, a number (a width, a size, a
/// priority) or text (a label's).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StyleSqlKind {
    Filter,
    Color,
    Number,
    Text,
}

impl StyleSqlKind {
    /// The property an expression of this kind is checked as: one read the
    /// same way (as text, or as a number).
    fn property(self) -> Option<carto_data::Property> {
        use carto_data::Property;
        match self {
            StyleSqlKind::Filter => None,
            StyleSqlKind::Color => Some(Property::FillColor),
            StyleSqlKind::Number => Some(Property::StrokeWidth),
            StyleSqlKind::Text => Some(Property::LabelText),
        }
    }
}

/// The names style SQL may use besides the layer's columns and DuckDB's
/// functions: the helper macros (`color_ramp`, `interpolate_linear`, …)
/// and the render parameters (`scale_denominator`, `view_bbox`).
pub fn style_sql_helpers() -> Vec<String> {
    carto_data::style_query::helper_names()
        .iter()
        .map(|n| n.to_string())
        .collect()
}

/// A label drawn on the last canvas frame, as [`Session::placed_labels`]
/// lists it, for hit testing and the label tool.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PlacedLabel {
    pub layer_id: String,
    pub feature_id: i64,
    /// Picking metadata only. The serialized diagnostics and preview
    /// contracts remain unchanged.
    #[serde(skip)]
    pub source: Option<carto_core::display_list::LabelOrigin>,
    /// As drawn: the override's text when it has one.
    pub text: String,
    /// The box around the drawn glyphs, turned with the text, in canvas
    /// points: top left, top right, bottom right, bottom left (clockwise
    /// from the top left of the text).
    pub quad: [[f32; 2]; 4],
    /// The centre of the first baseline, in canvas points: where an
    /// override's position puts it.
    pub anchor: [f32; 2],
    /// Degrees clockwise from horizontal of the baseline (from the first
    /// glyph to the last, for text along a line).
    pub rotation_deg: f32,
    /// The feature has a label override.
    pub overridden: bool,
}

/// The labels of the scene the last canvas frame drew, and where it drew it.
#[derive(Debug, Clone, Default)]
struct CanvasLabels {
    /// Omitted while an old scene stands in for a pending render.
    diagnostics: Option<(
        u64,
        Option<std::sync::Arc<carto_core::display_list::LabelDiagnostics>>,
    )>,
    /// [`carto_render::PictureKeys::scene`] of the scene, to measure the
    /// labels once per scene rather than per frame.
    scene: Option<u64>,
    /// In the scene's points: (feature, quad, anchor, rotation, text).
    labels: Vec<SceneLabel>,
    /// Scene points to the frame's canvas points.
    transform: Option<ViewTransform>,
    /// The frame's viewport, in canvas points.
    viewport: Option<Viewport>,
}

#[derive(Debug, Clone)]
struct SceneLabel {
    feature: DrawnFeature,
    source: Option<carto_core::display_list::LabelOrigin>,
    text: String,
    quad: [[f32; 2]; 4],
    anchor: [f32; 2],
    rotation_deg: f32,
}

/// A layer that draws nothing at the current view because of a scale range,
/// as [`Session::layers_hidden_by_scale`] lists it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScaleHiddenLayer {
    pub id: String,
    /// The layer whose scale range hides it: the layer itself when it is out
    /// of its own range, otherwise the nearest group containing it that is.
    pub hidden_by: String,
}

/// The blend mode names [`Session::set_layer_blend`] takes, in picker order.
pub fn blend_modes() -> Vec<String> {
    BlendMode::ALL
        .iter()
        .map(|b| b.name().to_string())
        .collect()
}

/// How [`Session::export_svg`] writes an SVG file: the [`SvgOptions`] a
/// caller chooses, with images either embedded or written next to the file,
/// and the map extent to export.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SvgExportOptions {
    /// Decimal places of coordinates, 0 to 6; see [`SvgOptions::precision`].
    pub precision: usize,
    pub unit: SvgUnit,
    /// The Illustrator profile; see [`SvgOptions::illustrator`].
    pub illustrator: bool,
    /// Write each image as a PNG file next to the SVG,
    /// `<stem>-image-<n>.png` after the SVG's own name, and link it, instead
    /// of embedding it.
    pub link_images: bool,
    /// Text as glyph outlines; see [`SvgOptions::outline_text`].
    pub outline_text: bool,
    /// The map extent to export, grown to the page's aspect ratio; `None`
    /// is the view. The project's view is not changed.
    pub extent: Option<Bbox>,
}

impl Default for SvgExportOptions {
    fn default() -> Self {
        let svg = SvgOptions::default();
        SvgExportOptions {
            precision: svg.precision,
            unit: svg.unit,
            illustrator: svg.illustrator,
            link_images: false,
            outline_text: svg.outline_text,
            extent: None,
        }
    }
}

impl SvgExportOptions {
    fn check_page(&self, width: u32, height: u32) -> Result<(), SessionError> {
        if width == 0 || height == 0 {
            return Err(RenderError::Surface(width, height).into());
        }
        if self.precision > SvgOptions::MAX_PRECISION {
            return Err(RenderError::SvgPrecision(self.precision).into());
        }
        Ok(())
    }

    /// The writer's options for an SVG written to `path`.
    fn writer_options(&self, path: &Path) -> SvgOptions {
        let images = if self.link_images {
            let stem = path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "map".into());
            SvgImages::Link {
                prefix: format!("{stem}-image-"),
            }
        } else {
            SvgImages::Embed
        };
        SvgOptions {
            precision: self.precision,
            unit: self.unit,
            illustrator: self.illustrator,
            images,
            outline_text: self.outline_text,
        }
    }
}

/// The files [`Session::export_svg`] wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SvgExport {
    pub svg: PathBuf,
    /// The linked PNGs, in the order the SVG references them; empty when
    /// images are embedded.
    pub images: Vec<PathBuf>,
}

/// A session's logical data version, captured while the engine is locked.
/// Model-only changes do not advance it; data commands and imports do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DataVersion {
    database_id: u64,
    revision: u64,
}

/// An SVG scene captured before its geometry queries or label placement:
/// an owned project and assets plus an independent database read connection.
/// [`prepare`](Self::prepare) needs no session or engine lock.
pub struct SvgSceneSnapshot {
    agent: Option<publication::AgentExportBinding>,
    db: Database,
    version: DataVersion,
    project: Project,
    scene: SceneOptions,
    width: u32,
    height: u32,
    options: SvgExportOptions,
}

impl SvgSceneSnapshot {
    /// The data version to check after preparation, before exposing a job.
    pub fn data_version(&self) -> DataVersion {
        self.version
    }

    /// Build the display list on the calling worker thread with the
    /// captured view, style and assets. Queries use their own autocommit
    /// connection so style errors retain normal fallback behavior. Before
    /// exposing the result, call [`Session::complete_svg_export`] to refuse
    /// a build whose data changed while it was running.
    pub fn prepare(self) -> Result<SvgExportJob, SessionError> {
        if self
            .agent
            .as_ref()
            .is_some_and(publication::AgentExportBinding::stopped)
        {
            return Err(SessionError::Cancelled);
        }
        let extent = self.options.extent.unwrap_or(self.project.view.extent);
        let viewport = Viewport::fit(extent, self.width, self.height);
        let dl = build_scene_with(&self.db, &self.project, &viewport, self.scene)?;
        if self
            .agent
            .as_ref()
            .is_some_and(publication::AgentExportBinding::stopped)
        {
            return Err(SessionError::Cancelled);
        }
        Ok(SvgExportJob {
            agent: self.agent,
            dl,
            width: self.width,
            height: self.height,
            options: self.options,
        })
    }
}

/// An SVG export ready to run: the display list built (labels placed) for
/// the page and nothing of the session, so the SVG is written on any
/// thread while the session (and the app's engine lock) is free; see
/// [`Session::prepare_svg_export`].
#[derive(Debug, Clone)]
pub struct SvgExportJob {
    agent: Option<publication::AgentExportBinding>,
    dl: DisplayList,
    width: u32,
    height: u32,
    options: SvgExportOptions,
}

impl SvgExportJob {
    /// The page size in scene units (points).
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// The SVG in memory with any writer options, for Copy as SVG: what
    /// [`Session::render_svg`] returns for the same page.
    pub fn render(&self, options: &SvgOptions) -> Result<SvgDocument, SessionError> {
        Ok(write_svg(
            &self.dl,
            self.width,
            self.height,
            Some(Color::WHITE),
            options,
        )?)
    }

    /// Write the SVG to `path`, and with
    /// [`link_images`](SvgExportOptions::link_images) its images next to it
    /// as `<stem>-image-<n>.png`, replacing files there. The images go
    /// before the SVG, so it never references a file that is not there
    /// yet. Progress counts steps: the document written in memory, each
    /// linked image, then the SVG file. `false` from `progress` after a
    /// step cancels before issuance: private output is discarded and the result is
    /// [`SessionError::Cancelled`]. Existing destinations remain untouched.
    /// Issued publication reports its actual completion or retained recovery.
    pub fn run(
        &self,
        path: &Path,
        progress: &mut dyn FnMut(ExportProgress) -> bool,
    ) -> Result<SvgExport, SessionError> {
        self.run_staged(path, progress, None).0
    }

    fn run_staged(
        &self,
        path: &Path,
        progress: &mut dyn FnMut(ExportProgress) -> bool,
        handle: Option<&JobHandle>,
    ) -> (
        Result<SvgExport, SessionError>,
        Option<map_export::ExportPublication>,
    ) {
        self.run_staged_admitted(path, progress, handle, None)
    }

    fn run_staged_admitted(
        &self,
        path: &Path,
        progress: &mut dyn FnMut(ExportProgress) -> bool,
        handle: Option<&JobHandle>,
        admission_control: Option<&carto_terrain::TerrainReadControl>,
    ) -> (
        Result<SvgExport, SessionError>,
        Option<map_export::ExportPublication>,
    ) {
        let mut publication = None;
        let result = (|| {
            if self
                .agent
                .as_ref()
                .is_some_and(publication::AgentExportBinding::stopped)
            {
                return Err(SessionError::Cancelled);
            }
            let control = match admission_control {
                Some(control) => control.clone(),
                None => carto_terrain::TerrainReadControl::new(128 << 20)?,
            };
            let mut staging = map_export::StagedExport::new(path, &control).map_err(|error| {
                SessionError::Write {
                    path: path.to_path_buf(),
                    error,
                }
            })?;
            let mut written = Vec::new();
            let generated = self.write(
                staging.main(),
                &mut |p| {
                    if let Some(handle) = handle {
                        handle.progress("files", p.done_rows.into(), Some(p.total_rows.into()));
                    }
                    progress(p)
                        && !handle.is_some_and(JobHandle::cancel_requested)
                        && !self
                            .agent
                            .as_ref()
                            .is_some_and(publication::AgentExportBinding::stopped)
                },
                &mut written,
                admission_control,
            )?;
            let images: Vec<_> = generated
                .images
                .iter()
                .map(|image| {
                    path.parent()
                        .unwrap_or(Path::new(""))
                        .join(image.file_name().expect("private image name"))
                })
                .collect();
            for target in &images {
                staging
                    .companion(target.clone())
                    .map_err(|e| SessionError::Other(e.to_string()))?;
            }
            let done = staging.publish_issued(
                || {
                    handle.is_some_and(JobHandle::cancel_requested)
                        || self
                            .agent
                            .as_ref()
                            .is_some_and(publication::AgentExportBinding::stopped)
                },
                |outputs, recovery, issued| {
                    publication::issue_export(
                        self.agent.as_ref(),
                        handle,
                        outputs,
                        recovery,
                        issued,
                    )
                },
            );
            let result = publication::export_publication_result(&done, self.agent.as_ref(), handle)
                .map(|()| SvgExport {
                    svg: path.to_path_buf(),
                    images,
                });
            publication = Some(done);
            result
        })();
        (result, publication)
    }

    /// [`run`](Self::run) as the job of `handle` (#497): it starts the job,
    /// reports each step as stage `files` and records the outcome, the
    /// files written being its outputs. `false` from `listener`, or a
    /// cancel of the job, cancels as for `run`.
    pub fn run_job(
        &self,
        handle: JobHandle,
        path: &Path,
        listener: &mut dyn FnMut(ExportProgress) -> bool,
    ) -> Result<SvgExport, SessionError> {
        if let Some(agent) = &self.agent {
            agent.validate_handle(&handle)?;
        }
        handle.start()?;
        let (result, published) = self.run_staged(path, listener, Some(&handle));
        publication::finish_legacy_export(handle, result, published)
    }

    /// Register this export in `jobs` (`export.svg.run`, labelled after
    /// the file) and [`run_job`](Self::run_job) it; a retried idempotency
    /// key returns the existing job and writes nothing. The one entry
    /// point the session, the FFI and the CLI run an SVG export job by.
    pub fn run_registered(
        &self,
        jobs: &JobRegistry,
        request: JobRequest,
        path: &Path,
        listener: &mut dyn FnMut(ExportProgress) -> bool,
    ) -> Result<Started<SvgExport>, SessionError> {
        self.run_registered_unless_cancelled(jobs, request, path, listener, &|| false)
    }

    /// [`run_registered`](Self::run_registered) whose caller's own cancel
    /// (`cancelled`, polled while #325's admission holds the job) cancels
    /// the held job through the registry
    /// ([`JobHandle::start_unless_cancelled`]).
    pub fn run_registered_unless_cancelled(
        &self,
        jobs: &JobRegistry,
        request: JobRequest,
        path: &Path,
        listener: &mut dyn FnMut(ExportProgress) -> bool,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Started<SvgExport>, SessionError> {
        if let Some(agent) = &self.agent {
            agent.validate_registry(jobs)?;
        }
        let spec = JobSpec::export_to("export.svg.run", path, request);
        let ticket = match &self.agent {
            Some(agent) => agent.register(jobs, spec)?,
            None => jobs.register(spec)?,
        };
        match ticket {
            JobTicket::New(handle) => {
                handle.start_unless_cancelled(cancelled)?;
                self.run_job(handle, path, listener).map(Started::New)
            }
            JobTicket::Existing(record) => Ok(Started::Existing(record)),
        }
    }

    fn write(
        &self,
        path: &Path,
        progress: &mut dyn FnMut(ExportProgress) -> bool,
        written: &mut Vec<PathBuf>,
        admission_control: Option<&carto_terrain::TerrainReadControl>,
    ) -> Result<SvgExport, SessionError> {
        let admission = admission_control
            .map(|control| {
                carto_render::export_admission::ExportSceneAdmission::with_retained_memory(
                    control.clone(),
                    64 << 20,
                )
                .map(std::sync::Arc::new)
            })
            .transpose()?;
        let options = self.options.writer_options(path);
        let doc = match (&admission, admission_control) {
            (Some(admission), Some(control)) => carto_render::svg::write_svg_admitted(
                &self.dl,
                self.width,
                self.height,
                Some(Color::WHITE),
                &options,
                admission.clone(),
                control.clone(),
            )?,
            _ => self.render(&options)?,
        };
        let total_rows = u32::try_from(doc.linked_images.len())
            .unwrap_or(u32::MAX)
            .saturating_add(2);
        let mut done_rows = 0;
        let mut step = || {
            done_rows += 1;
            let go_on = progress(ExportProgress {
                done_rows,
                total_rows,
            });
            if go_on {
                Ok(())
            } else {
                Err(SessionError::Cancelled)
            }
        };
        step()?;
        let mut write = |file: &Path, bytes: &[u8]| {
            // Recorded first: a failed write may leave part of the file.
            written.push(file.to_path_buf());
            std::fs::write(file, bytes).map_err(|error| SessionError::Write {
                path: file.to_path_buf(),
                error,
            })
        };
        let dir = path.parent().unwrap_or(Path::new(""));
        let mut images = Vec::with_capacity(doc.linked_images.len());
        for image in &doc.linked_images {
            let file = dir.join(&image.path);
            write(&file, &image.png)?;
            images.push(file);
            step()?;
        }
        write(path, doc.svg.as_bytes())?;
        step()?;
        Ok(SvgExport {
            svg: path.to_path_buf(),
            images,
        })
    }
}

/// The file format of a raster export.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RasterFormat {
    Png,
    /// A GeoTIFF: the geotransform and the map CRS are always written.
    Tiff {
        compression: TiffCompression,
    },
    /// A baseline JPEG at `quality` 1–100 (85 is a good default), with the
    /// world file (`.jgw`) and `.prj` always written, since a JPEG carries
    /// no georeferencing. It has no alpha channel, so a transparent
    /// background is refused.
    Jpeg {
        quality: u8,
    },
}

impl RasterFormat {
    /// The extension of the format's ESRI world file.
    fn world_file_extension(self) -> &'static str {
        match self {
            RasterFormat::Png => "pgw",
            RasterFormat::Tiff { .. } => "tfw",
            RasterFormat::Jpeg { .. } => "jgw",
        }
    }
}

/// The size of a raster export. A page is laid out in points (1/72 in), the
/// unit of every style length; the image has `dpi / 72` pixels per point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ExportSize {
    /// An image of `width × height` pixels, a page of
    /// `pixels × 72 / dpi` points. At 72 dpi one pixel is one point, as on
    /// the screen at 1×.
    Pixels { width: u32, height: u32, dpi: f64 },
    /// A page in millimetres (`594 × 841` is A1), and
    /// `round(mm / 25.4 × dpi)` pixels.
    Page {
        width_mm: f64,
        height_mm: f64,
        dpi: f64,
    },
}

impl ExportSize {
    fn dpi(&self) -> f64 {
        match *self {
            ExportSize::Pixels { dpi, .. } | ExportSize::Page { dpi, .. } => dpi,
        }
    }

    /// The image size in pixels, or an error naming what is wrong.
    fn pixels(&self) -> Result<(u32, u32), SessionError> {
        let dpi = self.dpi();
        if !(dpi.is_finite() && dpi > 0.0) {
            return Err(SessionError::Other(format!(
                "the resolution must be a positive number of dots per inch, got {dpi}"
            )));
        }
        let (w, h) = match *self {
            ExportSize::Pixels { width, height, .. } => (width, height),
            ExportSize::Page {
                width_mm,
                height_mm,
                ..
            } => {
                let px = |mm: f64| -> Result<u32, SessionError> {
                    let px = (mm / 25.4 * dpi).round();
                    if !(mm.is_finite() && mm > 0.0 && px >= 1.0 && px <= f64::from(u32::MAX)) {
                        return Err(SessionError::Other(format!(
                            "a page of {width_mm} × {height_mm} mm at {dpi} dpi is no image"
                        )));
                    }
                    Ok(px as u32)
                };
                (px(width_mm)?, px(height_mm)?)
            }
        };
        if w == 0 || h == 0 {
            return Err(RenderError::Surface(w, h).into());
        }
        Ok((w, h))
    }
}

/// How [`Session::prepare_raster_export`] renders a PNG, GeoTIFF or JPEG.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RasterExportOptions {
    pub format: RasterFormat,
    pub size: ExportSize,
    /// Bits per sample, 8 or 16. 16 bits are for a GeoTIFF only: the map
    /// is drawn into a 16-bit surface and written as `UInt16` bands.
    pub bits: u8,
    /// The paper colour; `None` is transparent (an alpha channel).
    pub background: Option<Color>,
    /// Also write an ESRI world file (`<stem>.pgw` next to a PNG, `.tfw`
    /// next to a TIFF) and the CRS as `<stem>.prj`. A JPEG always has
    /// them (`.jgw`).
    pub world_file: bool,
    /// The map extent to export, grown to the image's aspect ratio; `None`
    /// is the view. The project's view is not changed.
    pub extent: Option<Bbox>,
}

impl Default for RasterExportOptions {
    fn default() -> Self {
        RasterExportOptions {
            format: RasterFormat::Png,
            size: ExportSize::Pixels {
                width: 1600,
                height: 1000,
                dpi: 72.0,
            },
            bits: 8,
            background: Some(Color::WHITE),
            world_file: false,
            extent: None,
        }
    }
}

impl RasterExportOptions {
    /// Why these options make no image, or `None` when they can; `size` is
    /// the image in pixels.
    fn problem(&self, (width, height): (u32, u32)) -> Option<String> {
        match (self.bits, self.format) {
            (8, _) | (16, RasterFormat::Tiff { .. }) => {}
            (16, _) => return Some("16 bits a sample are for a TIFF export only".into()),
            (bits, _) => {
                return Some(format!("an export has 8 or 16 bits a sample, not {bits}"));
            }
        }
        let RasterFormat::Jpeg { quality } = self.format else {
            return None;
        };
        if !(1..=100).contains(&quality) {
            return Some(format!("the JPEG quality must be 1 to 100, got {quality}"));
        }
        if has_alpha(self.background) {
            return Some(
                "a JPEG has no alpha channel, so it cannot have a transparent background; \
                 export on an opaque background, or as PNG or TIFF"
                    .into(),
            );
        }
        if width > JPEG_MAX_SIDE || height > JPEG_MAX_SIDE {
            return Some(format!(
                "a JPEG is at most {JPEG_MAX_SIDE} pixels a side, not {width} × {height}; \
                 export as PNG or TIFF"
            ));
        }
        None
    }
}

/// How far a [`RasterExportJob`] is: strips of rows written of all strips.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExportProgress {
    pub done_rows: u32,
    pub total_rows: u32,
}

/// What a [`RasterExportJob`] wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RasterExport {
    /// The image, then the world file and `.prj` when asked for.
    pub files: Vec<PathBuf>,
    pub width: u32,
    pub height: u32,
}

/// A raster export ready to run: the display list built for the page and
/// everything needed to draw and georeference it, and nothing of the
/// session, so it runs on any thread while the session (and the app's
/// engine lock) is free; see [`Session::prepare_raster_export`].
#[derive(Debug, Clone)]
pub struct RasterExportJob {
    hazards: catalog_rights::HazardWindow,
    preview_only: bool,
    agent: Option<publication::AgentExportBinding>,
    dl: DisplayList,
    options: RasterExportOptions,
    width: u32,
    height: u32,
    pixels_per_point: f64,
    /// The map extent the image covers exactly, edge to edge.
    extent: Bbox,
    /// The map CRS as WKT, for a GeoTIFF.
    crs_wkt: Option<String>,
    /// Pixel-corner affine for a page or frame raster (ADR 0015).
    frame_transform: Option<[f64; 6]>,
    /// The map CRS as ESRI WKT, for a `.prj`.
    prj: Option<String>,
    tile: u32,
}

impl RasterExportJob {
    /// The image size in pixels.
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// The map extent the image covers, from the outer edge of its first
    /// pixel to the outer edge of its last.
    pub fn extent(&self) -> Bbox {
        self.extent
    }

    /// Map units per pixel, the same across and down.
    pub fn pixel_size(&self) -> f64 {
        self.extent.width() / f64::from(self.width)
    }

    /// GDAL pixel-corner geotransform, including the rotation terms for a frame.
    pub fn geo_transform(&self) -> [f64; 6] {
        self.frame_transform.unwrap_or_else(|| {
            let px = self.pixel_size();
            [self.extent.min_x, px, 0.0, self.extent.max_y, 0.0, -px]
        })
    }

    /// The number of strips [`run`](Self::run) writes, which its progress
    /// counts.
    pub fn strips(&self) -> u32 {
        let tile = self.tile_side();
        self.height.div_ceil(tile.min(self.height))
    }

    /// The side of the tiles: half at 16 bits, so that a strip, of twice
    /// the bytes a pixel, holds as many bytes as at 8 (and GDAL's cache
    /// the same strip's worth of blocks).
    fn tile_side(&self) -> u32 {
        match self.options.bits {
            16 => (self.tile / 2).max(1),
            _ => self.tile,
        }
    }

    /// Render and write the image to `path`, strip by strip, replacing a
    /// file there, then the world file and `.prj` when asked for. After
    /// each strip `progress` hears how many are done; `false` from it
    /// cancels before issuance: the private image is discarded and the result is
    /// [`SessionError::Cancelled`]. Existing output and companion files remain
    /// untouched until the complete checkpoint is issued.
    pub fn run(
        &self,
        path: &Path,
        progress: &mut dyn FnMut(ExportProgress) -> bool,
    ) -> Result<RasterExport, SessionError> {
        self.run_staged(path, progress, None, &|| false).0
    }

    fn run_staged(
        &self,
        path: &Path,
        progress: &mut dyn FnMut(ExportProgress) -> bool,
        handle: Option<&JobHandle>,
        cancelled: &dyn Fn() -> bool,
    ) -> (
        Result<RasterExport, SessionError>,
        Option<map_export::ExportPublication>,
    ) {
        let mut publication = None;
        let result = (|| {
            if self.preview_only {
                return Err(SessionError::Other("A viewing preview cannot be saved as an export. Review the layer’s printing rights.".into()));
            }
            if cancelled()
                || self
                    .agent
                    .as_ref()
                    .is_some_and(publication::AgentExportBinding::stopped)
            {
                return Err(SessionError::Cancelled);
            }
            let control = carto_terrain::TerrainReadControl::new(128 << 20)?;
            let mut staging = map_export::StagedExport::new(path, &control).map_err(|error| {
                SessionError::Write {
                    path: path.to_path_buf(),
                    error,
                }
            })?;
            let check_destination = || match (
                self.frame_transform,
                self.options.format,
                self.options.world_file,
            ) {
                (Some(_), RasterFormat::Png, false) => {
                    page_export::ensure_plain_png_destination(path)
                }
                (Some(_), RasterFormat::Tiff { .. }, _) => {
                    page_export::ensure_no_pam_destination(path)
                }
                _ => Ok(()),
            };
            check_destination()?;
            self.write_image(staging.main(), &mut |p| {
                if let Some(handle) = handle {
                    handle.progress("strips", p.done_rows.into(), Some(p.total_rows.into()));
                }
                progress(p)
                    && !cancelled()
                    && !handle.is_some_and(JobHandle::cancel_requested)
                    && !self
                        .agent
                        .as_ref()
                        .is_some_and(publication::AgentExportBinding::stopped)
            })?;
            check_destination()?;
            let mut files = vec![path.to_path_buf()];
            if self.options.world_file {
                let private = self.write_world_file(staging.main())?;
                for file in private {
                    let target = path
                        .parent()
                        .unwrap_or(Path::new(""))
                        .join(file.file_name().expect("private companion name"));
                    staging
                        .companion(target.clone())
                        .map_err(|e| SessionError::Other(e.to_string()))?;
                    files.push(target);
                }
            }
            let host_stopped = std::cell::Cell::new(false);
            let done = staging.publish_issued(
                || {
                    if cancelled() {
                        host_stopped.set(true);
                        return true;
                    }
                    handle.is_some_and(JobHandle::cancel_requested)
                        || self
                            .agent
                            .as_ref()
                            .is_some_and(publication::AgentExportBinding::stopped)
                },
                |outputs, recovery, issued| {
                    self.hazards.before_issue()?;
                    publication::issue_export(
                        self.agent.as_ref(),
                        handle,
                        outputs,
                        recovery,
                        issued,
                    )
                },
            );
            let outcome =
                if host_stopped.get() && done.state == map_export::ExportCommitState::Uncommitted {
                    Err(SessionError::Cancelled)
                } else {
                    publication::export_publication_result(&done, self.agent.as_ref(), handle)
                };
            let result = outcome.map(|()| RasterExport {
                files,
                width: self.width,
                height: self.height,
            });
            publication = Some(done);
            result
        })();
        (result, publication)
    }

    /// [`run`](Self::run) as the job of `handle` (#497): it starts the job,
    /// reports each strip as stage `strips` and records the outcome, the
    /// files written being its outputs. `false` from `listener`, or a
    /// cancel of the job, cancels as for `run`: the partial image is
    /// deleted. The output is the same as `run`'s.
    pub fn run_job(
        &self,
        handle: JobHandle,
        path: &Path,
        listener: &mut dyn FnMut(ExportProgress) -> bool,
    ) -> Result<RasterExport, SessionError> {
        self.run_job_controlled(handle, path, listener, None)
    }

    fn run_job_controlled(
        &self,
        handle: JobHandle,
        path: &Path,
        listener: &mut dyn FnMut(ExportProgress) -> bool,
        cancelled: Option<&dyn Fn() -> bool>,
    ) -> Result<RasterExport, SessionError> {
        if let Some(agent) = &self.agent {
            agent.validate_handle(&handle)?;
        }
        if let Some(cancelled) = cancelled {
            handle.start_unless_cancelled(cancelled)?;
        } else {
            handle.start()?;
        }
        let (result, published) = self.run_staged(
            path,
            listener,
            Some(&handle),
            cancelled.unwrap_or(&|| false),
        );
        publication::finish_legacy_export(handle, result, published)
    }

    /// Register this export in `jobs` (`export.raster.run`, labelled after
    /// the file) and [`run_job`](Self::run_job) it; a retried idempotency
    /// key returns the existing job and writes nothing. The one entry
    /// point the session, the FFI and the CLI run a raster export job by.
    pub fn run_registered(
        &self,
        jobs: &JobRegistry,
        request: JobRequest,
        path: &Path,
        listener: &mut dyn FnMut(ExportProgress) -> bool,
    ) -> Result<Started<RasterExport>, SessionError> {
        self.run_registered_unless_cancelled(jobs, request, path, listener, &|| false)
    }

    /// [`run_registered`](Self::run_registered) whose caller's own cancel
    /// (`cancelled`, polled while #325's admission holds the job) cancels
    /// the held job through the registry
    /// ([`JobHandle::start_unless_cancelled`]).
    pub fn run_registered_unless_cancelled(
        &self,
        jobs: &JobRegistry,
        request: JobRequest,
        path: &Path,
        listener: &mut dyn FnMut(ExportProgress) -> bool,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Started<RasterExport>, SessionError> {
        if let Some(agent) = &self.agent {
            agent.validate_registry(jobs)?;
        }
        let operation = if self.frame_transform.is_some() {
            "export.frame_raster.run"
        } else {
            "export.raster.run"
        };
        let spec = JobSpec::export_to(operation, path, request);
        let ticket = match &self.agent {
            Some(agent) => agent.register(jobs, spec)?,
            None => jobs.register(spec)?,
        };
        match ticket {
            JobTicket::New(handle) => self
                .run_job_controlled(handle, path, listener, Some(cancelled))
                .map(Started::New),
            JobTicket::Existing(record) => Ok(Started::Existing(record)),
        }
    }

    fn write_image(
        &self,
        path: &Path,
        progress: &mut dyn FnMut(ExportProgress) -> bool,
    ) -> Result<(), SessionError> {
        let write_error = |error| SessionError::Write {
            path: path.to_path_buf(),
            error,
        };
        let total_rows = self.strips();
        let mut done_rows = 0;
        let mut step = || {
            done_rows += 1;
            progress(ExportProgress {
                done_rows,
                total_rows,
            })
        };
        let alpha = has_alpha(self.options.background);
        // The writers report their own errors through `failure`, so that
        // the renderer sees only a stop.
        let mut failure = None;
        let finished = match self.options.format {
            RasterFormat::Png => {
                let file = std::fs::File::create(path).map_err(write_error)?;
                let out = std::io::BufWriter::new(file);
                let mut png =
                    PngWriter::new(out, self.width, self.height, alpha, self.options.size.dpi())
                        .map_err(write_error)?;
                let finished = self.render(&mut |strip| match png.write_strip(strip) {
                    Ok(()) => step(),
                    Err(e) => {
                        failure = Some(write_error(e));
                        false
                    }
                })?;
                if finished && failure.is_none() {
                    png.finish().map_err(write_error)?;
                }
                finished
            }
            RasterFormat::Tiff { compression } => {
                let wkt = self.crs_wkt.as_deref().unwrap_or_default();
                let layout = GeoTiffLayout {
                    width: self.width,
                    height: self.height,
                    alpha,
                    bits: self.options.bits,
                    compression,
                };
                let mut tiff = GeoTiffWriter::create(
                    path,
                    layout,
                    self.geo_transform(),
                    wkt,
                    self.options.size.dpi(),
                )?;
                let mut strips = self.strip_renderer()?;
                let mut finished = true;
                while let Some(strip) = strips.next_strip()? {
                    if let Err(e) = tiff.write_strip(strip.y, strip.height, &strip.rgba) {
                        failure = Some(e.into());
                    }
                    if failure.is_some() || !step() {
                        finished = false;
                        break;
                    }
                }
                if finished {
                    tiff.finish()?;
                }
                finished
            }
            RasterFormat::Jpeg { quality } => {
                let file = std::fs::File::create(path).map_err(write_error)?;
                let out = std::io::BufWriter::new(file);
                let mut strips = self.strip_renderer()?;
                match write_jpeg(
                    &mut strips,
                    out,
                    quality,
                    self.options.size.dpi(),
                    &mut |_| step(),
                ) {
                    Ok(finished) => finished,
                    Err(JpegError::Render(e)) => return Err(e.into()),
                    Err(JpegError::Write(e)) => return Err(write_error(e)),
                }
            }
        };
        match failure {
            Some(e) => Err(e),
            None if !finished => Err(SessionError::Cancelled),
            None => Ok(()),
        }
    }

    /// The renderer of the strips, at the export's bits.
    fn strip_renderer(&self) -> Result<StripRenderer<'_>, SessionError> {
        let depth = match self.options.bits {
            16 => SampleDepth::Sixteen,
            _ => SampleDepth::Eight,
        };
        Ok(StripRenderer::new(
            &self.dl,
            self.pixels_per_point,
            (self.width, self.height),
            self.options.background,
            self.tile_side(),
            depth,
        )?)
    }

    /// Draw the strips into `sink`; `Ok(false)` when it stopped them.
    fn render(&self, sink: &mut dyn FnMut(&Strip) -> bool) -> Result<bool, SessionError> {
        Ok(render_tiled(
            &self.dl,
            self.pixels_per_point,
            (self.width, self.height),
            self.options.background,
            self.tile,
            &mut |strip| Ok(sink(strip)),
        )?)
    }

    /// The image as PNG bytes, as [`run`](Self::run) would write it.
    pub fn png_bytes(&self) -> Result<Vec<u8>, SessionError> {
        let mut png = PngWriter::new(
            Vec::new(),
            self.width,
            self.height,
            has_alpha(self.options.background),
            self.options.size.dpi(),
        )
        .map_err(|_| RenderError::Encode)?;
        let mut failed = false;
        self.render(&mut |strip| {
            failed = png.write_strip(strip).is_err();
            !failed
        })?;
        if failed {
            return Err(RenderError::Encode.into());
        }
        Ok(png.finish().map_err(|_| RenderError::Encode)?)
    }

    /// `<stem>.pgw`/`.tfw`/`.jgw` and `<stem>.prj` next to `path`.
    fn write_world_file(&self, path: &Path) -> Result<Vec<PathBuf>, SessionError> {
        let world = path.with_extension(self.options.format.world_file_extension());
        let prj = path.with_extension("prj");
        let write = |file: &Path, text: String| {
            std::fs::write(file, text).map_err(|error| SessionError::Write {
                path: file.to_path_buf(),
                error,
            })
        };
        write(&world, world_file_text(&self.geo_transform()))?;
        write(&prj, self.prj.clone().unwrap_or_default())?;
        let mut files = vec![world, prj];
        if self.options.format == RasterFormat::Png
            && let Some(affine) = self.frame_transform
        {
            let wkt = self
                .crs_wkt
                .as_deref()
                .ok_or_else(|| SessionError::Other("The frame CRS is unavailable.".into()))?;
            files.push(carto_data::write_png_georeference(path, wkt, &affine)?);
        }
        Ok(files)
    }
}

/// The viewport, in points, of a `width`×`height`-pixel image of `extent`
/// (already of the image's aspect) at `pixels_per_point`. A page whose size
/// in points is not whole gets the next whole number of points, and the
/// extent is grown to the right and down by the same fraction, so that the
/// map scale is exactly the page's and `scene × pixels_per_point` puts
/// every map coordinate on the image's own pixel grid; the extra fraction
/// of a point falls outside the image. At 72 dpi this is
/// `Viewport::fit(extent, width, height)`.
fn page_viewport(extent: Bbox, width: u32, height: u32, pixels_per_point: f64) -> Viewport {
    let page_w = f64::from(width) / pixels_per_point;
    let page_h = f64::from(height) / pixels_per_point;
    // Ignore what is rounding error in the division.
    let whole = |v: f64| (v - 1e-6).ceil().max(1.0) as u32;
    let (w, h) = (whole(page_w), whole(page_h));
    if f64::from(w) == page_w && f64::from(h) == page_h {
        return Viewport {
            extent,
            width_px: w,
            height_px: h,
        };
    }
    // Map units per point.
    let unit = extent.width() / page_w;
    Viewport {
        extent: Bbox::new(
            extent.min_x,
            extent.max_y - f64::from(h) * unit,
            extent.min_x + f64::from(w) * unit,
            extent.max_y,
        ),
        width_px: w,
        height_px: h,
    }
}

/// An ESRI world file for GDAL's geotransform `gt`: x size, the two
/// rotations, y size (negative), then the centre of the top-left pixel.
fn world_file_text(gt: &[f64; 6]) -> String {
    let centre_x = gt[0] + gt[1] / 2.0 + gt[2] / 2.0;
    let centre_y = gt[3] + gt[4] / 2.0 + gt[5] / 2.0;
    [gt[1], gt[4], gt[2], gt[5], centre_x, centre_y]
        .iter()
        .map(|v| format!("{v}\n"))
        .collect()
}

/// A field calculator check's answer: DuckDB's objection
/// ([`DataError::Db`]) as its first line, apart from failures of another
/// kind (no database).
fn column_check(
    checked: Result<String, DataError>,
) -> Result<Result<String, String>, SessionError> {
    match checked {
        Ok(data_type) => Ok(Ok(data_type)),
        Err(DataError::Db(e)) => Ok(Err(e
            .to_string()
            .lines()
            .next()
            .unwrap_or_default()
            .trim_end()
            .to_string())),
        Err(e) => Err(e.into()),
    }
}

/// Refuse a name for a new column that is empty or holds anything but
/// letters, digits, `_` and spaces. It is quoted wherever it is used, so
/// that is a rule for names that read well in SQL (`"per km2"`), not for
/// safety. A feature id's name is refused too ([`check_not_feature_id`]).
fn check_column_name(name: &str) -> Result<(), SessionError> {
    if name.is_empty() {
        return Err(SessionError::Other("a column needs a name".into()));
    }
    check_not_feature_id(name)?;
    carto_data::check_user_identifier(name)?;
    if !name
        .chars()
        .all(|c| c.is_alphanumeric() || c == '_' || c == ' ')
    {
        return Err(SessionError::Other(format!(
            "“{name}” is not a column name: use letters, digits, _ and spaces"
        )));
    }
    Ok(())
}

/// Refuse `rowid`, in any case, as a column the field calculator adds or
/// changes. Feature ids are DuckDB's `rowid` pseudo-column, and a table
/// column of that name shadows it: every `rowid` of the render, the label
/// overrides and the data commands' backups would then read the column's
/// values instead of the features' ids.
fn check_not_feature_id(name: &str) -> Result<(), SessionError> {
    if name.eq_ignore_ascii_case("rowid") {
        return Err(SessionError::Other(format!(
            "“{name}” is the name of the features' ids"
        )));
    }
    Ok(())
}

pub struct Session {
    agent_epoch: std::sync::Arc<agent_control::AgentEpoch>,
    active_agent_control: Option<AgentRunControl>,
    active_native_document_effect: Option<AgentNativeEffectProof>,
    #[cfg(test)]
    native_replacement_before_publication: Option<std::sync::Arc<std::sync::Barrier>>,
    #[cfg(test)]
    native_context_before_publication: Option<std::sync::Arc<std::sync::Barrier>>,
    #[cfg(test)]
    package_snapshot_before_publication: Option<std::sync::Arc<std::sync::Barrier>>,
    #[cfg(test)]
    native_identity_before_publication: Option<std::sync::Arc<std::sync::Barrier>>,
    #[cfg(test)]
    native_initial_package_before_issuance: Option<std::sync::Arc<std::sync::Barrier>>,
    /// Private per-session budget injection for holding real descriptor reads;
    /// never replaces process admission or changes non-test source authority.
    #[cfg(test)]
    terrain_source_validation_control: Option<carto_terrain::TerrainReadControl>,
    /// Mutation-test hook (#510): skip the project revision guard so a test
    /// can show the committed `int05-stale-revision` eval case fails without
    /// it. Compiled only into this crate's own tests; no other build has it.
    #[cfg(test)]
    pub(crate) disable_revision_guard: bool,
    terrain_assets: TerrainAssetStore,
    terrain_scene: Option<std::sync::Arc<terrain_render::TerrainSceneController>>,
    terrain_authoring: terrain::TerrainAuthoringState,
    project: Project,
    history: History,
    db: Option<Database>,
    /// Monotonic within this session, including data undo/redo and failed
    /// operations that may already have replaced a table.
    data_revision: u64,
    package_dir: Option<PathBuf>,
    cli_origin: Option<Box<package_io::CliOrigin>>,
    /// `Some(n)` when the source this session read had schema `n`, older
    /// than the current one, and this session has not itself written the
    /// package since: the document id and revision were assigned on load
    /// and are not on disk (#521). An AppKit in-place save does not clear
    /// it; the next read of the package reports the current schema.
    migrated_from_schema: Option<u32>,
    /// The open document a migrated reload of its own package borrowed its
    /// identity from ([`inherit_legacy_identity`](Self::inherit_legacy_identity)).
    inherited_identity_from: Option<carto_core::DocumentId>,
    // NSDocument owns package I/O but still supplies a root for derived tile caches.
    tile_cache_directory: Option<PathBuf>,
    /// The canvas scene, reused across frames while only the view moves.
    scene: SceneCache,
    /// The package's assets (`assets/`), in memory: written into a package
    /// directory as they are imported when the session has one, and by
    /// [`save_package`](Self::save_package).
    assets: Assets,
    /// The warnings of the scene drawn last; see
    /// [`last_render_warnings`](Self::last_render_warnings).
    last_warnings: RefCell<Vec<String>>,
    /// The Layout canvas's last compiled page (#844), reused while nothing
    /// it was built from changed (`page_canvas`).
    page_canvas: RefCell<Option<page_canvas::CompiledPage>>,
    page_terrain: RefCell<page_terrain::PageTerrain>,
    /// Recent locally prepared clipboard digests, never arbitrary pasteboard data.
    clipboard_copies: RefCell<std::collections::VecDeque<[u8; 32]>>,
    /// The labels of the last canvas frame; see
    /// [`placed_labels`](Self::placed_labels).
    canvas_labels: CanvasLabels,
    /// The database connection of the data commands in the history.
    data: DataLink,
    preparing_data_link: Option<DataLink>,
    /// Backup tables named so far, for the next one's name.
    undo_tables: u64,
    /// A command the next [`import_vector`](Self::import_vector) runs last
    /// in its transaction, so tests can make an import fail part way.
    #[cfg(test)]
    import_failure: Option<Box<dyn carto_core::command::Command>>,
    // Keep the private package directory alive until database/history handles drop.
    package_working: Option<std::sync::Arc<tempfile::TempDir>>,
    /// Who makes the changes [`Session::take_change_events`] reports,
    /// as the caller declared it (#496); the session never guesses.
    change_origin: ChangeOrigin,
    /// The session's jobs (#497): exports, prepared imports and mirrored
    /// terrain renders. Shared with job handles, independent of any lock.
    jobs: std::sync::Arc<JobRegistry>,
    /// Calls staged for approval, granted ones and scope grants (#322): in
    /// memory only, never in `project.json`.
    approvals: policy::Approvals,
    /// The host context, user constraints and recent changes (#323).
    context: host_context::ContextState,
    /// The job journal root (#538); `None` journals nothing.
    job_journal_root: Option<PathBuf>,
    /// Only the most recent Add can match the current revision. For a plan
    /// without checkpoint permission keep its IDs in memory, never its bytes.
    add_without_checkpoint: Option<(String, JobId)>,
    /// Prepared and recent agent change-sets (#44): in memory only.
    changesets: changeset::ChangeSetLedger,
    proposals: proposal::ProposalLedger,
    label_visual: label_visual::LabelVisualLedger,
    /// Offset and outline-stroke previews (#889): in memory only.
    art_path_previews: art_offset::PathPreviews,
    #[cfg(test)]
    terrain_inspection_test_control: Option<carto_terrain::TerrainReadControl>,
    #[cfg(test)]
    terrain_inspection_test_url_resolver:
        Option<std::sync::Arc<carto_data::terrain::TerrainUrlResolver>>,
    #[cfg(test)]
    terrain_job_test_control: Option<carto_terrain::TerrainReadControl>,
    #[cfg(test)]
    terrain_job_test_url_resolver: Option<std::sync::Arc<carto_data::terrain::TerrainUrlResolver>>,
    #[cfg(test)]
    terrain_job_before_publication: Option<std::sync::Arc<jobs::TerrainJobPublicationGate>>,
    #[cfg(any(test, feature = "test-support"))]
    database_query_test_configuration: Option<database_read::QueryTestConfiguration>,
    /// The catalog search, plan and acquisition read instead of the bundled
    /// one (#336: the loopback fixture provider); `None`: the bundled one.
    acquisition_catalog: Option<std::sync::Arc<carto_catalog::Catalog>>,
    outdoor_checks: std::collections::BTreeMap<
        carto_catalog::outdoors::OutdoorSource,
        carto_catalog::outdoors::OutdoorListing,
    >,
    /// User-selected PBF paths for this document. Never persisted.
    osm_selection: Option<acquisition::osm::LocalSelection>,
    /// Where connection profiles' secrets are resolved (#338); `None`: no
    /// profile is connected.
    acs_pending: Option<acs::Pending>,
    credential_store: Option<std::sync::Arc<dyn credentials::CredentialStore>>,
    /// The latest scene search of each STAC dataset (#347), session memory
    /// only: a plan naming its scenes pins their identity from it.
    scene_searches: std::collections::BTreeMap<String, stac::CachedSceneSearch>,
    /// The staged catalog refresh preview (#360): one per session, a newer
    /// one replaces it, applying takes it.
    staged_refresh: Option<Box<acquisition::PreparedRefresh>>,
    /// Only the most recently registered preview may replace the staged one.
    latest_refresh_job: RefCell<Option<JobId>>,
    /// The National Map products URL the USGS search reads (#354); `None`:
    /// [`carto_catalog::TNM_PRODUCTS_URL`]. Set only by
    /// `set_catalog_usgs_base_url` (tests, the CLI's hidden flag).
    tnm_api_url: Option<String>,
    /// The property columns and row count of the tile table snapshot read
    /// last (#273), fixed while its digest holds, so a page does not
    /// recompute them.
    tile_snapshot_facts: RefCell<Option<tile_table::SnapshotFacts>>,
}

impl Session {
    pub fn new(name: impl Into<String>) -> Self {
        carto_terrain::mark_native_runtime_started();
        carto_data::runtime::begin_use();
        Session {
            agent_epoch: std::sync::Arc::new(agent_control::AgentEpoch::default()),
            active_agent_control: None,
            active_native_document_effect: None,
            #[cfg(test)]
            native_replacement_before_publication: None,
            #[cfg(test)]
            native_context_before_publication: None,
            #[cfg(test)]
            package_snapshot_before_publication: None,
            #[cfg(test)]
            native_identity_before_publication: None,
            #[cfg(test)]
            native_initial_package_before_issuance: None,
            #[cfg(test)]
            terrain_source_validation_control: None,
            #[cfg(test)]
            disable_revision_guard: false,
            terrain_assets: TerrainAssetStore::default(),
            terrain_scene: None,
            terrain_authoring: terrain::TerrainAuthoringState::default(),
            package_working: None,
            project: Project::new(name),
            history: History::new(),
            db: None,
            data_revision: 0,
            package_dir: None,
            cli_origin: None,
            migrated_from_schema: None,
            inherited_identity_from: None,
            tile_cache_directory: None,
            scene: SceneCache::new(),
            assets: Assets::new(),
            last_warnings: RefCell::default(),
            page_canvas: RefCell::default(),
            page_terrain: RefCell::default(),
            clipboard_copies: RefCell::default(),
            canvas_labels: CanvasLabels::default(),
            data: DataLink::default(),
            preparing_data_link: None,
            undo_tables: 0,
            #[cfg(test)]
            import_failure: None,
            change_origin: ChangeOrigin::Manual,
            jobs: std::sync::Arc::new(JobRegistry::new()),
            approvals: policy::Approvals::default(),
            context: host_context::ContextState::default(),
            job_journal_root: None,
            add_without_checkpoint: None,
            changesets: changeset::ChangeSetLedger::default(),
            proposals: proposal::ProposalLedger::default(),
            label_visual: Default::default(),
            art_path_previews: Default::default(),
            #[cfg(test)]
            terrain_inspection_test_control: None,
            #[cfg(test)]
            terrain_inspection_test_url_resolver: None,
            #[cfg(test)]
            terrain_job_test_control: None,
            #[cfg(test)]
            terrain_job_test_url_resolver: None,
            #[cfg(test)]
            terrain_job_before_publication: None,
            #[cfg(any(test, feature = "test-support"))]
            database_query_test_configuration: None,
            osm_selection: None,
            acquisition_catalog: None,
            outdoor_checks: Default::default(),
            acs_pending: None,
            credential_store: None,
            scene_searches: Default::default(),
            staged_refresh: None,
            latest_refresh_job: RefCell::default(),
            tnm_api_url: None,
            tile_snapshot_facts: RefCell::default(),
        }
    }

    /// Change the map CRS (`EPSG:8857`, a bare EPSG code, `ESRI:54030`, a PROJ
    /// string or WKT) and zoom to the data in it. Layers are reprojected on
    /// the fly, so this is cheap.
    ///
    /// Returns `false`, and records nothing, when the project is already in
    /// that CRS (`3857`, `epsg:3857` and `EPSG:3857` are the same).
    ///
    /// Everything that can fail runs before the project changes: GDAL
    /// validates the definition, DuckDB checks that `ST_Transform` can use it
    /// (in a scratch database when the project has none yet, so an empty
    /// project cannot store a CRS its first import would fail on), and the new
    /// extent is computed. An error leaves the project and the history
    /// untouched. A change records exactly one undo step ("Change projection",
    /// holding the CRS and the view), which is what callers mirroring the
    /// history step by step rely on.
    pub fn set_crs(&mut self, definition: &str) -> Result<bool, SessionError> {
        let crs = Crs::parse_auth_string(definition);
        if crs == self.project.crs {
            return Ok(false);
        }
        let target = crs.to_auth_string();
        carto_data::validate_crs(&target)?;
        match &self.db {
            Some(db) => db.check_crs(&target)?,
            None => Database::open_in_memory()?.check_crs(&target)?,
        }
        let view = self.data_extent_in(&target)?.map(|extent| View {
            extent,
            ..self.project.view.clone()
        });
        self.history
            .transaction(&mut self.project, "Change projection", |h, p| {
                h.execute(p, Box::new(SetCrs::new(crs)))?;
                if let Some(view) = view {
                    h.execute(p, Box::new(SetView::new(view)))?;
                }
                Ok::<_, SessionError>(())
            })?;
        self.terrain_model_changed();
        Ok(true)
    }

    /// The map CRS as an auth string or definition, e.g. `EPSG:3857`.
    pub fn crs(&self) -> String {
        self.project.crs.to_auth_string()
    }

    /// Replace the document after its contents were loaded/validated. Native
    /// scene/job hooks and the journal root survive; jobs, history, prepared
    /// edit authority and authorization from the old session do not. Reopening
    /// the same identity advances its revision and retains invalidated change-set
    /// inspection/retry records. Another document gets no old-map metadata.
    pub fn replace_document(&mut self, replacement: Session) -> Result<(), SessionError> {
        self.replace_document_with_destination(replacement, None)
    }

    pub(crate) fn replace_document_with_destination(
        &mut self,
        mut replacement: Session,
        destination: Option<&Path>,
    ) -> Result<(), SessionError> {
        self.terrain_render_status();
        // A migrated reload of this package keeps this document's identity;
        // a refusal leaves jobs and the live document untouched.
        self.inherit_legacy_identity(&mut replacement)?;
        // Candidate loading/validation happens before this call. Refusal keeps
        // the old document and admission active; successful retirement forbids
        // an already-prepared export from registering against the old session.
        if let Some(destination) = destination {
            self.jobs
                .require_quiescent_except(self.initial_package_checkpoint_job_id().as_deref())?;
            if !self.write_native_initial_package(&mut replacement, destination)? {
                let saved = self.run_inline_staged(JobSpec::export("document.project.open_blank",JobRequest::default()), |_| {
                    let contents = replacement.complete_package_write(replacement.snapshot_package_write()?.prepare()?)?;
                    let stage=publication::PublicationStage::new(destination)?;
                    let manifest=contents.write_contents(stage.candidate(),destination.exists().then_some(destination))?;
                    Ok((stage,(contents,manifest)))
                }, |(contents,manifest)|serde_json::json!({"manifest":manifest,"document_id":contents.project().document_id,"written_revision":contents.project().revision,"path":destination,"rollback_scope":"document-only"}), |_,_|{})?;
                if let Started::New((contents, _)) = saved {
                    replacement.record_package_write(&contents, destination.to_path_buf());
                }
            }
        }
        self.jobs.retire_if_quiescent()?;
        let scene_observer = self.scene.observer();
        let hooks = self.jobs.host_hooks();
        let journal_root = self.job_journal_root.clone();
        if replacement.acquisition_catalog.is_none() {
            replacement.acquisition_catalog = self.acquisition_catalog.clone();
        }
        if replacement.credential_store.is_none() {
            replacement.credential_store = self.credential_store.clone();
        }
        if replacement.scene_searches.is_empty() {
            replacement.scene_searches = self.scene_searches.clone();
            // A reopened document must review Collection 1 pixels in its own session.
            replacement
                .scene_searches
                .remove(carto_catalog::SENTINEL_C1_DATASET);
        }
        if replacement.tnm_api_url.is_none() {
            replacement.tnm_api_url = self.tnm_api_url.clone();
        }
        let same_document = replacement.document_id() == self.document_id();
        replacement.set_change_origin(self.change_origin());
        replacement.continue_revision(self.document_id(), self.revision());
        if replacement.document_id() == self.document_id() {
            replacement.context = self
                .context
                .for_replacement(&replacement.project, replacement.revision());
        }
        replacement
            .history
            .inherit_native_ordering(&self.history.native_history_control());
        #[cfg(test)]
        if let Some(gate) = self.native_replacement_before_publication.take() {
            gate.wait();
            gate.wait();
        }
        let proof = self.active_native_document_effect.clone();
        let epoch = self.agent_epoch.clone();
        let publication = epoch.publication();
        if epoch.is_invalidated() {
            drop(publication);
            self.jobs.resume_after_failed_replacement();
            let message = proof.as_ref().map_or_else(
                || "Document incarnation closed before replacement publication".into(),
                |proof| {
                    Outcome::Denied {
                        diagnostic: None,
                        reason_code: "host.document_closed_or_replaced".into(),
                        scope: proof.operation_id().into(),
                    }
                    .to_json()
                },
            );
            return Err(SessionError::Other(message));
        }
        if let Some(proof) = &proof
            && let Err(refusal) = self.probe_native_effect(proof, proof.operation_id())
        {
            drop(publication);
            self.jobs.resume_after_failed_replacement();
            return Err(SessionError::Other(
                refusal.outcome(proof.operation_id()).to_json(),
            ));
        }
        // Only prepared owner moves belong under the epoch publication gate.
        if same_document {
            replacement
                .changesets
                .inherit_replaced_document(&mut self.changesets);
        }
        let previous = std::mem::replace(self, replacement);
        drop(publication);
        drop(previous);
        self.changesets.release_invalidated_snapshots();
        // Drop the old session (and release its journal lock) before opening
        // the journal of a reloaded package with the same document identity.
        self.set_scene_observer(scene_observer);
        self.jobs.set_host_hooks(hooks);
        self.set_job_journal_directory(journal_root);
        Ok(())
    }

    pub fn open_package(dir: &Path) -> Result<Self, SessionError> {
        package_io::open_package(dir)
    }

    /// Save into a package directory, creating it if needed. The database is
    /// copied into the package on first save and on Save As; the assets are
    /// written into its `assets/` (files there that are no asset are kept).
    pub fn save_package(&mut self, dir: &Path) -> Result<Manifest, SessionError> {
        package_io::save_package(self, dir)
    }

    pub fn project(&self) -> &Project {
        &self.project
    }

    /// Copy the file at `path` into the package's assets, under its file
    /// name, or `name-2.ext` (`-3`, …) when an asset has that name already;
    /// returns the asset's name, which styles refer to it by (an SVG
    /// marker's `asset`). With a package directory the file is written into
    /// its `assets/` at once; without one it is kept in memory until
    /// [`save_package`](Self::save_package). Not an undoable edit: assets
    /// are not part of the project model, and one no style uses is
    /// harmless.
    pub fn import_asset(&mut self, path: &Path) -> Result<String, SessionError> {
        self.import_asset_job(path, JobRequest::default())?
            .into_new()
    }

    /// [`import_asset`](Self::import_asset) of `bytes` named `file_name`
    /// (de-duplicated likewise), for callers that hold the file's contents
    /// (the app's document reading, a drop).
    pub fn add_asset(&mut self, file_name: &str, bytes: Vec<u8>) -> Result<String, SessionError> {
        self.add_asset_job(file_name, bytes, JobRequest::default())?
            .into_new()
    }

    /// Replace every asset with `files` (name and bytes), as when the app
    /// reads a document's `assets/`. Names must be plain file names; on an
    /// error nothing changes.
    pub fn set_assets(&mut self, files: Vec<(String, Vec<u8>)>) -> Result<(), SessionError> {
        let mut assets = Assets::new();
        for (name, bytes) in files {
            assets
                .insert(&name, bytes)
                .map_err(|e| SessionError::Other(e.to_string()))?;
        }
        self.assets = assets;
        Ok(())
    }

    /// The package's assets, by name.
    pub fn list_assets(&self) -> Vec<AssetInfo> {
        self.assets
            .iter()
            .map(|(name, asset)| AssetInfo {
                name: name.to_string(),
                bytes: asset.bytes.len() as u64,
                kind: Asset::kind(name).to_string(),
            })
            .collect()
    }

    /// The bytes of the asset `name`.
    pub fn asset_data(&self, name: &str) -> Result<Vec<u8>, SessionError> {
        self.assets
            .get(name)
            .map(|a| a.bytes.to_vec())
            .ok_or_else(|| SessionError::Other(format!("no asset named “{name}” in the package")))
    }

    /// How scenes are built for exports: every feature, labels, the assets.
    fn export_scene_options(&self) -> SceneOptions {
        SceneOptions {
            assets: self.assets.clone(),
            package_dir: self.raster_package_dir().map(Path::to_path_buf),
            ..SceneOptions::default()
        }
    }

    /// Set only the derived-cache root for a document whose database lives
    /// in a working copy. This never redirects database reads or saves.
    pub fn set_tile_cache_directory(&mut self, path: Option<PathBuf>) {
        self.tile_cache_directory = path;
    }

    /// Adopt AppKit's published document URL after Open, Save or Save As.
    /// This metadata-only update redirects package assets and derived caches,
    /// never the private working database. Do not pass a temporary save URL.
    /// `None` detaches an untitled document from its previous package.
    pub fn set_native_package_location(
        &mut self,
        path: Option<PathBuf>,
    ) -> Result<(), SessionError> {
        if path.as_ref().is_some_and(|path| !path.is_absolute()) {
            return Err(SessionError::Other(
                "The published document package location must be an absolute path".into(),
            ));
        }
        self.package_dir = path.clone();
        self.tile_cache_directory = path;
        self.scene.set_package_dir(self.package_dir.as_deref());
        Ok(())
    }

    fn raster_package_dir(&self) -> Option<&Path> {
        self.tile_cache_directory
            .as_deref()
            .or(self.package_dir.as_deref())
    }

    pub fn package_dir(&self) -> Option<&Path> {
        self.package_dir.as_deref()
    }

    pub fn project_json(&self) -> Result<String, SessionError> {
        Ok(self.project.to_json()?)
    }

    pub fn manifest_json(&self) -> Result<String, SessionError> {
        Ok(Manifest {
            schema_version: self.project.schema_version,
            ..Manifest::new()
        }
        .to_json()?)
    }

    /// Replace the project model (used by the app's document loading). The
    /// undo history is cleared.
    pub fn load_project_json(&mut self, json: &str) -> Result<(), SessionError> {
        let mut project = Project::from_json(json)?;
        layer_source::validate_frozen_sources(&project.layers)?;
        let migrated = package_io::source_schema_version(json)?;
        let epoch = self.agent_epoch.clone();
        if epoch.is_invalidated() {
            return Err(SessionError::Other("Document incarnation is closed".into()));
        }
        // All validation, authoring teardown and metadata copies precede the
        // bounded owner move. Close acknowledgement never waits for this work.
        let approvals = self.approvals.for_document_replacement();
        let changesets =
            (project.document_id != self.document_id()).then(changeset::ChangeSetLedger::default);
        self.close_terrain_authoring();
        let authoring = terrain::TerrainAuthoringState::default();
        let assets = TerrainAssetStore::default();
        let mut history = History::new_at(project.revision);
        if project.document_id == self.document_id() {
            let base = project.revision.max(self.revision());
            project.revision = base;
            history = History::new_at(base + 1);
            history.set_origin(match self.change_origin() {
                ChangeOrigin::Manual => carto_core::command::HistoryOrigin::Manual,
                ChangeOrigin::Agent => carto_core::command::HistoryOrigin::Agent,
                ChangeOrigin::Cli => carto_core::command::HistoryOrigin::Cli,
            });
            history.note_external_change(
                &mut project,
                "Replace document",
                carto_core::command::ChangeSet::whole_document(),
            );
        }
        history.inherit_native_ordering(&self.history.native_history_control());
        let context = if project.document_id == self.document_id() {
            self.context.for_replacement(&project, project.revision)
        } else {
            host_context::ContextState::default()
        };
        let next_epoch = std::sync::Arc::new(agent_control::AgentEpoch::default());
        let publication = epoch.publication();
        if epoch.is_invalidated() {
            drop(publication);
            return Err(SessionError::Other(
                "Document incarnation closed before JSON publication".into(),
            ));
        }
        let displaced = (
            std::mem::replace(&mut self.history, history),
            std::mem::replace(&mut self.project, project),
            std::mem::replace(&mut self.terrain_authoring, authoring),
            std::mem::replace(&mut self.terrain_assets, assets),
            std::mem::replace(&mut self.agent_epoch, next_epoch),
            std::mem::replace(&mut self.context, context),
            std::mem::replace(&mut self.approvals, approvals),
            std::mem::take(&mut self.proposals),
            std::mem::take(&mut self.label_visual),
            std::mem::take(&mut self.art_path_previews),
            changesets.map(|ledger| std::mem::replace(&mut self.changesets, ledger)),
        );
        epoch.mark_invalidated();
        drop(publication);
        epoch.finish_invalidation();
        self.changesets.document_replaced();
        drop(displaced);
        self.migrated_from_schema = migrated;
        self.scene.invalidate();
        self.sync_job_journal();
        Ok(())
    }

    /// Attach the package's database after the document knows where it lives.
    /// Backup tables data commands left in it are dropped, as
    /// [`open_package`](Self::open_package) drops them: the app attaches the
    /// database when it opens a document, with an empty history.
    pub fn attach_database(&mut self, path: &Path) -> Result<(), SessionError> {
        let db = Database::open(path)?;
        drop_undo_tables(&db)?;
        self.db = Some(db);
        self.relink_data()?;
        self.invalidate_data();
        Ok(())
    }

    /// Point the data commands in the history at the project's database
    /// after it was replaced, so that their undo changes the tables the
    /// project now reads.
    fn relink_data(&self) -> Result<(), SessionError> {
        if let (Some(linked), Some(db)) = (self.data.database_id(), &self.db)
            && linked != db.id()
        {
            self.data.set(db.try_clone()?);
        }
        Ok(())
    }

    /// The link for a new data command, to the project's database.
    fn data_link(&self) -> Result<DataLink, SessionError> {
        let db = self.db.as_ref().ok_or(SessionError::NoDatabase)?;
        if self.data.database_id() != Some(db.id()) {
            self.data.set(db.try_clone()?);
        }
        Ok(self
            .preparing_data_link
            .as_ref()
            .unwrap_or(&self.data)
            .clone())
    }

    pub fn database(&self) -> Option<&Database> {
        self.db.as_ref()
    }

    /// The layer tree, flattened depth first in drawing order; see
    /// [`LayerSummary`].
    pub fn list_layers(&self) -> Vec<LayerSummary> {
        fn walk(
            catalog: &carto_catalog::Catalog,
            layers: &[Layer],
            parent: Option<LayerId>,
            depth: u32,
            out: &mut Vec<LayerSummary>,
        ) {
            for l in layers {
                let source = layer_source::summary_of(catalog, l);
                out.push(LayerSummary {
                    attribution: match &l.kind {
                        // A catalog layer's credit (#57).
                        _ if source.is_some() => {
                            source.as_ref().and_then(|s| s.attribution.clone())
                        }
                        LayerKind::Raster { source, .. } => source.attribution().map(str::to_owned),
                        LayerKind::Vector {
                            source: VectorSource::Tiles { attribution, .. },
                            ..
                        } => attribution.clone(),
                        _ => None,
                    },
                    id: l.id.to_string(),
                    name: l.name.clone(),
                    kind: l.kind.type_name().to_string(),
                    visible: l.visible,
                    depth,
                    parent_id: parent.map(|p| p.to_string()),
                    opacity: l.opacity,
                    blend: l.blend.name().to_string(),
                    locked: l.locked,
                    assistant_protected: l.assistant_protected,
                    min_scale: l.min_scale,
                    max_scale: l.max_scale,
                    source,
                });
                if let Some(children) = l.children() {
                    walk(catalog, children, Some(l.id), depth + 1, out);
                }
            }
        }
        let mut out = Vec::new();
        walk(self.catalog(), &self.project.layers, None, 0, &mut out);
        out
    }

    /// One layer's row of [`list_layers`](Self::list_layers).
    pub fn layer(&self, id: &str) -> Result<LayerSummary, SessionError> {
        self.layer_summary(self.existing_layer(id)?)
    }

    /// [`layer_summary`](Self::layer_summary) for the acquisition seam.
    pub(crate) fn layer_summary_of(&self, id: LayerId) -> Result<LayerSummary, SessionError> {
        self.layer_summary(id)
    }

    /// The in-memory project database a raster layer renders through, as
    /// an imported raster opens it.
    pub(crate) fn ensure_raster_database(&mut self) -> Result<(), SessionError> {
        if self.db.is_none() {
            self.db = Some(Database::open_in_memory()?);
        }
        Ok(())
    }

    fn layer_summary(&self, id: LayerId) -> Result<LayerSummary, SessionError> {
        let id = id.to_string();
        self.list_layers()
            .into_iter()
            .find(|l| l.id == id)
            .ok_or(SessionError::LayerNotFound(id))
    }

    fn parse_id(id: &str) -> Result<LayerId, SessionError> {
        id.parse()
            .map_err(|_| SessionError::LayerNotFound(id.to_string()))
    }

    /// The id of a layer in the project.
    fn existing_layer(&self, id: &str) -> Result<LayerId, SessionError> {
        let layer_id = Self::parse_id(id)?;
        match self.project.layer(layer_id) {
            Some(_) => Ok(layer_id),
            None => Err(SessionError::LayerNotFound(id.to_string())),
        }
    }

    /// Refuse to change a layer that is locked or in a locked group.
    fn check_unlocked(&self, id: LayerId) -> Result<(), SessionError> {
        let Some(holder) = self.project.lock_holder(id) else {
            return Ok(());
        };
        Err(SessionError::Locked(if holder.id == id {
            format!("layer “{}” is locked", holder.name)
        } else {
            let name = self.project.layer(id).map_or("", |l| l.name.as_str());
            format!("layer “{name}” is in locked group “{}”", holder.name)
        }))
    }

    /// [`check_unlocked`](Self::check_unlocked), and refuse a group with a
    /// locked layer anywhere inside it: removing or ungrouping it would take
    /// that layer with it.
    fn check_unlocked_within(&self, id: LayerId) -> Result<(), SessionError> {
        fn locked_inside(layer: &Layer) -> Option<&Layer> {
            layer
                .children()?
                .iter()
                .find_map(|c| if c.locked { Some(c) } else { locked_inside(c) })
        }
        self.check_unlocked(id)?;
        match self.project.layer(id).and_then(locked_inside) {
            Some(locked) => Err(SessionError::Locked(format!(
                "layer “{}” is locked",
                locked.name
            ))),
            None => Ok(()),
        }
    }

    /// One layer edit as one undo step: refuse a missing layer, and a locked
    /// one when `respect_lock`, and record nothing (returning `false`) when
    /// `unchanged` says the edit would change nothing.
    fn edit_layer(
        &mut self,
        id: &str,
        respect_lock: bool,
        unchanged: impl FnOnce(&Layer) -> bool,
        command: impl FnOnce(LayerId) -> Box<dyn Command>,
    ) -> Result<bool, SessionError> {
        let command = self.prepare_layer_edit(id, respect_lock, unchanged, command)?;
        self.execute_prepared(command)
    }

    /// The checks of [`edit_layer`](Self::edit_layer) without running
    /// anything: the command to record, or `None` when the edit would
    /// change nothing. A change-set step (#44) prepares through this, so it
    /// is never checked more loosely than the direct call.
    pub(crate) fn prepare_layer_edit(
        &self,
        id: &str,
        respect_lock: bool,
        unchanged: impl FnOnce(&Layer) -> bool,
        command: impl FnOnce(LayerId) -> Box<dyn Command>,
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        let layer_id = self.existing_layer(id)?;
        if respect_lock {
            self.check_unlocked(layer_id)?;
        }
        if self.project.layer(layer_id).is_some_and(unchanged) {
            return Ok(None);
        }
        Ok(Some(command(layer_id)))
    }

    /// Record a prepared layer edit as one undo step; `false` for `None`.
    fn execute_prepared(
        &mut self,
        command: Option<Box<dyn Command>>,
    ) -> Result<bool, SessionError> {
        let Some(command) = command else {
            return Ok(false);
        };
        self.history.execute(&mut self.project, command)?;
        self.terrain_model_changed();
        Ok(true)
    }

    /// Rename a layer as one undo step. Leading and trailing spaces are
    /// dropped; returns `false` when the name is unchanged.
    pub fn rename_layer(&mut self, id: &str, name: &str) -> Result<bool, SessionError> {
        let command = self.prepare_rename_layer(id, name)?;
        self.execute_prepared(command)
    }

    /// [`rename_layer`](Self::rename_layer)'s checks and command.
    pub(crate) fn prepare_rename_layer(
        &self,
        id: &str,
        name: &str,
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(SessionError::Other("a layer name cannot be empty".into()));
        }
        self.prepare_layer_edit(
            id,
            true,
            |l| l.name == name,
            |id| Box::new(RenameLayer::new(id, name)),
        )
    }

    /// Move a layer to `index` among the children of the group `parent`
    /// (`None`: the top level), as one undo step. `index` is the position the
    /// layer ends up at, counting its new siblings without it; it is clamped
    /// to the end. Returns `false` when the layer is already there. Neither
    /// the layer nor the destination may be locked, and a group cannot move
    /// into itself.
    pub fn move_layer(
        &mut self,
        id: &str,
        parent: Option<&str>,
        index: usize,
    ) -> Result<bool, SessionError> {
        let layer_id = self.existing_layer(id)?;
        let parent = parent.map(|p| self.existing_layer(p)).transpose()?;
        self.check_unlocked(layer_id)?;
        if let Some(parent) = parent {
            self.check_unlocked(parent)?;
        }
        if let Some((from_parent, from_index)) = self.project.locate(layer_id)
            && from_parent == parent
            && let Some(siblings) = self.project.children_of(parent)
            && index.min(siblings.len() - 1) == from_index
        {
            return Ok(false);
        }
        self.history.execute(
            &mut self.project,
            Box::new(MoveLayer::new(layer_id, parent, index)),
        )?;
        self.terrain_model_changed();
        Ok(true)
    }

    /// Put layers from anywhere in the tree into a new group named `name`,
    /// as one undo step, and return the group. It takes the place of the
    /// first of them in drawing order and they keep their order inside it;
    /// a layer inside a group that is grouped too stays in its group.
    pub fn group_layers(
        &mut self,
        ids: &[impl AsRef<str>],
        name: &str,
    ) -> Result<LayerSummary, SessionError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(SessionError::Other("a layer name cannot be empty".into()));
        }
        let ids = ids
            .iter()
            .map(|id| self.existing_layer(id.as_ref()))
            .collect::<Result<Vec<_>, _>>()?;
        for id in &ids {
            self.check_unlocked(*id)?;
        }
        let command = GroupLayers::new(ids, name);
        let group = command.group_id;
        self.history.execute(&mut self.project, Box::new(command))?;
        self.terrain_model_changed();
        self.layer_summary(group)
    }

    /// Replace a group by its children, in its place, as one undo step.
    pub fn ungroup_layer(&mut self, id: &str) -> Result<(), SessionError> {
        let layer_id = self.existing_layer(id)?;
        self.check_unlocked_within(layer_id)?;
        self.history
            .execute(&mut self.project, Box::new(UngroupLayers::new(layer_id)))?;
        self.terrain_model_changed();
        Ok(())
    }

    /// Set a layer's opacity, 0 (transparent) to 1, as one undo step; for a
    /// group it applies to the group drawn as a whole. Returns `false` when
    /// unchanged.
    pub fn set_layer_opacity(&mut self, id: &str, opacity: f32) -> Result<bool, SessionError> {
        let command = self.prepare_layer_opacity(id, opacity)?;
        self.execute_prepared(command)
    }

    /// [`set_layer_opacity`](Self::set_layer_opacity)'s checks and command.
    pub(crate) fn prepare_layer_opacity(
        &self,
        id: &str,
        opacity: f32,
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        if !(0.0..=1.0).contains(&opacity) {
            return Err(SessionError::Other(format!(
                "opacity must be between 0 and 1, not {opacity}"
            )));
        }
        self.prepare_layer_edit(
            id,
            true,
            |l| l.opacity == opacity,
            |id| Box::new(SetLayerOpacity::new(id, opacity)),
        )
    }

    /// Set how a layer (a group: the group drawn as a whole) composites onto
    /// what is below it, by name (see [`blend_modes`]), as one undo step.
    /// Returns `false` when unchanged.
    pub fn set_layer_blend(&mut self, id: &str, blend: &str) -> Result<bool, SessionError> {
        let command = self.prepare_layer_blend(id, blend)?;
        self.execute_prepared(command)
    }

    /// [`set_layer_blend`](Self::set_layer_blend)'s checks and command.
    pub(crate) fn prepare_layer_blend(
        &self,
        id: &str,
        blend: &str,
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        let blend: BlendMode = blend.parse().map_err(SessionError::Other)?;
        self.prepare_layer_edit(
            id,
            true,
            |l| l.blend == blend,
            |id| Box::new(SetLayerBlend::new(id, blend)),
        )
    }

    /// Set a layer's scale range as scale denominators, as one undo step:
    /// it draws only between 1 : `min_scale` (zoomed in) and 1 :
    /// `max_scale` (zoomed out); `None` leaves that end open. Returns
    /// `false` when unchanged.
    pub fn set_layer_scale_range(
        &mut self,
        id: &str,
        min_scale: Option<f64>,
        max_scale: Option<f64>,
    ) -> Result<bool, SessionError> {
        let command = self.prepare_layer_scale_range(id, min_scale, max_scale)?;
        self.execute_prepared(command)
    }

    /// [`set_layer_scale_range`](Self::set_layer_scale_range)'s checks and
    /// command.
    pub(crate) fn prepare_layer_scale_range(
        &self,
        id: &str,
        min_scale: Option<f64>,
        max_scale: Option<f64>,
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        if let Some(bad) = [min_scale, max_scale]
            .into_iter()
            .flatten()
            .find(|s| !(s.is_finite() && *s > 0.0))
        {
            return Err(SessionError::Other(format!(
                "a scale is the N of 1 : N, a positive number, not {bad}"
            )));
        }
        if let (Some(min), Some(max)) = (min_scale, max_scale)
            && min > max
        {
            return Err(SessionError::Other(format!(
                "the scale range 1 : {min} to 1 : {max} is empty; the minimum scale \
                 denominator (zoomed in) comes first"
            )));
        }
        self.prepare_layer_edit(
            id,
            true,
            |l| l.min_scale == min_scale && l.max_scale == max_scale,
            |id| Box::new(SetLayerScaleRange::new(id, min_scale, max_scale)),
        )
    }

    /// Lock or unlock a layer, as one undo step. This always works, on a
    /// locked layer too. Returns `false` when unchanged.
    pub fn set_layer_locked(&mut self, id: &str, locked: bool) -> Result<bool, SessionError> {
        self.edit_layer(
            id,
            false,
            |l| l.locked == locked,
            |id| Box::new(SetLayerLocked::new(id, locked)),
        )
    }

    /// Protect a layer from the assistant, or allow its changes again, as one
    /// undo step. A permission, not an edit of the layer, so it works on a
    /// locked layer too. Returns `false` when unchanged.
    pub fn set_layer_assistant_protected(
        &mut self,
        id: &str,
        protected: bool,
    ) -> Result<bool, SessionError> {
        self.edit_layer(
            id,
            false,
            |l| l.assistant_protected == protected,
            |id| Box::new(SetLayerAssistantProtection::new(id, protected)),
        )
    }

    /// The layer that makes the assistant ask before changing `id`: the
    /// layer itself or its innermost protected group.
    pub(crate) fn assistant_protection_holder(&self, id: LayerId) -> Option<&Layer> {
        self.project.assistant_protection_holder(id)
    }

    /// Add a layer for any file: a raster ([`is_raster_file`]) through
    /// [`import_raster`](Self::import_raster), anything else through
    /// [`import_vector`](Self::import_vector), whose error explains a file
    /// it cannot read. Routing opens the file but reads no features (a
    /// feature count is a full scan of a GeoJSON or KML file, also over
    /// `/vsicurl/`). One undo step.
    pub fn import_file(
        &mut self,
        path: &Path,
        name: Option<&str>,
    ) -> Result<LayerSummary, SessionError> {
        self.import_file_job(path, name, JobRequest::default())?
            .into_new()
    }

    /// [`import_file`](Self::import_file) as an inline import job (#497,
    /// #505) of `data.file.import`, as
    /// [`import_prepared_raster_job`](Self::import_prepared_raster_job) is:
    /// a retried idempotency key returns the recorded job and adds no
    /// second layer. The plain call delegates here with
    /// `JobRequest::default()`, so every import is one journaled job
    /// whatever the file type.
    pub fn import_file_job(
        &mut self,
        path: &Path,
        name: Option<&str>,
        request: JobRequest,
    ) -> Result<Started<LayerSummary>, SessionError> {
        Ok(self
            .import_file_diagnosed_job(path, name, request)?
            .map(|imported| imported.layer))
    }

    /// The ordinary file import plus import-time vector observations. Raster
    /// imports explicitly return no vector diagnostics; existing APIs keep their
    /// LayerSummary return type while sharing this job/publication path.
    pub fn import_file_diagnosed_job(
        &mut self,
        path: &Path,
        name: Option<&str>,
        request: JobRequest,
    ) -> Result<Started<LayerImportSummary>, SessionError> {
        self.run_inline_import_result(
            "data.file.import", import_label(path, name), request,
            |session| {
                if is_raster_file(path) {
                    let layer = session.add_prepared_raster(prepare_raster_import(path)?, name)?;
                    Ok(LayerImportSummary { layer, import_diagnostics: None })
                } else { session.add_vector_diagnosed(path, name) }
            },
            |imported| serde_json::json!({"layer_id": imported.layer.id, "import_diagnostics": imported.import_diagnostics}),
        )
    }

    /// Import a vector file into the project database and add a layer for
    /// it. The first layer added also sets the view to its extent.
    pub fn import_vector(
        &mut self,
        path: &Path,
        name: Option<&str>,
    ) -> Result<LayerSummary, SessionError> {
        self.import_vector_job(path, name, JobRequest::default())?
            .into_new()
    }

    /// [`import_vector`](Self::import_vector) as an inline import job
    /// (#497, #505) of `data.vector.import`: registered, run and recorded,
    /// its result `{"layer_id": …}`. A retried idempotency key returns the
    /// recorded job and imports nothing: no second table, no second layer.
    /// The `data.vector.import` row runs it with the call's key; the plain
    /// call delegates with `JobRequest::default()`, so the CLI's, the app's
    /// and fixtures' imports are journaled jobs too (their `operation_id`
    /// is the row id, which listings filter on).
    pub fn import_vector_job(
        &mut self,
        path: &Path,
        name: Option<&str>,
        request: JobRequest,
    ) -> Result<Started<LayerSummary>, SessionError> {
        Ok(self
            .import_vector_diagnosed_job(path, name, request)?
            .map(|imported| imported.layer))
    }

    /// The same vector import/job with bounded structured preparation diagnostics.
    /// A keyed replay returns the originally recorded diagnostic facts.
    pub fn import_vector_diagnosed_job(
        &mut self,
        path: &Path,
        name: Option<&str>,
        request: JobRequest,
    ) -> Result<Started<LayerImportSummary>, SessionError> {
        self.run_inline_import_result(
            "data.vector.import", import_label(path, name), request,
            |session| session.add_vector_diagnosed(path, name),
            |imported| serde_json::json!({"layer_id": imported.layer.id, "import_diagnostics": imported.import_diagnostics}),
        )
    }

    /// Register `operation` as an inline import job labelled `label` and
    /// run it: `run` adds the layer, `layer_id` names it in the job's
    /// result (`{"layer_id": …}`). A key the registry knows returns the
    /// recorded job and `run` never runs. The job is inline (it runs under
    /// `&mut self`, the app's engine lock): an admission hold is refused
    /// (`JobRefused`) rather than block every engine call.
    pub(crate) fn run_inline_import<T>(
        &mut self,
        operation: &'static str,
        label: String,
        request: JobRequest,
        run: impl FnOnce(&mut Session) -> Result<T, SessionError>,
        layer_id: fn(&T) -> String,
    ) -> Result<Started<T>, SessionError> {
        self.run_inline_import_result(
            operation,
            label,
            request,
            run,
            |done| serde_json::json!({ "layer_id": layer_id(done) }),
        )
    }

    pub(crate) fn run_inline_import_result<T>(
        &mut self,
        operation: &'static str,
        label: String,
        request: JobRequest,
        run: impl FnOnce(&mut Session) -> Result<T, SessionError>,
        result_value: impl FnOnce(&T) -> serde_json::Value,
    ) -> Result<Started<T>, SessionError> {
        let spec = JobSpec::import(operation, request)
            .labelled(label)
            .run_inline();
        let handle = match self.register_job(spec)? {
            JobTicket::New(handle) => handle,
            JobTicket::Existing(record) => return Ok(Started::Existing(record)),
        };
        handle.start()?;
        handle.progress("commit", 0, None);
        let result = run(self);
        let value = result.as_ref().ok().map(result_value);
        handle.finish(result, Vec::new(), value).map(Started::New)
    }

    /// Add a raster layer for the GDAL raster at `path` (a local file, or an
    /// `http(s)://` URL read through `/vsicurl/`), read on demand rather than
    /// imported. Its style is [`RasterStyle::default_for`] its bands. A local
    /// path is stored absolute, so renders from any directory find it. The
    /// layer and, for the first layer, the view on its extent are one undo
    /// step, "Import “name”", as for [`import_vector`](Self::import_vector).
    /// A file GDAL cannot open is an error with GDAL's message.
    pub fn import_raster(
        &mut self,
        path: &Path,
        name: Option<&str>,
    ) -> Result<LayerSummary, SessionError> {
        self.import_prepared_raster(prepare_raster_import(path)?, name)
    }

    /// Add an already opened raster as one undo step. The current map CRS
    /// is used, even if it changed while remote metadata was being fetched.
    pub fn import_prepared_raster(
        &mut self,
        prepared: PreparedRasterImport,
        name: Option<&str>,
    ) -> Result<LayerSummary, SessionError> {
        self.import_prepared_raster_job(prepared, name, JobRequest::default())?
            .into_new()
    }

    /// [`import_prepared_raster`](Self::import_prepared_raster) as an
    /// import job (#497): registered, run inline and recorded, its result
    /// `{"layer_id": …}`. A retried idempotency key returns the recorded
    /// job (and its layer id) and adds no second layer. The job is inline
    /// (it runs under `&mut self`, the app's engine lock): an admission
    /// hold is refused (`JobRefused`) rather than block every engine call.
    pub fn import_prepared_raster_job(
        &mut self,
        prepared: PreparedRasterImport,
        name: Option<&str>,
        request: JobRequest,
    ) -> Result<Started<LayerSummary>, SessionError> {
        let source = prepared.path.to_string_lossy();
        let remote = source.starts_with("http://") || source.starts_with("https://");
        let operation = if remote {
            "data.raster_url.import"
        } else {
            "data.raster.import"
        };
        let label = import_label(&prepared.path, name);
        self.run_inline_import(
            operation,
            label,
            request,
            |s| s.add_prepared_raster(prepared, name),
            |layer| layer.id.clone(),
        )
    }

    fn add_prepared_raster(
        &mut self,
        prepared: PreparedRasterImport,
        name: Option<&str>,
    ) -> Result<LayerSummary, SessionError> {
        let PreparedRasterImport { path, info } = prepared;
        let display_name = name.map(str::to_string).unwrap_or_else(|| {
            let raw = path.to_string_lossy();
            let display_path = if raw.starts_with("http://") || raw.starts_with("https://") {
                raw.split(['?', '#']).next().unwrap_or(&raw)
            } else {
                &raw
            };
            Path::new(display_path)
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "raster".into())
        });
        // Rendering goes through the project database, as for vectors.
        if self.db.is_none() {
            self.db = Some(Database::open_in_memory()?);
        }
        let extent = info.extent_in(&self.project.crs.to_auth_string());
        let style = RasterStyle::default_for(info.bands, info.alpha_band);
        let layer = Layer::raster(
            display_name,
            RasterSource::File {
                path,
                managed: None,
            },
            style,
        );
        let id = layer.id;
        let view = extent
            .filter(|ext| self.project.layers.is_empty() && ext.is_valid())
            .map(|ext| ext.padded(0.05))
            .filter(Bbox::is_valid)
            .map(|extent| View {
                extent,
                ..self.project.view.clone()
            });
        let label = format!("Import “{}”", layer.name);
        self.history.transaction(&mut self.project, label, |h, p| {
            h.execute(p, Box::new(AddLayer { layer, index: None }))?;
            if let Some(view) = view {
                h.execute(p, Box::new(SetView::new(view)))?;
            }
            Ok::<_, SessionError>(())
        })?;
        tracing::info!(layer = %id, "added raster layer");
        self.layer_summary(id)
    }

    pub fn set_layer_visibility(&mut self, id: &str, visible: bool) -> Result<(), SessionError> {
        if let Some(command) = self.prepare_layer_visibility(id, visible)? {
            self.history.execute(&mut self.project, command)?;
        }
        self.terrain_model_changed();
        Ok(())
    }

    /// [`set_layer_visibility`](Self::set_layer_visibility)'s command. It
    /// works on locked layers and is always `Some`: the direct call records
    /// a step even when the visibility is unchanged (the app registers one
    /// undo action per call). A change-set step treats an unchanged
    /// visibility as a no-op itself (`changeset::prepare_visibility`).
    pub(crate) fn prepare_layer_visibility(
        &self,
        id: &str,
        visible: bool,
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        let id = Self::parse_id(id)?;
        Ok(Some(Box::new(SetLayerVisibility::new(id, visible))))
    }

    /// Remove a layer, at any depth (a group with its children), as one undo
    /// step. Refused when the layer, a group it is in or a layer inside it
    /// is locked.
    pub fn remove_layer(&mut self, id: &str) -> Result<(), SessionError> {
        self.terrain_writable()?;
        let id = self.existing_layer(id)?;
        self.check_unlocked_within(id)?;
        self.history
            .execute(&mut self.project, Box::new(RemoveLayer::new(id)))?;
        self.invalidate_terrain_edits();
        Ok(())
    }

    /// Remove several layers, from anywhere in the tree, as one undo step,
    /// and return how many were removed: a layer inside a group that is
    /// removed too goes with its group and is not counted, and a repeated id
    /// counts once. Nothing is removed when any of them is missing or
    /// locked (as [`remove_layer`](Self::remove_layer) refuses), and an
    /// empty list removes nothing and records no step.
    pub fn remove_layers(&mut self, ids: &[impl AsRef<str>]) -> Result<usize, SessionError> {
        self.terrain_writable()?;
        let ids = ids
            .iter()
            .map(|id| self.existing_layer(id.as_ref()))
            .collect::<Result<Vec<_>, _>>()?;
        for id in &ids {
            self.check_unlocked_within(*id)?;
        }
        // Only the outermost of the listed layers: the others go with them.
        let listed: std::collections::HashSet<LayerId> = ids.iter().copied().collect();
        let mut seen = std::collections::HashSet::new();
        let roots: Vec<LayerId> = ids
            .into_iter()
            .filter(|&id| {
                let mut parent = self.project.locate(id).and_then(|(p, _)| p);
                while let Some(p) = parent {
                    if listed.contains(&p) {
                        return false;
                    }
                    parent = self.project.locate(p).and_then(|(p, _)| p);
                }
                seen.insert(id)
            })
            .collect();
        match roots.as_slice() {
            [] => return Ok(0),
            [id] => {
                self.history
                    .execute(&mut self.project, Box::new(RemoveLayer::new(*id)))?;
            }
            _ => {
                let label = format!("Remove {} layers", roots.len());
                self.history.transaction(&mut self.project, label, |h, p| {
                    for id in &roots {
                        h.execute(p, Box::new(RemoveLayer::new(*id)))?;
                    }
                    Ok::<_, SessionError>(())
                })?;
            }
        }
        self.invalidate_terrain_edits();
        Ok(roots.len())
    }

    pub fn set_view_extent(&mut self, extent: Bbox) -> Result<(), SessionError> {
        if let Some(command) = self.prepare_view_extent(extent)? {
            self.history.execute(&mut self.project, command)?;
        }
        Ok(())
    }

    /// [`set_view_extent`](Self::set_view_extent)'s command, always `Some`:
    /// a step even when the extent is unchanged, as the canvas registers
    /// one undo action per call. A change-set step treats that as a no-op
    /// and refuses a degenerate extent itself (`changeset::prepare_view`).
    pub(crate) fn prepare_view_extent(
        &self,
        extent: Bbox,
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        if !extent.is_valid() {
            return Err(SessionError::Other(
                "view extent must have finite increasing bounds and finite dimensions".into(),
            ));
        }
        let view = View {
            extent,
            ..self.project.view.clone()
        };
        Ok(Some(Box::new(SetView::new(view))))
    }

    pub fn view_extent(&self) -> Bbox {
        self.project.view.extent
    }

    /// The map scale denominator (the `N` of 1 : `N`) of the current view
    /// drawn `width` × `height` points, as the renderer computes it for
    /// scale ranges, rules and `scale_denominator` in style SQL.
    pub fn view_scale_denominator(&self, width: u32, height: u32) -> f64 {
        let vp = Viewport::fit(self.project.view.extent, width, height);
        map_scale_denominator(&self.project, &vp)
    }

    /// The layers the current view, drawn `width` × `height` points, leaves
    /// out because they, or a group they are in, are outside their scale
    /// range; in [`list_layers`](Self::list_layers) order. Visibility is not
    /// considered: a hidden layer out of range is listed too.
    pub fn layers_hidden_by_scale(&self, width: u32, height: u32) -> Vec<ScaleHiddenLayer> {
        fn walk(
            layers: &[Layer],
            scale: f64,
            inherited: Option<LayerId>,
            out: &mut Vec<ScaleHiddenLayer>,
        ) {
            for l in layers {
                let cause = if l.shows_at_scale(scale) {
                    inherited
                } else {
                    Some(l.id)
                };
                if let Some(cause) = cause {
                    out.push(ScaleHiddenLayer {
                        id: l.id.to_string(),
                        hidden_by: cause.to_string(),
                    });
                }
                if let Some(children) = l.children() {
                    walk(children, scale, cause, out);
                }
            }
        }
        let scale = self.view_scale_denominator(width, height);
        let mut out = Vec::new();
        walk(&self.project.layers, scale, None, &mut out);
        out
    }

    /// Set the view to the union of vector, raster and stored terrain-grid
    /// extents. A terrain/raster-only project needs no vector database.
    pub fn zoom_to_all(&mut self) -> Result<bool, SessionError> {
        let Some(extent) = self.data_extent()? else {
            return Ok(false);
        };
        self.set_view_extent(extent)?;
        Ok(true)
    }

    /// The extent that shows every table-backed vector, raster and terrain
    /// layer, in the map CRS and padded by 5 %: the view [`zoom_to_all`](Self::zoom_to_all)
    /// sets, and the "all layers" extent of an export. `None` when there is
    /// no data to show. Point-only data keeps the current view's size and
    /// centres it on the point, as `zoom_to_features` does. Terrain bounds
    /// use only the stored processing grid.
    pub fn data_extent(&self) -> Result<Option<Bbox>, SessionError> {
        self.data_extent_in(&self.project.crs.to_auth_string())
    }

    /// The view extent that shows vectors, rasters and stored terrain grids
    /// in `target_crs`, padded by 5 %, or `None` when there is
    /// no data to show. A raster that cannot be read is left out.
    fn data_extent_in(&self, target_crs: &str) -> Result<Option<Bbox>, SessionError> {
        let Some(bounds) = self.data_bounds(target_crs)? else {
            return Ok(None);
        };
        let extent = if bounds.width() == 0.0 && bounds.height() == 0.0 {
            // A single point has no scale to fit. Preserve the existing view
            // dimensions in this CRS; a projection change uses its actual
            // projected world bounds, never the old CRS's coordinate units.
            let view = if target_crs == self.project.crs.to_auth_string() {
                self.project.view.extent
            } else {
                let scratch;
                let db = match &self.db {
                    Some(db) => db,
                    None => {
                        scratch = Database::open_in_memory()?;
                        &scratch
                    }
                };
                db.world_extent(target_crs)?.ok_or_else(|| {
                    SessionError::Other(format!(
                        "“{target_crs}” has no finite reference extent for point-only data"
                    ))
                })?
            };
            let (half_w, half_h) = (view.width() / 2.0, view.height() / 2.0);
            Bbox::new(
                bounds.min_x - half_w,
                bounds.min_y - half_h,
                bounds.min_x + half_w,
                bounds.min_y + half_h,
            )
        } else {
            bounds.padded(0.05)
        };
        if !extent.is_valid() {
            return Err(SessionError::Other(
                "data view extent must have finite increasing bounds and finite dimensions".into(),
            ));
        }
        Ok(Some(extent))
    }

    /// The union of vector, raster and stored terrain-grid
    /// extent in `target_crs`, unpadded, or `None` when there is no data.
    fn data_bounds(&self, target_crs: &str) -> Result<Option<Bbox>, SessionError> {
        Self::project_data_bounds(&self.project, self.db.as_ref(), target_crs)
    }

    /// Shared bounds equations for an immutable off-lock export snapshot.
    pub(crate) fn project_data_bounds(
        project: &Project,
        database: Option<&Database>,
        target_crs: &str,
    ) -> Result<Option<Bbox>, SessionError> {
        let mut union: Option<Bbox> = None;
        fn walk<'a>(layers: &'a [Layer], out: &mut Vec<&'a Layer>) {
            for l in layers {
                match &l.kind {
                    LayerKind::Group { children } => walk(children, out),
                    _ => out.push(l),
                }
            }
        }
        let mut leaves = Vec::new();
        walk(&project.layers, &mut leaves);
        let mut include = |ext: Bbox| -> Result<(), SessionError> {
            if !ext.has_finite_bounds() {
                return Err(SessionError::Other(
                    "data bounds must have finite nondecreasing bounds and finite dimensions"
                        .into(),
                ));
            }
            match &mut union {
                Some(u) => u.expand_to_include(&ext),
                None => union = Some(ext),
            }
            Ok(())
        };
        for layer in leaves {
            if let LayerKind::Terrain { document } = &layer.kind {
                let processing = document.processing.as_ref().ok_or_else(|| {
                    SessionError::Other(format!(
                        "Terrain “{}” has no resolved processing grid; configure it before fitting the view",
                        layer.name
                    ))
                })?;
                let extent =
                    carto_data::terrain::processing_grid_extent(&processing.grid, target_crs)
                        .map_err(|error| {
                            SessionError::Other(format!("Terrain “{}”: {error}", layer.name))
                        })?;
                include(extent)?;
                continue;
            }
            if let LayerKind::Raster { source, .. } = &layer.kind {
                // A managed composite (#347) through its installed copy.
                let Some(path) = carto_data::xyz::raster_file_path(source, None) else {
                    continue;
                };
                if let Some(ext) = carto_data::RasterReader::open(&path)
                    .ok()
                    .and_then(|r| r.extent_in(target_crs))
                {
                    include(ext)?;
                }
                continue;
            }
            let Some(db) = database else {
                continue;
            };
            if let LayerKind::Vector {
                source:
                    VectorSource::Table {
                        table,
                        geometry_column,
                        crs,
                        ..
                    },
                ..
            } = &layer.kind
                && let Some(ext) = db.extent_transformed(
                    table,
                    geometry_column,
                    &crs.to_auth_string(),
                    target_crs,
                )?
            {
                include(ext)?;
            }
        }
        if union.is_some_and(|bounds| !bounds.has_finite_bounds()) {
            return Err(SessionError::Other(
                "combined data bounds must have finite dimensions".into(),
            ));
        }
        Ok(union)
    }

    /// Copy the project database to `path`. Returns `false` when the project
    /// has no database yet.
    pub fn export_database(&self, path: &Path) -> Result<bool, SessionError> {
        match &self.db {
            Some(db) => {
                if path.exists() {
                    std::fs::remove_file(path).map_err(|e| SessionError::Other(e.to_string()))?;
                }
                db.copy_to_file(path)?;
                Ok(true)
            }
            None => Ok(false),
        }
    }

    /// Undo the last step. A step that changed the database (a data
    /// command's) drops the scene, so the canvas reads the tables again; one
    /// that changed the project only keeps it.
    pub fn undo(&mut self) -> Result<Option<String>, SessionError> {
        self.terrain_writable()?;
        self.invalidate_terrain_edits();
        let result = self.history.undo(&mut self.project);
        self.after_history();
        Ok(result?)
    }

    /// Redo the last undone step; see [`undo`](Self::undo).
    pub fn redo(&mut self) -> Result<Option<String>, SessionError> {
        self.terrain_writable()?;
        self.invalidate_terrain_edits();
        let result = self.history.redo(&mut self.project);
        self.after_history();
        Ok(result?)
    }

    /// Drop the scene when what the history just ran changed the database:
    /// the scene cache sees changes to the project, not to the tables.
    fn after_history(&mut self) {
        if self.history.last_touched_data() {
            self.invalidate_data();
        } else {
            self.terrain_model_changed();
        }
    }

    /// Invalidate caches and exports after a logical database mutation.
    fn invalidate_data(&mut self) {
        self.data_revision = self.data_revision.wrapping_add(1);
        self.terrain_model_changed();
        self.scene.invalidate();
    }

    pub fn can_undo(&self) -> bool {
        self.history.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.history.can_redo()
    }

    /// The label of the step [`undo`](Self::undo) would undo.
    pub fn undo_label(&self) -> Option<&str> {
        self.history.undo_label()
    }

    /// The label of the step [`redo`](Self::redo) would redo.
    pub fn redo_label(&self) -> Option<&str> {
        self.history.redo_label()
    }

    /// Render the current view to PNG at the given pixel size. Problems that
    /// do not stop the render, such as style SQL DuckDB rejects, are reported
    /// by [`last_render_warnings`](Self::last_render_warnings).
    ///
    /// This is a 72-dpi PNG export on white
    /// ([`prepare_raster_export`](Self::prepare_raster_export)) kept in
    /// memory: the bytes `export_raster` writes for the same size. Visible
    /// terrain is refused; use the shared map preview/export path to prepare it.
    pub fn render_png(&self, width: u32, height: u32) -> Result<Vec<u8>, SessionError> {
        self.prepare_render_png(width, height)?.png_bytes()
    }

    /// The job [`render_png`](Self::render_png) runs, its scene built:
    /// [`RasterExportJob::png_bytes`] draws it without the session.
    pub fn prepare_render_png(
        &self,
        width: u32,
        height: u32,
    ) -> Result<RasterExportJob, SessionError> {
        let options = RasterExportOptions {
            size: ExportSize::Pixels {
                width,
                height,
                dpi: 72.0,
            },
            ..RasterExportOptions::default()
        };
        self.prepare_raster_for_use(&options, catalog_rights::CatalogUse::Viewing)
    }

    /// Build the display list of a PNG or GeoTIFF export and return the job
    /// that renders and writes it ([`RasterExportJob::run`]), which needs
    /// nothing more from the session: the caller can release the session
    /// (the app's engine lock) while it runs. Records the scene's warnings
    /// for [`last_render_warnings`](Self::last_render_warnings).
    ///
    /// The page is `options.size` in points; the display list is built
    /// once for it, so style lengths come out `dpi / 72` pixels long, the
    /// scale denominator is the paper scale and labels are placed once for
    /// the whole page. The extent (`options.extent` or the view) is grown
    /// to the image's aspect ratio and covers the image edge to edge; the
    /// view and the history are not changed. Building the scene is not
    /// cancellable; only the job's rendering is.
    pub fn prepare_raster_export(
        &self,
        options: &RasterExportOptions,
    ) -> Result<RasterExportJob, SessionError> {
        self.prepare_raster_for_use(options, catalog_rights::CatalogUse::Printing(&[]))
    }

    fn prepare_raster_for_use(
        &self,
        options: &RasterExportOptions,
        intended: catalog_rights::CatalogUse<'_>,
    ) -> Result<RasterExportJob, SessionError> {
        let geometry = raster_export_geometry(&self.project, options)?;
        let scale = map_scale_denominator(&self.project, &geometry.viewport);
        let hazards = self.require_layer_uses(&self.project.layers, Some(scale), intended)?;
        require_legacy_terrain_free(&self.project, &geometry.viewport)?;
        let db = self.db.as_ref().ok_or(SessionError::NoDatabase)?;
        let mut job = raster_job(db, &self.project, options, self.export_scene_options())?;
        job.hazards = hazards;
        job.preview_only = matches!(intended, catalog_rights::CatalogUse::Viewing);
        job.agent = self.agent_export_binding();
        self.last_warnings.replace(job.dl.warnings.clone());
        Ok(job)
    }

    /// [`prepare_raster_export`](Self::prepare_raster_export) and
    /// [`RasterExportJob::run`] in one call, for the CLI.
    pub fn export_raster(
        &self,
        path: &Path,
        options: &RasterExportOptions,
        progress: &mut dyn FnMut(ExportProgress) -> bool,
    ) -> Result<RasterExport, SessionError> {
        self.prepare_raster_export(options)?
            .run_registered(&self.jobs, JobRequest::default(), path, progress)?
            .into_new()
    }
}

/// The raster export job of `project` (its CRS, and its view unless
/// `options.extent` says otherwise) built from `db` with `scene`; see
/// [`Session::prepare_raster_export`]. Records nothing.
fn raster_job(
    db: &Database,
    project: &Project,
    options: &RasterExportOptions,
    scene: SceneOptions,
) -> Result<RasterExportJob, SessionError> {
    raster_job_with_admission(db, project, options, scene, None)
}

struct RasterExportGeometry {
    width: u32,
    height: u32,
    pixels_per_point: f64,
    extent: Bbox,
    viewport: Viewport,
}
fn raster_export_geometry(
    project: &Project,
    options: &RasterExportOptions,
) -> Result<RasterExportGeometry, SessionError> {
    let (width, height) = options.size.pixels()?;
    if let Some(problem) = options.problem((width, height)) {
        return Err(SessionError::Other(problem));
    }
    let pixels_per_point = options.size.dpi() / 72.0;
    let extent = options
        .extent
        .unwrap_or(project.view.extent)
        .fit_aspect(f64::from(width) / f64::from(height));
    if !extent.is_valid() {
        return Err(SessionError::Other(
            "raster export aspect ratio produces an invalid view extent".into(),
        ));
    }
    let vp = page_viewport(extent, width, height, pixels_per_point);
    Ok(RasterExportGeometry {
        width,
        height,
        pixels_per_point,
        extent,
        viewport: vp,
    })
}

fn raster_job_with_admission(
    db: &Database,
    project: &Project,
    options: &RasterExportOptions,
    scene: SceneOptions,
    admission: Option<std::sync::Arc<carto_render::export_admission::ExportSceneAdmission>>,
) -> Result<RasterExportJob, SessionError> {
    let RasterExportGeometry {
        width,
        height,
        pixels_per_point,
        extent,
        viewport: vp,
    } = raster_export_geometry(project, options)?;
    require_legacy_terrain_free(project, &vp)?;
    let mut options = *options;
    // A JPEG has no tags to hold its georeferencing.
    options.world_file |= matches!(options.format, RasterFormat::Jpeg { .. });
    let dl = match admission {
        Some(admission) => {
            carto_render::scene::build_legacy_export_scene(db, project, &vp, scene, admission)?
        }
        None => build_scene_with(db, project, &vp, scene)?,
    };
    let georeferenced = options.world_file || matches!(options.format, RasterFormat::Tiff { .. });
    let crs = project.crs.to_auth_string();
    let crs_wkt = if georeferenced {
        Some(carto_data::crs_wkt(&crs)?)
    } else {
        None
    };
    let prj = if options.world_file {
        Some(carto_data::crs_esri_wkt(&crs)?)
    } else {
        None
    };
    Ok(RasterExportJob {
        hazards: Default::default(),
        preview_only: false,
        agent: None,
        dl,
        options,
        width,
        height,
        pixels_per_point,
        extent,
        crs_wkt,
        frame_transform: None,
        prj,
        tile: DEFAULT_TILE,
    })
}

/// Legacy jobs cannot supply a prepared terrain fragment. Match the scene's
/// visibility and scale rules, including the complete group ancestry, before
/// opening sources or allocating output. The shared map output path supplies
/// actual Final fragments and does not use these legacy jobs.
fn require_legacy_terrain_free(project: &Project, viewport: &Viewport) -> Result<(), SessionError> {
    fn visible(layers: &[Layer], scale: f64) -> bool {
        layers.iter().any(|layer| {
            if !layer.visible || !layer.shows_at_scale(scale) {
                return false;
            }
            match &layer.kind {
                LayerKind::Terrain { .. } => true,
                LayerKind::Group { children } => visible(children, scale),
                _ => false,
            }
        })
    }
    if visible(&project.layers, map_scale_denominator(project, viewport)) {
        return Err(SessionError::PreparedTerrainRequired);
    }
    Ok(())
}

impl Session {
    /// Export `extent` (the current view when `None`) as structured SVG: the
    /// scene [`render_png`](Self::render_png) draws, on a `width`×`height`
    /// page of scene units, with one `<g>` per layer. The extent is grown to
    /// the page's aspect ratio, never cropped; the view and the history are
    /// not changed. Its warnings are reported by
    /// [`last_render_warnings`](Self::last_render_warnings), as for a PNG.
    /// A page without area is refused with `RenderError::Surface`, as by
    /// `render_png`, and a precision above 6 with
    /// `RenderError::SvgPrecision` ([`write_svg`] holds the rule).
    pub fn render_svg(
        &self,
        width: u32,
        height: u32,
        extent: Option<Bbox>,
        options: &SvgOptions,
    ) -> Result<SvgDocument, SessionError> {
        let dl = self.export_scene(width, height, extent)?;
        Ok(write_svg(&dl, width, height, Some(Color::WHITE), options)?)
    }

    /// Export `options.extent` (the current view when `None`) to an SVG
    /// file at `path`, as [`render_svg`](Self::render_svg) writes it. With
    /// [`link_images`](SvgExportOptions::link_images), the images are
    /// written next to it as `<stem>-image-<n>.png`, replacing files of that
    /// name. Returns the paths written.
    pub fn export_svg(
        &self,
        path: &Path,
        width: u32,
        height: u32,
        options: &SvgExportOptions,
    ) -> Result<SvgExport, SessionError> {
        self.prepare_svg_export(width, height, options)?
            .run_registered(&self.jobs, JobRequest::default(), path, &mut |_| true)?
            .into_new()
    }

    /// Build the display list of an SVG export (placing its labels) and
    /// return the job that writes it ([`SvgExportJob::run`]), which needs
    /// nothing more from the session: the caller can release the session
    /// (the app's engine lock) while the SVG is written. A page without
    /// area or a precision above 6 is refused here, before the scene is
    /// built. Records the scene's warnings for
    /// [`last_render_warnings`](Self::last_render_warnings).
    pub fn prepare_svg_export(
        &self,
        width: u32,
        height: u32,
        options: &SvgExportOptions,
    ) -> Result<SvgExportJob, SessionError> {
        options.check_page(width, height)?;
        let dl = self.export_scene(width, height, options.extent)?;
        Ok(SvgExportJob {
            agent: self.agent_export_binding(),
            dl,
            width,
            height,
            options: *options,
        })
    }

    /// Capture an SVG export before its expensive scene construction. The
    /// caller can release its session lock and call
    /// [`SvgSceneSnapshot::prepare`] on a worker, then
    /// [`complete_svg_export`](Self::complete_svg_export) to validate its
    /// data version and publish warnings.
    pub fn snapshot_svg_export(
        &self,
        width: u32,
        height: u32,
        options: &SvgExportOptions,
    ) -> Result<SvgSceneSnapshot, SessionError> {
        options.check_page(width, height)?;
        let vp = Viewport::fit(
            options.extent.unwrap_or(self.project.view.extent),
            width,
            height,
        );
        self.require_layer_uses(
            &self.project.layers,
            Some(map_scale_denominator(&self.project, &vp)),
            catalog_rights::CatalogUse::Printing(&[]),
        )?;
        let db = self
            .db
            .as_ref()
            .ok_or(SessionError::NoDatabase)?
            .try_clone()?;
        let version = DataVersion {
            database_id: db.id(),
            revision: self.data_revision,
        };
        Ok(SvgSceneSnapshot {
            agent: self.agent_export_binding(),
            db,
            version,
            project: self.project.clone(),
            scene: self.export_scene_options(),
            width,
            height,
            options: *options,
        })
    }

    /// Validate data after an unlocked build, including a failed one, so
    /// concurrent schema edits report a clear retry instead of incidental
    /// binding errors. View/style edits keep the captured scene and pass.
    /// Only a successful, still-valid build publishes its warnings.
    pub fn complete_svg_export(
        &self,
        version: DataVersion,
        result: &Result<SvgExportJob, SessionError>,
    ) -> Result<(), SessionError> {
        if self.data_revision != version.revision
            || !self
                .db
                .as_ref()
                .is_some_and(|db| db.id() == version.database_id)
        {
            return Err(SessionError::Other(
                "Map data changed during export; try again".into(),
            ));
        }
        if let Ok(job) = result {
            self.last_warnings.replace(job.dl.warnings.clone());
        }
        Ok(())
    }

    /// The display list of `extent` (the current view when `None`), grown
    /// to the aspect of a `width`×`height` page, for an SVG export. Records
    /// its warnings for [`last_render_warnings`](Self::last_render_warnings).
    fn export_scene(
        &self,
        width: u32,
        height: u32,
        extent: Option<Bbox>,
    ) -> Result<DisplayList, SessionError> {
        let db = self.db.as_ref().ok_or(SessionError::NoDatabase)?;
        let extent = extent.unwrap_or(self.project.view.extent);
        let vp = Viewport::fit(extent, width, height);
        self.require_layer_uses(
            &self.project.layers,
            Some(map_scale_denominator(&self.project, &vp)),
            catalog_rights::CatalogUse::Printing(&[]),
        )?;
        let dl = build_scene_with(db, &self.project, &vp, self.export_scene_options())?;
        self.last_warnings.replace(dl.warnings.clone());
        Ok(dl)
    }

    /// The warnings of the last scene drawn by [`render_png`](Self::render_png),
    /// [`render_svg`](Self::render_svg), [`export_svg`](Self::export_svg),
    /// [`render_into_texture`](Self::render_into_texture) or
    /// [`prepare_page_export`](Self::prepare_page_export) (its map frames'
    /// scenes, #844): one line per
    /// problem that did not stop the render, e.g. a layer whose style SQL
    /// DuckDB rejected and that was drawn with defaults instead, or features
    /// whose SQL gave no usable colour. Empty when the last render was clean.
    pub fn last_render_warnings(&self) -> Vec<String> {
        self.last_warnings.borrow().clone()
    }

    fn vector_style(&self, id: &str) -> Result<&VectorStyle, SessionError> {
        let layer = self
            .project
            .layer(Self::parse_id(id)?)
            .ok_or_else(|| SessionError::LayerNotFound(id.to_string()))?;
        match &layer.kind {
            LayerKind::Vector { style, .. } => Ok(style),
            _ => Err(SessionError::NotVectorLayer(id.to_string())),
        }
    }

    /// A vector layer's style.
    pub fn style(&self, id: &str) -> Result<VectorStyle, SessionError> {
        Ok(self.vector_style(id)?.clone())
    }

    /// Sample just the named rule at its exact position. Superseded
    /// requests and rules without drawable symbols have no sample.
    pub fn symbol_sample_png(
        &self,
        id: &str,
        index: u32,
        expected: &carto_core::style::Rule,
    ) -> Result<Option<Vec<u8>>, SessionError> {
        let Some(rule) = self.vector_style(id)?.rules.get(index as usize) else {
            return Ok(None);
        };
        if rule != expected {
            return Ok(None);
        }
        Ok(carto_render::scene::symbol_sample_png(
            Self::parse_id(id)?,
            &rule.symbol,
            &self.assets,
        )?)
    }

    /// The table a vector layer reads: its name, geometry column and CRS.
    /// Groups and rasters are [`SessionError::NotVectorLayer`]; a layer
    /// that reads a file rather than a table is an error too.
    fn layer_table(&self, id: &str) -> Result<(&str, &str, &Crs), SessionError> {
        let layer = self
            .project
            .layer(Self::parse_id(id)?)
            .ok_or_else(|| SessionError::LayerNotFound(id.to_string()))?;
        match &layer.kind {
            LayerKind::Vector {
                source:
                    VectorSource::Table {
                        table,
                        geometry_column,
                        crs,
                        ..
                    },
                ..
            } => Ok((table, geometry_column, crs)),
            LayerKind::Vector {
                source: VectorSource::Tiles { table, .. },
                ..
            } => Ok((table, "geom", &Crs::WEB_MERCATOR)),
            LayerKind::Vector {
                source: VectorSource::File { .. },
                ..
            } => Err(SessionError::Other(format!(
                "layer “{}” reads a file, not a table of the project database",
                layer.name
            ))),
            _ => Err(SessionError::NotVectorLayer(id.to_string())),
        }
    }

    /// The schema of a vector layer's table: its columns with their DuckDB
    /// types, the geometry column, type and CRS, and the row count. What
    /// style SQL can refer to, for the inspector, `carto describe` and the
    /// agent's `describe_layer`.
    pub fn describe_layer(&self, id: &str) -> Result<LayerSchema, SessionError> {
        if let Some(schema) = self.vector_tile_schema(id)? {
            return Ok(schema);
        }
        let (table, geometry_column, crs) = self.layer_table(id)?;
        let db = self.db.as_ref().ok_or(SessionError::NoDatabase)?;
        Ok(LayerSchema {
            table: table.to_string(),
            geometry_column: geometry_column.to_string(),
            geometry_type: db.geometry_type(table, geometry_column)?,
            crs: crs.to_auth_string(),
            row_count: db.row_count(table)?,
            columns: db.describe(table)?,
            json_properties: Vec::new(),
        })
    }

    /// Check style SQL for a vector layer before it is in the style: `None`
    /// when DuckDB accepts it, else DuckDB's objection, the first line of
    /// the message the render warning would end with (`Binder Error:
    /// Referenced column "POP" not found in FROM clause!`, `Parser Error:
    /// …`, `Multiple statements provided`). The SQL is compiled into the
    /// query a render of the current view would run, as a filter or as an
    /// expression of `kind`, and prepared, never run
    /// ([`Database::check_style_sql`]), so errors only running finds (a
    /// cast that fails for some feature) are not reported. Other failures
    /// (no database, a missing table) are errors.
    pub fn check_style_sql(
        &self,
        id: &str,
        kind: StyleSqlKind,
        sql: &str,
    ) -> Result<Option<String>, SessionError> {
        let (table, geometry_column, crs) = self.layer_table(id)?;
        let db = self.db.as_ref().ok_or(SessionError::NoDatabase)?;
        let source_crs = crs.to_auth_string();
        let target_crs = self.project.crs.to_auth_string();
        let view = self.project.view.extent;
        let vp = Viewport::fit(view, 1000, 1000);
        let params = carto_data::RenderParams {
            target_crs: &target_crs,
            scale_denominator: vp
                .scale_denominator(carto_data::geographic_degrees_per_unit(&target_crs)),
            view_bbox: view,
            window: None,
        };
        let source = carto_data::TableSource {
            table,
            geometry_column,
            crs: &source_crs,
            // The table's own columns are what style SQL sees either way.
            generalized: None,
            extra_where: None,
            feature_id_column: None,
            tile_geometry: false,
        };
        let (filter, property) = match kind.property() {
            None => (Some(sql), None),
            Some(property) => (None, Some((property, sql))),
        };
        match db.check_style_sql(&source, &params, filter, property) {
            Ok(()) => Ok(None),
            Err(DataError::Db(e)) => Ok(Some(first_line(&e.to_string()))),
            Err(e) => Err(e.into()),
        }
    }

    /// One page of a vector layer's attribute table: its columns but the
    /// geometry, typed cells and feature ids, and the rows the filter
    /// keeps ([`Database::query_table`]). The filter is guarded as style
    /// SQL is, and nothing is written, so a locked layer may be read.
    pub fn query_table(&self, id: &str, query: &TableQuery) -> Result<TablePage, SessionError> {
        self.require_imported_attributes(id)?;
        let (table, geometry_column, _) = self.layer_table(id)?;
        let db = self.db.as_ref().ok_or(SessionError::NoDatabase)?;
        Ok(db.query_table(table, geometry_column, query)?)
    }

    /// Check an attribute-table filter for a vector layer without running
    /// it: `None` when DuckDB accepts it, else the first line of its
    /// objection, as [`check_style_sql`](Self::check_style_sql) answers.
    /// Unlike a style filter it is checked against the table alone
    /// ([`Database::check_filter`]), so the render's `view_bbox` and
    /// `scale_denominator` are unknown columns.
    pub fn check_table_filter(
        &self,
        id: &str,
        filter: &str,
    ) -> Result<Option<String>, SessionError> {
        self.require_imported_attributes(id)?;
        let (table, _, _) = self.layer_table(id)?;
        let db = self.db.as_ref().ok_or(SessionError::NoDatabase)?;
        match db.check_filter(table, filter) {
            Ok(()) => Ok(None),
            Err(DataError::Db(e)) => Ok(Some(first_line(&e.to_string()))),
            Err(e) => Err(e.into()),
        }
    }

    /// The extent, in the map CRS, of a vector layer's features with these
    /// ids (`rowid`s, as [`query_table`](Self::query_table) gives them), or
    /// `None` when none is found or none shows on the map.
    pub fn features_extent(
        &self,
        id: &str,
        feature_ids: &[i64],
    ) -> Result<Option<Bbox>, SessionError> {
        self.require_imported_attributes(id)?;
        let (table, geometry_column, crs) = self.layer_table(id)?;
        let db = self.db.as_ref().ok_or(SessionError::NoDatabase)?;
        Ok(db.features_extent(
            table,
            geometry_column,
            feature_ids,
            &crs.to_auth_string(),
            &self.project.crs.to_auth_string(),
        )?)
    }

    /// The features under a point or inside a rectangle of the map, in the
    /// map CRS (the host context's `view_extent` space, #323): for each
    /// layer, top-most first in the layer tree, the `rowid`s of its features
    /// whose geometry (reprojected to the map CRS) is within the point's
    /// tolerance or intersects the rectangle, ascending
    /// ([`Database::features_at`]). `layer_ids` `None` looks in every
    /// visible vector layer whose features are in the project database
    /// (vector tile and file layers are skipped); named layers are looked
    /// in whatever their visibility, in tree order, and one that is not such
    /// a layer is [`SessionError::NotVectorLayer`]. At most `limit` features
    /// are returned; `truncated` says more were found.
    pub fn features_at(
        &self,
        layer_ids: Option<&[String]>,
        probe: FeatureProbe,
        limit: usize,
    ) -> Result<FeatureHits, SessionError> {
        fn walk(layers: &[Layer], visible: bool, out: &mut Vec<(LayerId, bool)>) {
            for l in layers.iter().rev() {
                let shown = visible && l.visible;
                out.push((l.id, shown));
                if let Some(children) = l.children() {
                    walk(children, shown, out);
                }
            }
        }
        let mut tree = Vec::new();
        walk(&self.project.layers, true, &mut tree);
        let table_layer = |id: LayerId| {
            self.project.layer(id).is_some_and(|l| {
                matches!(
                    l.kind,
                    LayerKind::Vector {
                        source: VectorSource::Table { .. },
                        ..
                    }
                )
            })
        };
        let targets: Vec<LayerId> = match layer_ids {
            None => tree
                .iter()
                .filter(|(id, shown)| *shown && table_layer(*id))
                .map(|(id, _)| *id)
                .collect(),
            Some(ids) => {
                let mut named = Vec::new();
                for id in ids {
                    let layer = self.existing_layer(id)?;
                    if !table_layer(layer) {
                        return Err(SessionError::NotVectorLayer(id.clone()));
                    }
                    named.push(layer);
                }
                tree.iter()
                    .map(|(id, _)| *id)
                    .filter(|id| named.contains(id))
                    .collect()
            }
        };
        let mut hits = FeatureHits::default();
        if targets.is_empty() {
            return Ok(hits);
        }
        let db = self.db.as_ref().ok_or(SessionError::NoDatabase)?;
        let target_crs = self.project.crs.to_auth_string();
        for layer in targets {
            let id = layer.to_string();
            let (table, geometry_column, crs) = self.layer_table(&id)?;
            let remaining = limit - hits.features.len();
            let mut found = db.features_at(
                table,
                geometry_column,
                probe,
                &crs.to_auth_string(),
                &target_crs,
                remaining,
            )?;
            if found.len() > remaining {
                found.truncate(remaining);
                hits.truncated = true;
            }
            hits.features
                .extend(found.into_iter().map(|feature_id| FeatureRef {
                    layer_id: id.clone(),
                    feature_id,
                }));
            if hits.truncated {
                break;
            }
        }
        Ok(hits)
    }

    /// Set the view to the [features' extent](Self::features_extent), padded
    /// by 5 % as [`zoom_to_all`](Self::zoom_to_all) pads, as one undo step.
    /// The extent of one point has no size: the view then keeps its size
    /// and is centred on the point. Returns `false`, leaving the view, when
    /// no feature is found.
    pub fn zoom_to_features(
        &mut self,
        id: &str,
        feature_ids: &[i64],
    ) -> Result<bool, SessionError> {
        let Some(extent) = self.features_extent(id, feature_ids)? else {
            return Ok(false);
        };
        let extent = if extent.width() <= 0.0 && extent.height() <= 0.0 {
            let view = self.project.view.extent;
            let (half_w, half_h) = (view.width() / 2.0, view.height() / 2.0);
            Bbox::new(
                extent.min_x - half_w,
                extent.min_y - half_h,
                extent.min_x + half_w,
                extent.min_y + half_h,
            )
        } else {
            extent.padded(0.05)
        };
        if !extent.is_valid() {
            return Ok(false);
        }
        self.set_view_extent(extent)?;
        Ok(true)
    }

    /// Check a field calculator expression for a vector layer's table
    /// without running it: `None` when DuckDB accepts it as one value per
    /// feature, else DuckDB's objection in one line, worded as
    /// [`check_style_sql`](Self::check_style_sql) words its own
    /// (`Multiple statements provided`, `Binder Error: Referenced column
    /// "POP" not found…`). The expression sees the table's columns,
    /// DuckDB's functions and the style SQL helper macros (`color_ramp`),
    /// not the render parameters (`scale_denominator`, `view_bbox`), which
    /// only a render has.
    pub fn check_column_expr(&self, id: &str, expr: &str) -> Result<Option<String>, SessionError> {
        self.require_imported_attributes(id)?;
        let (table, _, _) = self.layer_table(id)?;
        let db = self.db.as_ref().ok_or(SessionError::NoDatabase)?;
        Ok(column_check(db.check_column_expr(table, expr, None))?.err())
    }

    /// Add a column to a vector layer's table, computed from `expr` for
    /// every feature (`POP_EST / ST_Area(geom)`), as one undo step: undo
    /// drops it. `data_type` is a DuckDB type (`DOUBLE`, `BIGINT`,
    /// `VARCHAR`, `DECIMAL(10, 2)`) the values are cast to; without it the
    /// column takes the expression's type, and a bare `NULL` makes a
    /// `VARCHAR` column.
    ///
    /// Everything is checked before anything runs, in this order: the
    /// layer (a vector layer reading a table of the project database) and
    /// its lock; the name (new to the table, ignoring case, and made of
    /// letters, digits, `_` and spaces); the expression
    /// ([`check_column_expr`](Self::check_column_expr): one value of one
    /// `SELECT`, so nothing smuggled into it runs); the type. A value that
    /// fails while the column is computed (a cast that fails for one
    /// feature) is an error that leaves the table unchanged and records
    /// nothing. Nested and geometry result columns are refused so feature
    /// IDs remain stable. An explicit cast to a scalar type is supported.
    pub fn add_column(
        &mut self,
        id: &str,
        name: &str,
        data_type: Option<&str>,
        expr: &str,
    ) -> Result<(), SessionError> {
        match self.prepare_add_column(id, name, data_type, expr)? {
            Some(command) => self.execute_data(command),
            None => Ok(()),
        }
    }

    /// [`add_column`](Self::add_column)'s checks and command, run by the
    /// public call, the `data.column.add` adapter and its change-set step
    /// (#505); always `Some`.
    pub(crate) fn prepare_add_column(
        &self,
        id: &str,
        name: &str,
        data_type: Option<&str>,
        expr: &str,
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        Ok(Some(Box::new(
            self.checked_add_column(id, name, data_type, expr)?,
        )))
    }

    fn checked_add_column(
        &self,
        id: &str,
        name: &str,
        data_type: Option<&str>,
        expr: &str,
    ) -> Result<AddColumn, SessionError> {
        self.require_mutable_vector_data(id)?;
        let (table, _, _) = self.layer_table(id)?;
        let table = table.to_string();
        self.check_unlocked(Self::parse_id(id)?)?;
        let db = self.db.as_ref().ok_or(SessionError::NoDatabase)?;
        let name = name.trim();
        check_column_name(name)?;
        if let Some(existing) = db
            .describe(&table)?
            .into_iter()
            .find(|c| c.name.eq_ignore_ascii_case(name))
        {
            return Err(SessionError::Other(format!(
                "the layer already has a column “{}”",
                existing.name
            )));
        }
        let inferred = column_check(db.check_column_expr(&table, expr, None))?
            .map_err(|e| SessionError::Other(format!("invalid expression: {e}")))?;
        let data_type = match data_type.map(str::trim) {
            Some(given) => {
                let checked = carto_data::check_type_name(given)
                    .and_then(|()| db.check_column_expr(&table, expr, Some(given)));
                column_check(checked)?
                    .map_err(|e| SessionError::Other(format!("invalid type “{given}”: {e}")))?
            }
            // DuckDB types an untyped NULL as INTEGER.
            None if expr.trim().eq_ignore_ascii_case("NULL") => "VARCHAR".to_string(),
            None => inferred,
        };
        db.check_column_update_type(name, &data_type)?;
        let command = AddColumn {
            link: self.data_link()?,
            layer: Self::parse_id(id)?,
            table,
            column: name.to_string(),
            data_type,
            expr: expr.to_string(),
        };
        Ok(command)
    }

    /// Recompute an existing column of a vector layer's table from `expr`,
    /// as one undo step: undo restores every old value exactly. Checked as
    /// [`add_column`](Self::add_column) checks, with the value cast to the
    /// column's type; geometry and nested target columns are refused to
    /// preserve feature IDs.
    pub fn set_column(&mut self, id: &str, name: &str, expr: &str) -> Result<(), SessionError> {
        let backup = self.backup_table_name()?;
        match self.prepare_set_column(id, name, expr, backup)? {
            Some(command) => self.execute_data(command),
            None => Ok(()),
        }
    }

    /// [`set_column`](Self::set_column)'s checks and command, its old
    /// values kept in the new table `backup` (#505); always `Some`.
    pub(crate) fn prepare_set_column(
        &self,
        id: &str,
        name: &str,
        expr: &str,
        backup: String,
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        let (table, column, data_type) = self.editable_column(id, name)?;
        let db = self.db.as_ref().ok_or(SessionError::NoDatabase)?;
        column_check(db.check_column_expr(&table, expr, None))?
            .map_err(|e| SessionError::Other(format!("invalid expression: {e}")))?;
        column_check(db.check_column_expr(&table, expr, Some(&data_type)))?.map_err(|e| {
            SessionError::Other(format!("the expression does not fit “{column}”: {e}"))
        })?;
        let command = SetColumn {
            link: self.data_link()?,
            layer: Self::parse_id(id)?,
            table,
            column,
            expr: expr.to_string(),
            backup,
        };
        Ok(Some(Box::new(command)))
    }

    /// Drop a column of a vector layer's table, as one undo step: undo adds
    /// it back, last, with every value. Geometry and nested columns are
    /// refused because restoring those values could change feature IDs.
    pub fn drop_column(&mut self, id: &str, name: &str) -> Result<(), SessionError> {
        let backup = self.backup_table_name()?;
        match self.prepare_drop_column(id, name, backup)? {
            Some(command) => self.execute_data(command),
            None => Ok(()),
        }
    }

    /// [`drop_column`](Self::drop_column)'s checks and command, its values
    /// kept in the new table `backup` (#505); always `Some`. A change-set
    /// revert (`data.column.remove` in `changeset::REVERT_PREPARERS`) names
    /// its backup with [`fresh_undo_table`](Self::fresh_undo_table).
    pub(crate) fn prepare_drop_column(
        &self,
        id: &str,
        name: &str,
        backup: String,
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        let (table, column, data_type) = self.editable_column(id, name)?;
        let command = DropColumn {
            link: self.data_link()?,
            layer: Self::parse_id(id)?,
            table,
            column,
            data_type,
            backup,
        };
        Ok(Some(Box::new(command)))
    }

    /// A backup table name no other can have, for a preparer that holds
    /// only `&self` (a change-set revert, #505): `__carto_undo_` and a
    /// random UUID, which [`next_undo_table`](Self::next_undo_table)'s
    /// counter never makes.
    pub(crate) fn fresh_undo_table() -> String {
        format!("{UNDO_TABLE_PREFIX}{}", uuid::Uuid::new_v4().simple())
    }

    /// The table, column name (as the table spells it) and type of a
    /// column the field calculator may change: of an unlocked vector
    /// layer, not its geometry.
    fn editable_column(
        &self,
        id: &str,
        name: &str,
    ) -> Result<(String, String, String), SessionError> {
        self.require_mutable_vector_data(id)?;
        let (table, geometry_column, _) = self.layer_table(id)?;
        self.check_unlocked(Self::parse_id(id)?)?;
        let db = self.db.as_ref().ok_or(SessionError::NoDatabase)?;
        Self::editable_table_column(db, table, geometry_column, name)
    }

    fn editable_table_column(
        db: &Database,
        table: &str,
        geometry_column: &str,
        name: &str,
    ) -> Result<(String, String, String), SessionError> {
        let name = name.trim();
        let column = db
            .describe(table)?
            .into_iter()
            .find(|c| c.name.eq_ignore_ascii_case(name))
            .ok_or_else(|| SessionError::Other(format!("the layer has no column “{name}”")))?;
        if column.name == geometry_column {
            return Err(SessionError::Other(format!(
                "“{}” is the layer's geometry column",
                column.name
            )));
        }
        // An imported column named `rowid` hides the feature ids that undo
        // restores by.
        check_not_feature_id(&column.name)?;
        db.check_column_update_type(&column.name, &column.data_type)?;
        Ok((table.to_string(), column.name, column.data_type))
    }

    /// The backup table of a column the public `set_column`/`drop_column`
    /// are about to change, before their checks run: without a database
    /// nothing is allocated (the checks refuse the call, the layer first).
    fn backup_table_name(&mut self) -> Result<String, SessionError> {
        if self.db.is_none() {
            return Ok(String::new());
        }
        self.next_undo_table()
    }

    /// A name for a new backup table, `__carto_undo_<n>`, that no table of
    /// the database has.
    fn next_undo_table(&mut self) -> Result<String, SessionError> {
        let db = self.db.as_ref().ok_or(SessionError::NoDatabase)?;
        let tables = db.list_tables()?;
        loop {
            self.undo_tables += 1;
            let name = format!("{UNDO_TABLE_PREFIX}{}", self.undo_tables);
            if !tables.iter().any(|t| t.name.eq_ignore_ascii_case(&name)) {
                return Ok(name);
            }
        }
    }

    /// Run a data command as its own undo step (or in the open
    /// transaction), and drop the scene, whether it succeeded or failed.
    fn execute_data(&mut self, command: Box<dyn Command>) -> Result<(), SessionError> {
        let result = self.history.execute(&mut self.project, command);
        self.after_history();
        Ok(result?)
    }

    /// A layer's style as pretty-printed JSON, the editing surface shared by
    /// the CLI and the agent: a [`VectorStyle`] for a vector layer, a
    /// [`RasterStyle`] for a raster layer.
    pub fn style_json(&self, id: &str) -> Result<String, SessionError> {
        if let Ok(style) = self.raster_style_ref(id) {
            return Ok(style.to_json()?);
        }
        Ok(self.vector_style(id)?.to_json()?)
    }

    /// Replace a layer's style with parsed and validated JSON, a vector or a
    /// raster style as the layer is. See [`set_style`](Self::set_style) and
    /// [`set_raster_style`](Self::set_raster_style).
    pub fn set_style_json(&mut self, id: &str, json: &str) -> Result<bool, SessionError> {
        let command = self.prepare_style_json(id, json, EditIntent::Manual)?;
        self.execute_command(command)
    }

    /// [`set_style_json`](Self::set_style_json)'s checks and command. For a
    /// raster layer this reads the raster's metadata (file or network I/O)
    /// to validate the style against its band count, as
    /// [`set_raster_style`](Self::set_raster_style) does.
    pub(crate) fn prepare_style_json(
        &self,
        id: &str,
        json: &str,
        intent: EditIntent,
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        if self.raster_style_ref(id).is_ok() {
            let style: RasterStyle = serde_json::from_str(json).map_err(StyleError::from)?;
            let prepared = self.raster_source_snapshot(id)?.prepare_style(style)?;
            return self.prepare_raster_style_command(id, prepared, intent);
        }
        self.vector_style(id)?;
        self.check_unlocked(Self::parse_id(id)?)?;
        let document = serde_json::from_str(json).map_err(StyleError::from)?;
        self.prepare_vector_style_document_for(id, &document, intent)
    }

    /// The shared full vector-style surface: find/unlock the target, then
    /// validate the closed document and its semantic field constraints before
    /// preparing a command. Capability calls, change-set steps and native JSON
    /// edits cannot silently discard fields that serde does not represent (#613).
    pub(crate) fn prepare_vector_style_document(
        &self,
        id: &str,
        document: &serde_json::Value,
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        self.prepare_vector_style_document_for(id, document, EditIntent::Capability)
    }

    fn prepare_vector_style_document_for(
        &self,
        id: &str,
        document: &serde_json::Value,
        intent: EditIntent,
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        self.vector_style(id)?;
        self.check_unlocked(Self::parse_id(id)?)?;
        let style =
            style_patch::validate_style_document(document).map_err(SessionError::Validation)?;
        self.prepare_style_for(id, style, intent)
    }

    fn raster_style_ref(&self, id: &str) -> Result<&RasterStyle, SessionError> {
        let layer = self
            .project
            .layer(Self::parse_id(id)?)
            .ok_or_else(|| SessionError::LayerNotFound(id.to_string()))?;
        match &layer.kind {
            LayerKind::Raster { style, .. } => Ok(style),
            _ => Err(SessionError::NotRasterLayer(id.to_string())),
        }
    }

    /// What GDAL reports about a raster layer's file (its bands, for the
    /// raster inspector's band popups).
    pub fn layer_raster_info(&self, id: &str) -> Result<RasterInfo, SessionError> {
        self.raster_source_snapshot(id)?.read_info()
    }

    /// Explicit retry after restoring a linked raster. Use a new scene data
    /// version so even a failed window cached at this viewport is read again.
    /// Does not mutate the project, its database or Undo history.
    pub fn retry_raster_render(&mut self, id: &str) -> Result<(), SessionError> {
        self.raster_style_ref(id)?;
        self.scene.invalidate();
        Ok(())
    }

    /// Snapshot only: no file or network reads while the session is locked.
    pub fn raster_source_snapshot(&self, id: &str) -> Result<RasterSourceSnapshot, SessionError> {
        let layer = self
            .project
            .layer(Self::parse_id(id)?)
            .ok_or_else(|| SessionError::LayerNotFound(id.to_string()))?;
        match &layer.kind {
            LayerKind::Raster { source, style } => Ok(RasterSourceSnapshot {
                source: source.clone(),
                package_dir: self.raster_package_dir().map(Path::to_path_buf),
                style: style.clone(),
            }),
            _ => Err(SessionError::NotRasterLayer(id.to_string())),
        }
    }

    /// A raster layer's style.
    pub fn raster_style(&self, id: &str) -> Result<RasterStyle, SessionError> {
        Ok(self.raster_style_ref(id)?.clone())
    }

    /// Replace a raster layer's style as one undo step ("Change style").
    /// Returns `false`, and records nothing, when it is unchanged. The style
    /// is validated ([`RasterStyle::validate`]) against the raster's band
    /// count when the raster can be read. Refused when the layer is locked.
    pub fn set_raster_style(&mut self, id: &str, style: RasterStyle) -> Result<bool, SessionError> {
        let command = self.prepare_raster_style_for(id, style, EditIntent::Manual)?;
        self.execute_command(command)
    }

    /// [`set_raster_style`](Self::set_raster_style)'s checks and command:
    /// the raster's metadata is read (file or network I/O) to validate the
    /// style against its band count, then the command is prepared as
    /// [`apply_prepared_raster_style`](Self::apply_prepared_raster_style)
    /// prepares it.
    pub(crate) fn prepare_raster_style(
        &self,
        id: &str,
        style: RasterStyle,
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        self.prepare_raster_style_for(id, style, EditIntent::Capability)
    }

    fn prepare_raster_style_for(
        &self,
        id: &str,
        style: RasterStyle,
        intent: EditIntent,
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        let source = self.raster_source_snapshot(id)?;
        if source.style != style {
            self.check_style_constraints(id, intent)?;
        }
        let prepared = source.prepare_style(style)?;
        self.prepare_raster_style_command(id, prepared, intent)
    }

    /// Commit without I/O. Do not overwrite a source change, Undo or an edit
    /// from another window that happened while metadata was being read.
    pub fn apply_prepared_raster_style(
        &mut self,
        id: &str,
        prepared: PreparedRasterStyle,
    ) -> Result<bool, SessionError> {
        let command = self.prepare_raster_style_command(id, prepared, EditIntent::Manual)?;
        self.execute_command(command)
    }

    /// [`apply_prepared_raster_style`](Self::apply_prepared_raster_style)'s
    /// checks and command, without I/O.
    fn prepare_raster_style_command(
        &self,
        id: &str,
        prepared: PreparedRasterStyle,
        intent: EditIntent,
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        let current = self.raster_source_snapshot(id)?;
        if current != prepared.source {
            return Err(SessionError::Other(
                "The raster source or style changed while metadata was loading; try again".into(),
            ));
        }
        let layer_id = Self::parse_id(id)?;
        self.check_unlocked(layer_id)?;
        if current.style == prepared.style {
            return Ok(None);
        }
        self.check_style_constraints(id, intent)?;
        Ok(Some(Box::new(SetRasterStyle::new(
            layer_id,
            prepared.style,
        ))))
    }

    /// Record a prepared command as one undo step; `false` for `None`.
    fn execute_command(&mut self, command: Option<Box<dyn Command>>) -> Result<bool, SessionError> {
        let Some(command) = command else {
            return Ok(false);
        };
        self.history.execute(&mut self.project, command)?;
        Ok(true)
    }

    /// Replace a vector layer's style as one undo step. Returns `false`, and
    /// records nothing, when the style is unchanged. Refused when the layer
    /// is locked.
    pub fn set_style(&mut self, id: &str, style: VectorStyle) -> Result<bool, SessionError> {
        let command = self.prepare_style_for(id, style, EditIntent::Manual)?;
        self.execute_command(command)
    }

    /// Commit the native inspector's delayed edit only against its original style.
    pub fn set_style_if_current(
        &mut self,
        id: &str,
        expected: &VectorStyle,
        style: VectorStyle,
    ) -> Result<bool, SessionError> {
        self.terrain_writable()?;
        if self.style(id)? != *expected {
            return Err(SessionError::Constraint(
                "The layer style changed while you were editing. Review its current style and try again.".into(),
            ));
        }
        self.set_style(id, style)
    }

    /// [`set_style`](Self::set_style)'s checks and command.
    pub(crate) fn prepare_style(
        &self,
        id: &str,
        style: VectorStyle,
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        self.prepare_style_for(id, style, EditIntent::Capability)
    }

    fn prepare_style_for(
        &self,
        id: &str,
        style: VectorStyle,
        intent: EditIntent,
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        // A stale layer, then a locked one, then the style's own problems.
        let current = self.vector_style(id)?;
        self.check_unlocked(Self::parse_id(id)?)?;
        style_patch::validate_style_semantics(&style).map_err(SessionError::Validation)?;
        if *current == style {
            return Ok(None);
        }
        self.check_knockout_geometry(id, &style)?;
        self.check_style_constraints(id, intent)?;
        Ok(Some(Box::new(SetStyle::new(Self::parse_id(id)?, style))))
    }

    /// Validate constant knockout widths against the geometry when the whole
    /// table has one applicable family. Mixed tables and SQL widths are
    /// checked per feature after each style rule's filter has been applied.
    fn check_knockout_geometry(&self, id: &str, style: &VectorStyle) -> Result<(), SessionError> {
        let mut knockouts = style
            .rules
            .iter()
            .enumerate()
            .flat_map(|(r, rule)| {
                rule.symbol
                    .layers
                    .iter()
                    .enumerate()
                    .filter_map(move |(i, layer)| {
                        if let style::SymbolLayer::Knockout(symbol) = layer {
                            Some((r, i, symbol))
                        } else {
                            None
                        }
                    })
            })
            .peekable();
        if knockouts.peek().is_none() {
            return Ok(());
        }
        let Some(LayerKind::Vector {
            source:
                VectorSource::Table {
                    table,
                    geometry_column,
                    ..
                },
            ..
        }) = self
            .project
            .layer(Self::parse_id(id)?)
            .map(|layer| &layer.kind)
        else {
            return Ok(());
        };
        let db = self.db.as_ref().ok_or(SessionError::NoDatabase)?;
        let types = db.geometry_types(table, geometry_column)?;
        if types.is_empty() {
            return Ok(());
        }
        let lines = types
            .iter()
            .all(|t| matches!(t.as_str(), "LINESTRING" | "MULTILINESTRING"));
        let points = types
            .iter()
            .all(|t| matches!(t.as_str(), "POINT" | "MULTIPOINT"));
        for (r, i, symbol) in knockouts {
            let message = if points {
                "Knockout needs line or polygon geometry."
            } else if lines && symbol.width_pt.constant() == Some(&0.) {
                "Line knockout width must be greater than zero. Zero erases polygon interiors."
            } else {
                continue;
            };
            return Err(SessionError::Validation(vec![ValidationProblem {
                path: format!("/style/rules/{r}/symbol/layers/{i}/width_pt"),
                code: "range".into(),
                message: message.into(),
            }]));
        }
        Ok(())
    }

    /// A vector layer's label overrides.
    fn overrides_of(&self, id: &str) -> Result<&BTreeMap<i64, LabelOverride>, SessionError> {
        let layer = self
            .project
            .layer(Self::parse_id(id)?)
            .ok_or_else(|| SessionError::LayerNotFound(id.to_string()))?;
        layer
            .kind
            .label_overrides()
            .ok_or_else(|| SessionError::NotVectorLayer(id.to_string()))
    }

    /// A vector layer's label overrides (PLAN §3.3), in feature-id order.
    pub fn label_overrides(&self, id: &str) -> Result<Vec<(i64, LabelOverride)>, SessionError> {
        Ok(self
            .overrides_of(id)?
            .iter()
            .map(|(fid, o)| (*fid, o.clone()))
            .collect())
    }

    /// Set the label override of feature `feature_id` (its `rowid`) of a
    /// vector layer, replacing any it had, as one undo step. The position
    /// is in the layer's CRS (see [`label_anchor_from_canvas`]). An
    /// override that changes nothing (every field its default) removes the
    /// feature's. Returns `false`, and records nothing, when the feature's
    /// override would not change. Refused when the layer is locked, and for
    /// a position or rotation that is not finite.
    ///
    /// [`label_anchor_from_canvas`]: Self::label_anchor_from_canvas
    pub fn set_label_override(
        &mut self,
        id: &str,
        feature_id: i64,
        label_override: LabelOverride,
    ) -> Result<bool, SessionError> {
        let command =
            self.prepare_label_override_for(id, feature_id, label_override, EditIntent::Manual)?;
        self.execute_command(command)
    }

    /// [`set_label_override`](Self::set_label_override)'s checks and
    /// command.
    pub(crate) fn prepare_label_override(
        &self,
        id: &str,
        feature_id: i64,
        label_override: LabelOverride,
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        self.prepare_label_override_for(id, feature_id, label_override, EditIntent::Capability)
    }

    fn prepare_label_override_for(
        &self,
        id: &str,
        feature_id: i64,
        label_override: LabelOverride,
        intent: EditIntent,
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        let finite = label_override
            .position
            .is_none_or(|p| p.iter().all(|v| v.is_finite()))
            && label_override.rotation_deg.is_none_or(f64::is_finite);
        if !finite {
            return Err(SessionError::Other(
                "a label's position and rotation must be finite numbers".into(),
            ));
        }
        let next = (!label_override.is_empty()).then_some(label_override);
        self.prepare_label_override_edit(id, feature_id, next, intent)
    }

    /// Remove the label override of one feature of a vector layer, as one
    /// undo step: its label goes back to automatic placement. Returns
    /// `false` when it had none. Refused when the layer is locked.
    pub fn clear_label_override(
        &mut self,
        id: &str,
        feature_id: i64,
    ) -> Result<bool, SessionError> {
        let command = self.prepare_clear_label_override_for(id, feature_id, EditIntent::Manual)?;
        self.execute_command(command)
    }

    /// [`clear_label_override`](Self::clear_label_override)'s checks and
    /// command.
    pub(crate) fn prepare_clear_label_override(
        &self,
        id: &str,
        feature_id: i64,
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        self.prepare_clear_label_override_for(id, feature_id, EditIntent::Capability)
    }

    fn prepare_clear_label_override_for(
        &self,
        id: &str,
        feature_id: i64,
        intent: EditIntent,
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        self.prepare_label_override_edit(id, feature_id, None, intent)
    }

    fn prepare_label_override_edit(
        &self,
        id: &str,
        feature_id: i64,
        next: Option<LabelOverride>,
        intent: EditIntent,
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        let current = self.overrides_of(id)?.get(&feature_id).cloned();
        let layer = Self::parse_id(id)?;
        self.check_unlocked(layer)?;
        if current == next {
            return Ok(None);
        }
        self.check_label_constraints(id, feature_id, current.as_ref(), next.as_ref(), intent)?;
        Ok(Some(Box::new(SetLabelOverride::new(
            layer, feature_id, next,
        ))))
    }

    /// Remove every label override of a vector layer, as one undo step.
    /// Returns `false` when it had none. Refused when the layer is locked.
    pub fn clear_label_overrides(&mut self, id: &str) -> Result<bool, SessionError> {
        let command = self.prepare_clear_label_overrides_for(id, EditIntent::Manual)?;
        self.execute_command(command)
    }

    /// [`clear_label_overrides`](Self::clear_label_overrides)'s checks and
    /// command.
    pub(crate) fn prepare_clear_label_overrides(
        &self,
        id: &str,
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        self.prepare_clear_label_overrides_for(id, EditIntent::Capability)
    }

    fn prepare_clear_label_overrides_for(
        &self,
        id: &str,
        intent: EditIntent,
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        let empty = self.overrides_of(id)?.is_empty();
        let layer = Self::parse_id(id)?;
        self.check_unlocked(layer)?;
        if empty {
            return Ok(None);
        }
        for (feature, before) in self.overrides_of(id)? {
            self.check_label_constraints(id, *feature, Some(before), None, intent)?;
        }
        Ok(Some(Box::new(ClearLabelOverrides::new(layer))))
    }

    /// Whether a canvas frame has been drawn: what
    /// [`placed_labels`](Self::placed_labels) and
    /// [`label_anchor_from_canvas`](Self::label_anchor_from_canvas) read.
    pub(crate) fn canvas_frame_drawn(&self) -> bool {
        self.canvas_labels.viewport.is_some()
    }

    /// The last settled canvas scene, guarded against an edit or pending frame.
    pub fn canvas_label_diagnostics(
        &self,
    ) -> Result<carto_core::display_list::LabelDiagnostics, SessionError> {
        let Some((revision, report)) = &self.canvas_labels.diagnostics else {
            return Err(SessionError::Other(
                "Wait for the map to finish drawing, then refresh labels.".into(),
            ));
        };
        if *revision != self.revision() {
            return Err(SessionError::Other(
                "The map changed. Wait for it to draw and refresh labels.".into(),
            ));
        }
        Ok(report.as_deref().cloned().unwrap_or_default())
    }

    /// The labels the last canvas frame
    /// ([`render_into_texture`](Self::render_into_texture)) drew, in drawing
    /// order, in that frame's canvas points; empty before the first frame.
    /// For the app's hit testing and label tool (#200).
    pub fn placed_labels(&self) -> Vec<PlacedLabel> {
        let Some(t) = self.canvas_labels.transform else {
            return Vec::new();
        };
        let map = |p: [f32; 2]| {
            let [x, y] = t.apply([f64::from(p[0]), f64::from(p[1])]);
            [x as f32, y as f32]
        };
        self.canvas_labels
            .labels
            .iter()
            .map(|l| {
                let overridden = self
                    .project
                    .layer(l.feature.layer)
                    .and_then(|layer| layer.kind.label_overrides())
                    .is_some_and(|o| o.contains_key(&l.feature.feature_id));
                PlacedLabel {
                    layer_id: l.feature.layer.to_string(),
                    feature_id: l.feature.feature_id,
                    text: l.text.clone(),
                    source: l.source,
                    quad: l.quad.map(map),
                    anchor: map(l.anchor),
                    rotation_deg: l.rotation_deg,
                    overridden,
                }
            })
            .collect()
    }

    /// The point at (`x_pt`, `y_pt`) canvas points of the last canvas frame
    /// in the CRS of vector layer `id`: what a label override's position
    /// takes to put the label's anchor there. Fails before the first frame,
    /// and where the point does not map into the layer's CRS.
    pub fn label_anchor_from_canvas(
        &self,
        id: &str,
        x_pt: f64,
        y_pt: f64,
    ) -> Result<[f64; 2], SessionError> {
        let (_, _, crs) = self.layer_table(id)?;
        let vp = self
            .canvas_labels
            .viewport
            .ok_or_else(|| SessionError::Other("no canvas frame has been drawn yet".into()))?;
        let s = vp.scale();
        let map = [vp.extent.min_x + x_pt / s, vp.extent.max_y - y_pt / s];
        carto_data::transform_points(&[map], &self.crs(), &crs.to_auth_string())[0].ok_or_else(
            || {
                SessionError::Other(format!(
                    "the point ({x_pt}, {y_pt}) has no position in the layer's CRS"
                ))
            },
        )
    }

    /// The style library's presets (PLAN §3.2), in matching order.
    pub fn list_style_presets(&self) -> Vec<StylePresetSummary> {
        library::presets()
            .iter()
            .map(|p| StylePresetSummary {
                id: p.id.clone(),
                name: p.name.clone(),
                description: p.description.clone(),
                geometry: p.geometry.as_str().to_string(),
            })
            .collect()
    }

    /// Give a vector layer the style of the preset `preset_id`, as
    /// [`set_style`](Self::set_style) does: one undo step, `false` when
    /// unchanged, refused when locked. A preset for another kind of
    /// geometry still applies: the caller asked for it. The `places`
    /// preset's label is fitted to the layer's columns as on import.
    pub fn apply_style_preset(&mut self, id: &str, preset_id: &str) -> Result<bool, SessionError> {
        let command = self.prepare_style_preset_for(id, preset_id, EditIntent::Manual)?;
        self.execute_command(command)
    }

    /// [`apply_style_preset`](Self::apply_style_preset)'s checks and
    /// command. An unknown preset is a [`SessionError::Validation`]
    /// `missing_target` at `/preset_id`, after the layer is found and
    /// unlocked.
    pub(crate) fn prepare_style_preset(
        &self,
        id: &str,
        preset_id: &str,
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        self.prepare_style_preset_for(id, preset_id, EditIntent::Capability)
    }

    fn prepare_style_preset_for(
        &self,
        id: &str,
        preset_id: &str,
        intent: EditIntent,
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        self.vector_style(id)?;
        self.check_unlocked(Self::parse_id(id)?)?;
        let preset = library::preset(preset_id).ok_or_else(|| {
            let ids: Vec<&str> = library::presets().iter().map(|p| p.id.as_str()).collect();
            SessionError::Validation(vec![ValidationProblem {
                path: "/preset_id".into(),
                code: "missing_target".into(),
                message: format!("no style preset “{preset_id}” (one of {})", ids.join(", ")),
            }])
        })?;
        let columns = self.vector_columns(id)?.unwrap_or_default();
        let columns: Vec<&str> = columns.iter().map(String::as_str).collect();
        let style = library::fit_preset(preset, &columns);
        self.prepare_style_for(id, style, intent)
    }

    /// The column names of a vector layer's table, or `None` when the
    /// project has no database or the source is not a table there.
    fn vector_columns(&self, id: &str) -> Result<Option<Vec<String>>, SessionError> {
        let layer_id = Self::parse_id(id)?;
        let Some(layer) = self.project.layer(layer_id) else {
            return Err(SessionError::LayerNotFound(id.to_string()));
        };
        let LayerKind::Vector { source, .. } = &layer.kind else {
            return Err(SessionError::NotVectorLayer(id.to_string()));
        };
        let (VectorSource::Table { table, .. }, Some(db)) = (source, self.db.as_ref()) else {
            return Ok(None);
        };
        Ok(Some(
            db.describe(table)?.into_iter().map(|c| c.name).collect(),
        ))
    }

    /// The style library's colour ramps, the names `color_ramp(name, t)`
    /// takes in style SQL.
    pub fn color_ramps(&self) -> Vec<ColorRamp> {
        library::ramps().to_vec()
    }

    /// The style library's swatches: named colours in groups.
    pub fn swatches(&self) -> Vec<Swatch> {
        library::swatches().to_vec()
    }

    /// A new symbol layer of `kind` with the defaults, for the vector layer
    /// `id`: what the style inspector adds to a rule. A label's text is the
    /// layer's name column when it has one ([`library::new_symbol_layer`]).
    /// Nothing changes; the caller puts it in a style.
    pub fn new_symbol_layer(
        &self,
        id: &str,
        kind: SymbolLayerKind,
    ) -> Result<style::SymbolLayer, SessionError> {
        let columns = self.vector_columns(id)?.unwrap_or_default();
        let columns: Vec<&str> = columns.iter().map(String::as_str).collect();
        Ok(library::new_symbol_layer(kind, &columns))
    }

    /// Fill, stroke and stroke width of the layer's first rule, or `None`
    /// when they are not all constants (see [`VectorStyle::simple_style`]).
    pub fn simple_style(&self, id: &str) -> Result<Option<SimpleStyle>, SessionError> {
        Ok(self.vector_style(id)?.simple_style())
    }

    /// Set the `Some` fields of `simple` on the layer's first rule as one
    /// undo step (see [`VectorStyle::set_simple_style`]). Returns `false`
    /// when nothing changed.
    pub fn set_simple_style(
        &mut self,
        id: &str,
        simple: &SimpleStyle,
    ) -> Result<bool, SessionError> {
        let command = self.prepare_simple_style_for(id, simple, EditIntent::Manual)?;
        self.execute_command(command)
    }

    /// [`set_simple_style`](Self::set_simple_style)'s checks and command.
    pub(crate) fn prepare_simple_style(
        &self,
        id: &str,
        simple: &SimpleStyle,
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        self.prepare_simple_style_for(id, simple, EditIntent::Capability)
    }

    fn prepare_simple_style_for(
        &self,
        id: &str,
        simple: &SimpleStyle,
        intent: EditIntent,
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        let mut style = self.vector_style(id)?.clone();
        style.set_simple_style(simple);
        self.prepare_style_for(id, style, intent)
    }

    /// The layer-wide label settings of vector layer `id`: its first rule's
    /// first label layer ([`VectorStyle::simple_label`]); `None` without one
    /// or when its size, colour or halo width is SQL (#731).
    pub fn simple_label(&self, id: &str) -> Result<Option<SimpleLabel>, SessionError> {
        Ok(self.vector_style(id)?.simple_label())
    }

    /// Set the `Some` fields of `simple` on the layer's first label layer as
    /// one undo step (see [`VectorStyle::set_simple_label`]). Returns `false`
    /// when nothing changed; refuses at `/layer_id` when the first rule has no
    /// label.
    pub fn set_simple_label(
        &mut self,
        id: &str,
        simple: &SimpleLabel,
    ) -> Result<bool, SessionError> {
        let command = self.prepare_simple_label_for(id, simple, EditIntent::Manual)?;
        self.execute_command(command)
    }

    /// [`set_simple_label`](Self::set_simple_label)'s checks and command: the
    /// same `SetStyle` command a whole-style edit records.
    pub(crate) fn prepare_simple_label(
        &self,
        id: &str,
        simple: &SimpleLabel,
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        self.prepare_simple_label_for(id, simple, EditIntent::Capability)
    }

    fn prepare_simple_label_for(
        &self,
        id: &str,
        simple: &SimpleLabel,
        intent: EditIntent,
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        let mut style = self.vector_style(id)?.clone();
        style.set_simple_label(simple).map_err(|error| {
            SessionError::Validation(vec![ValidationProblem {
                path: "/layer_id".into(),
                code: "missing_target".into(),
                message: error.to_string(),
            }])
        })?;
        self.prepare_style_for(id, style, intent)
    }

    /// The style JSON of vector layer `id` with the JSON Patch-like `ops`
    /// applied in order ([`style_patch::apply_style_patch`]), checked
    /// against `schemas/style.schema.json` and [`VectorStyle::validate`],
    /// then prepared as [`set_style`](Self::set_style) prepares it (locks,
    /// unchanged). Fields the ops do not touch keep their values. The
    /// problems are a [`SessionError::Validation`]: each at its JSON
    /// pointer under `/style` (in the patched document) or `/patch/<i>`,
    /// after the layer is found and unlocked.
    pub(crate) fn prepare_style_patch(
        &self,
        id: &str,
        ops: &[style_patch::StylePatchOp],
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        let current = serde_json::to_value(self.vector_style(id)?)?;
        self.check_unlocked(Self::parse_id(id)?)?;
        let patched =
            style_patch::apply_style_patch(&current, ops).map_err(SessionError::Validation)?;
        self.prepare_style(id, serde_json::from_value(patched)?)
    }

    /// Draw the map at `extent` into a Metal texture: the interactive canvas.
    ///
    /// `extent` is the view being shown, which during a pan or pinch runs
    /// ahead of the committed project view; it is grown to the texture's
    /// aspect as [`fit_extent`] describes. `scale` is texture pixels per
    /// point: the scene is laid out in points (so stroke widths and marker
    /// sizes are in points, as on paper) and drawn at full pixel resolution.
    ///
    /// `kind` says whether the view is moving. Scenes are built on a render
    /// thread, never during this call (see [`SceneCache`]): a frame whose
    /// scene is built draws it; a [`FrameKind::Live`] frame (mid-gesture,
    /// mid-resize) draws the cached scene under a transform while the
    /// project is unchanged, the zoom has drifted at most 2× and the view
    /// stays within what the scene read; any other frame (a
    /// [`FrameKind::Settled`] frame of a moved view, an edited layer, new
    /// data) asks the render thread for its scene and draws the cached one
    /// moved into place meanwhile ([`last_frame_was_stale`] says so). The
    /// [scene observer](Self::set_scene_observer) hears when the scene is
    /// ready, and the next frame draws it. A project without data draws the
    /// empty background.
    ///
    /// [`last_frame_was_stale`]: Self::last_frame_was_stale
    ///
    /// # Safety
    ///
    /// The pointers in `target` must be live Metal objects as described on
    /// [`MetalTarget`]; the device and queue are retained by the process-wide
    /// renderer until a different pair is passed.
    pub unsafe fn render_into_texture(
        &mut self,
        target: &MetalTarget,
        scale: f64,
        extent: Bbox,
        kind: FrameKind,
    ) -> Result<(), SessionError> {
        // SAFETY: forwarded from the caller.
        unsafe { self.draw_canvas(target, scale, extent, Some(kind), false) }.map(|_| ())
    }

    /// Same canvas path with an atomic, bounded submitted-image receipt.
    /// # Safety
    /// Identical to [`Self::render_into_texture`]. Reporting performs no extra draw.
    pub unsafe fn render_into_texture_with_report(
        &mut self,
        target: &MetalTarget,
        scale: f64,
        extent: Bbox,
        kind: FrameKind,
    ) -> Result<terrain_render::TerrainCanvasReport, SessionError> {
        // SAFETY: forwarded unchanged from the caller.
        unsafe { self.draw_canvas(target, scale, extent, Some(kind), true) }?
            .ok_or_else(|| SessionError::Other("canvas report was not captured".into()))
    }

    /// Draw a canvas frame; `kind` `None` waits for the scene of exactly
    /// this view (an offscreen render that is read back).
    ///
    /// # Safety
    ///
    /// As for [`render_into_texture`](Self::render_into_texture).
    unsafe fn draw_canvas(
        &mut self,
        target: &MetalTarget,
        scale: f64,
        extent: Bbox,
        kind: Option<FrameKind>,
        capture_report: bool,
    ) -> Result<Option<terrain_render::TerrainCanvasReport>, SessionError> {
        let scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        let points = |px: u32| ((px as f64 / scale).round() as u32).max(1);
        let viewport = Viewport::fit(extent, points(target.width), points(target.height));
        self.synchronize_terrain_scene(if kind == Some(FrameKind::Live) {
            carto_core::terrain::TerrainQuality::Preview
        } else {
            carto_core::terrain::TerrainQuality::Final
        })?;
        self.scene
            .set_terrain_database_version(self.db.as_ref().map(|db| {
                carto_render::terrain_scene::TerrainDatabaseVersion {
                    database_id: db.id(),
                    revision: self.data_revision,
                }
            }));
        self.scene.set_assets(&self.assets);
        self.scene
            .set_terrain_target(Some((target.width, target.height, scale)));
        let cache_dir = self.raster_package_dir().map(Path::to_path_buf);
        self.scene.set_package_dir(cache_dir.as_deref());
        let scene_query_started = std::time::Instant::now();
        let frame = match kind {
            Some(kind) => self.scene.frame_with_optional_database(
                self.db.as_ref(),
                &self.project,
                viewport,
                kind,
            )?,
            None => self.scene.settled_scene_with_optional_database(
                self.db.as_ref(),
                &self.project,
                viewport,
            )?,
        };
        let scene_query_ns = scene_query_started
            .elapsed()
            .as_nanos()
            .min(u128::from(u64::MAX)) as u64;
        if *self.last_warnings.borrow() != frame.list.warnings {
            self.last_warnings.replace(frame.list.warnings.clone());
        }
        let scene = frame.pictures.map(|p| p.scene);
        if scene.is_none() || scene != self.canvas_labels.scene {
            self.canvas_labels.labels = scene_labels(frame.list);
            self.canvas_labels.scene = scene;
        }
        self.canvas_labels.diagnostics = (!frame.stale).then(|| {
            (
                self.project.revision,
                frame.list.root.label_diagnostics.clone(),
            )
        });
        self.canvas_labels.transform = Some(frame.transform);
        self.canvas_labels.viewport = Some(viewport);
        let transform = frame.transform.then_scale(scale);
        let render_submit_started = std::time::Instant::now();
        // SAFETY: forwarded from the caller.
        unsafe {
            with_shared_renderer(target.device, target.queue, |renderer| {
                renderer.render_scene(
                    target,
                    frame.list,
                    frame.pictures,
                    Some(Color::WHITE),
                    transform,
                )
            })
        }?;
        let render_submit_ns = render_submit_started
            .elapsed()
            .as_nanos()
            .min(u128::from(u64::MAX)) as u64;
        if let Some(terrain) = &self.terrain_scene {
            terrain.record_submitted(&self.project, frame.list);
        }
        let report = if capture_report {
            let mut report = match &self.terrain_scene {
                Some(terrain) => terrain.submitted_report(
                    &self.project,
                    frame.list,
                    target.width,
                    target.height,
                )?,
                None => terrain_render::TerrainCanvasReport::empty(target.width, target.height),
            };
            report.stale = frame.stale;
            report.scene_query_ns = scene_query_ns;
            report.render_submit_ns = render_submit_ns;
            Some(report)
        } else {
            None
        };
        Ok(report)
    }

    /// Whether the last [`render_into_texture`](Self::render_into_texture)
    /// frame drew an older scene (or nothing yet) while the render thread
    /// builds the one it asked for.
    pub fn last_frame_was_stale(&self) -> bool {
        self.scene.last_frame_was_stale()
    }

    /// Call `observer`, on the render thread, each time it has built a
    /// canvas scene; the app asks for a frame from it, which then draws the
    /// new scene. `None` stops the calls.
    pub fn set_scene_observer(&mut self, observer: Option<SceneObserver>) {
        self.scene.set_observer(observer);
    }

    /// Block until the render thread has built every canvas scene asked of
    /// it; the next frame draws the newest. Returns how long it waited. For
    /// tests, benchmarks and examples.
    pub fn wait_for_scene(&mut self) -> std::time::Duration {
        self.scene.wait()
    }

    /// [`render_png`](Self::render_png) through the Metal backend: draws the
    /// current view as the canvas does (a settled frame at one pixel per
    /// point, waiting for its scene) into an offscreen texture of the system
    /// GPU and reads it back. For exercising the GPU path headlessly (`carto
    /// render --gpu`); fails on machines without a Metal device. Visible terrain
    /// requires the shared prepared map preview/export path instead.
    #[cfg(feature = "offscreen")]
    pub fn render_png_gpu(&mut self, width: u32, height: u32) -> Result<Vec<u8>, SessionError> {
        use carto_render::metal::offscreen::Offscreen;
        if width == 0 || height == 0 {
            return Err(RenderError::Surface(width, height).into());
        }
        require_legacy_terrain_free(
            &self.project,
            &Viewport::fit(self.project.view.extent, width, height),
        )?;
        let gpu = Offscreen::system_default()
            .ok_or_else(|| RenderError::Gpu("no Metal device".into()))?;
        let texture = gpu.texture(width, height);
        let extent = self.project.view.extent;
        // SAFETY: the offscreen device, queue and texture outlive the call.
        unsafe { self.draw_canvas(&gpu.target(&texture), 1.0, extent, None, false) }?;
        Ok(gpu.read_png(&texture)?)
    }

    /// Scenes built for the canvas so far; for tests and diagnostics.
    pub fn scene_builds(&self) -> u64 {
        self.scene.builds()
    }

    /// Layers built for those scenes, one query per rule each: a scene
    /// assembled from the render thread's per-layer cache builds none. For
    /// tests and diagnostics.
    pub fn layer_builds(&self) -> u64 {
        self.scene.layer_builds()
    }
}

/// The label of an import job of `path`: `Import <name>`, the file name
/// when no layer name is given.
pub(crate) fn import_label(path: &Path, name: Option<&str>) -> String {
    format!(
        "Import {}",
        name.map_or_else(|| jobs::file_label(path), str::to_string)
    )
}

/// The first line of a DuckDB error message, without the excerpt of the
/// query that may follow it.
fn first_line(message: &str) -> String {
    message
        .lines()
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_string()
}

/// The labels of a scene, in its points: every text item naming its feature
/// in the `labels` group, measured as drawn.
fn scene_labels(list: &DisplayList) -> Vec<SceneLabel> {
    fn walk(group: &Group, out: &mut Vec<SceneLabel>) {
        for item in &group.items {
            match item {
                Item::Group(g) => walk(g, out),
                Item::Text(t) => out.extend(scene_label(t)),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    for group in carto_render::scene::placed_label_groups(&list.root) {
        walk(group, &mut out);
    }
    out
}

fn scene_label(t: &TextItem) -> Option<SceneLabel> {
    let quads = carto_render::text_quads(t);
    scene_label_from_quads(t, &quads)
}
fn scene_label_from_quads(t: &TextItem, quads: &[[[f32; 2]; 4]]) -> Option<SceneLabel> {
    let feature = t.feature?;
    let (first, last) = (quads.first()?, quads.last()?);
    // Along the baseline: straight text is level; text on a path runs from
    // the top left of its first glyph to the top right of its last.
    let direction = match &t.path {
        None => [1.0, 0.0],
        Some(_) => {
            let d = [last[1][0] - first[0][0], last[1][1] - first[0][1]];
            let len = d[0].hypot(d[1]);
            if len > 0.0 && len.is_finite() {
                [d[0] / len, d[1] / len]
            } else {
                [1.0, 0.0]
            }
        }
    };
    let normal = [-direction[1], direction[0]];
    let anchor = match &t.path {
        None => t.origin,
        Some(path) => {
            let (p, d) = point_along(path, t.origin[0])?;
            // The baseline's offset, towards the bottom of the glyphs.
            let n = [-d[1], d[0]];
            [p[0] + n[0] * t.origin[1], p[1] + n[1] * t.origin[1]]
        }
    };
    let dot = |p: [f32; 2], v: [f32; 2]| (p[0] - anchor[0]) * v[0] + (p[1] - anchor[1]) * v[1];
    let (mut s0, mut s1, mut n0, mut n1) = (
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
    );
    for corner in quads.iter().flatten() {
        let (s, n) = (dot(*corner, direction), dot(*corner, normal));
        (s0, s1, n0, n1) = (s0.min(s), s1.max(s), n0.min(n), n1.max(n));
    }
    let at = |s: f32, n: f32| {
        [
            anchor[0] + direction[0] * s + normal[0] * n,
            anchor[1] + direction[1] * s + normal[1] * n,
        ]
    };
    Some(SceneLabel {
        feature,
        source: t.label_origin,
        text: t.text.clone(),
        quad: [at(s0, n0), at(s1, n0), at(s1, n1), at(s0, n1)],
        anchor,
        rotation_deg: direction[1].atan2(direction[0]).to_degrees(),
    })
}

/// The point `distance` along `path` (its subpaths end to end, curves by
/// their end points), and the unit direction there; `None` for an empty
/// path. Past either end, the end.
fn point_along(
    path: &carto_core::display_list::Path,
    distance: f32,
) -> Option<([f32; 2], [f32; 2])> {
    use carto_core::display_list::PathCmd;
    let mut points: Vec<[f32; 2]> = Vec::new();
    for cmd in &path.commands {
        match *cmd {
            PathCmd::MoveTo(p) | PathCmd::LineTo(p) => points.push(p),
            PathCmd::QuadTo(_, p) | PathCmd::CubicTo(_, _, p) => points.push(p),
            PathCmd::Close => {}
        }
    }
    let mut walked = 0.0;
    let mut last = None;
    for w in points.windows(2) {
        let (dx, dy) = (w[1][0] - w[0][0], w[1][1] - w[0][1]);
        let len = dx.hypot(dy);
        if len <= 0.0 {
            continue;
        }
        let direction = [dx / len, dy / len];
        let t = ((distance - walked) / len).clamp(0.0, 1.0);
        last = Some(([w[0][0] + dx * t, w[0][1] + dy * t], direction));
        if walked + len >= distance {
            return last;
        }
        walked += len;
    }
    last
}

/// The extent a `width`×`height` canvas (in any unit, e.g. points) shows for
/// `extent`: grown, never shrunk, to the canvas's aspect ratio around its
/// centre, the same fit [`Session::render_into_texture`] and
/// [`Session::render_png`] apply. Gesture code measures pans and zoom anchors
/// against this rather than against `extent`. Returns `extent` unchanged for
/// an empty canvas.
pub fn fit_extent(extent: Bbox, width: f64, height: f64) -> Bbox {
    let usable = |v: f64| v.is_finite() && v > 0.0;
    if !(usable(width) && usable(height)) {
        return extent;
    }
    extent.fit_aspect(width / height)
}

#[cfg(test)]
mod tests {
    #[test]
    fn terrain_version_errors_preserve_native_json_session_and_history() {
        let mut session = super::Session::new("Open document");
        session
            .history
            .execute(
                &mut session.project,
                Box::new(carto_core::command::AddLayer {
                    layer: carto_core::Layer::group("Existing", vec![]),
                    index: None,
                }),
            )
            .unwrap();
        let before = session.project_json().unwrap();
        let undo = session.undo_label().map(str::to_owned);
        let mut replacement = serde_json::from_str::<serde_json::Value>(&before).unwrap();
        replacement["schema_version"] = 999.into();
        assert!(session.load_project_json(&replacement.to_string()).is_err());
        assert_eq!(session.project_json().unwrap(), before);
        assert_eq!(session.undo_label(), undo.as_deref());

        let document = carto_core::terrain::TerrainDocument::from_legacy(
            carto_core::RasterSource::File {
                path: "missing-relative-dem.tif".into(),
                managed: None,
            },
            carto_core::terrain::LegacyTerrainPipeline::classic(),
        );
        let mut replacement = carto_core::Project::new("Replacement");
        replacement.layers.push(carto_core::Layer::new(
            "Relief",
            carto_core::LayerKind::Terrain { document },
        ));
        let mut json = serde_json::to_value(replacement).unwrap();
        json["layers"][0]["document"]["pipeline"]["version"] = 999.into();
        assert!(session.load_project_json(&json.to_string()).is_err());
        assert_eq!(session.project_json().unwrap(), before);
        assert_eq!(session.undo_label(), undo.as_deref());
        assert!(session.undo().unwrap().is_some());
        assert!(session.project.layers.is_empty());
    }

    use super::*;
    use carto_render::metal::offscreen::Offscreen;
    use std::sync::Arc;

    const SQUARE: &str = r#"{"type": "FeatureCollection", "features": [{"type": "Feature",
        "properties": {}, "geometry": {"type": "Polygon",
        "coordinates": [[[-10, -10], [10, -10], [10, 10], [-10, 10], [-10, -10]]]}}]}"#;

    #[test]
    fn legacy_png_refuses_visible_terrain_before_source_or_gpu_acquisition() {
        let mut session = Session::new("Legacy render");
        let document = carto_core::terrain::TerrainDocument::from_legacy(
            carto_core::RasterSource::File {
                path: "missing-source-must-not-be-opened.tif".into(),
                managed: None,
            },
            carto_core::terrain::LegacyTerrainPipeline::classic(),
        );
        session.project.layers.push(Layer::group(
            "Terrain group",
            vec![Layer::new("Relief", LayerKind::Terrain { document })],
        ));
        let before = session.project_json().unwrap();
        assert!(matches!(
            session.render_png(32, 32),
            Err(SessionError::PreparedTerrainRequired)
        ));
        #[cfg(feature = "offscreen")]
        assert!(matches!(
            session.render_png_gpu(32, 32),
            Err(SessionError::PreparedTerrainRequired)
        ));
        assert_eq!(session.project_json().unwrap(), before);
        assert!(session.job_list().is_empty());
        assert!(!session.can_undo());
        // Invisible ancestry and scale ranges match the renderer's rules.
        // An empty real database permits the legacy white-background render.
        session.db = Some(Database::open_in_memory().unwrap());
        session.project.layers[0].visible = false;
        assert!(!session.render_png(32, 32).unwrap().is_empty());
        session.project.layers[0].visible = true;
        let scale = map_scale_denominator(
            &session.project,
            &Viewport::fit(session.project.view.extent, 32, 32),
        );
        session.project.layers[0].min_scale = Some(scale * 2.0);
        assert!(!session.render_png(32, 32).unwrap().is_empty());
        session.project.layers[0].min_scale = None;
        assert!(matches!(
            session.render_png(32, 32),
            Err(SessionError::PreparedTerrainRequired)
        ));
    }

    fn pixel(buf: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * width + x) * 4) as usize;
        [buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]
    }

    /// A PNG's width and unpremultiplied RGBA pixels.
    fn decode_png(png: &[u8]) -> (i32, Vec<u8>) {
        let image =
            skia_safe::images::deferred_from_encoded_data(skia_safe::Data::new_copy(png), None)
                .expect("a PNG");
        let info = skia_safe::ImageInfo::new(
            image.dimensions(),
            skia_safe::ColorType::RGBA8888,
            skia_safe::AlphaType::Unpremul,
            None,
        );
        let mut px = vec![0u8; info.compute_min_byte_size()];
        assert!(image.read_pixels(
            &info,
            &mut px,
            info.min_row_bytes(),
            (0, 0),
            skia_safe::image::CachingHint::Allow,
        ));
        (image.width(), px)
    }

    fn moved(b: Bbox, dx: f64, zoom: f64) -> Bbox {
        let [cx, cy] = b.center();
        let (hw, hh) = (b.width() / 2.0 / zoom, b.height() / 2.0 / zoom);
        Bbox::new(cx + dx - hw, cy - hh, cx + dx + hw, cy + hh)
    }

    /// A session with the one-square layer, and the layer's id.
    fn square_session(dir: &Path) -> (Session, String) {
        let path = dir.join("square.geojson");
        std::fs::write(&path, SQUARE).unwrap();
        let mut s = Session::new("canvas");
        let layer = s.import_vector(&path, None).unwrap();
        (s, layer.id)
    }

    const FILL: [u8; 4] = [0xcf, 0xd8, 0xdc, 255];
    const PAPER: [u8; 4] = [255, 255, 255, 255];

    // Without a GPU the canvas tests report themselves skipped and return
    // early (see `Offscreen::for_test`).

    /// A settled frame of `extent` once the render thread has built its
    /// scene: the first frame asks for it, the second draws it.
    fn settled_frame(s: &mut Session, target: &MetalTarget, scale: f64, extent: Bbox) {
        for _ in 0..2 {
            // SAFETY: the tests' offscreen device, queue and texture outlive the call.
            unsafe { s.render_into_texture(target, scale, extent, FrameKind::Settled) }.unwrap();
            s.wait_for_scene();
        }
        assert!(!s.last_frame_was_stale());
    }

    /// Draw a frame of `extent`, and report whether it was stale.
    fn draw(s: &mut Session, target: &MetalTarget, extent: Bbox, kind: FrameKind) -> bool {
        // SAFETY: the tests' offscreen device, queue and texture outlive the call.
        unsafe { s.render_into_texture(target, 2.0, extent, kind) }.unwrap();
        s.last_frame_was_stale()
    }

    #[test]
    fn canvas_reuses_the_scene_while_the_view_moves() {
        let Some(gpu) = Offscreen::for_test("canvas_reuses_the_scene_while_the_view_moves") else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let (mut s, layer) = square_session(dir.path());
        let tex = gpu.texture(400, 200);
        let target = gpu.target(&tex);
        use FrameKind::{Live, Settled};
        let ready = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let calls = ready.clone();
        s.set_scene_observer(Some(Arc::new(move || {
            calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        })));

        // The first frame has no scene to draw yet: paper, while the render
        // thread builds it; the observer hears when it is ready.
        let view = s.view_extent();
        assert!(draw(&mut s, &target, view, Settled), "stale");
        assert_eq!(pixel(&gpu.read_rgba(&tex), 400, 200, 100), PAPER);
        s.wait_for_scene();
        assert_eq!(ready.load(std::sync::atomic::Ordering::Relaxed), 1);
        assert!(!draw(&mut s, &target, view, Settled), "fresh");
        let px = gpu.read_rgba(&tex);
        // The square spans x ≈ 110..290 of 400 px.
        assert_eq!(
            pixel(&px, 400, 200, 100),
            FILL,
            "the square fills the centre"
        );
        assert_eq!(pixel(&px, 400, 260, 100), FILL, "right part of the square");
        assert_eq!(pixel(&px, 400, 100, 100), PAPER, "left of the square");
        assert_eq!(pixel(&px, 400, 2, 2), PAPER, "the corner is paper");
        assert_eq!(s.scene_builds(), 1);

        // A gesture: pan, then zoom in 1.5×; drawn from the cached scene.
        let width = view.width();
        let panned = moved(view, width * 0.3, 1.0);
        assert!(!draw(&mut s, &target, panned, Live));
        // Panning by 30 % of the view width moves the square ≈ 60 px left.
        let px = gpu.read_rgba(&tex);
        assert_eq!(pixel(&px, 400, 100, 100), FILL, "the square moved left");
        assert_eq!(pixel(&px, 400, 260, 100), PAPER, "and uncovered paper");
        let zoomed = moved(view, 0.0, 1.5);
        assert!(!draw(&mut s, &target, zoomed, Live));
        s.wait_for_scene();
        assert_eq!(s.scene_builds(), 1, "the gesture reused the scene");

        // Committing the view rebuilds, without waiting: the settled frame
        // draws the cached scene zoomed meanwhile.
        s.set_view_extent(zoomed).unwrap();
        assert!(draw(&mut s, &target, zoomed, Settled), "stale");
        assert_eq!(pixel(&gpu.read_rgba(&tex), 400, 200, 100), FILL);
        s.wait_for_scene();
        assert_eq!(s.scene_builds(), 2);
        assert!(!draw(&mut s, &target, zoomed, Settled));

        // Any project change rebuilds, even on a live frame, which shows the
        // old scene until the new one is ready.
        s.set_layer_visibility(&layer, false).unwrap();
        assert!(draw(&mut s, &target, zoomed, Live));
        assert_eq!(pixel(&gpu.read_rgba(&tex), 400, 200, 100), FILL);
        s.wait_for_scene();
        assert_eq!(s.scene_builds(), 3);
        assert!(!draw(&mut s, &target, zoomed, Live));
        let px = gpu.read_rgba(&tex);
        assert_eq!(pixel(&px, 400, 200, 100), PAPER, "the hidden layer is gone");
        s.undo().unwrap();
        assert!(draw(&mut s, &target, zoomed, Settled));
        s.wait_for_scene();
        assert_eq!(s.scene_builds(), 4, "undo rebuilds");
        assert_eq!(ready.load(std::sync::atomic::Ordering::Relaxed), 4);
    }

    #[test]
    fn canvas_reuses_the_scene_during_a_resize_and_rebuilds_once_it_settles() {
        let Some(gpu) = Offscreen::for_test(
            "canvas_reuses_the_scene_during_a_resize_and_rebuilds_once_it_settles",
        ) else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let (mut s, _) = square_session(dir.path());
        let view = s.view_extent();
        use FrameKind::{Live, Settled};
        let small = gpu.texture(400, 200);
        draw(&mut s, &gpu.target(&small), view, Settled);
        s.wait_for_scene();
        assert!(!draw(&mut s, &gpu.target(&small), view, Settled));
        assert_eq!(s.scene_builds(), 1);

        // The window grows a little wider each frame of a live resize.
        let mut last = None;
        for width in [440, 480, 520, 560, 600] {
            let tex = gpu.texture(width, 200);
            assert!(!draw(&mut s, &gpu.target(&tex), view, Live));
            last = Some(tex);
        }
        s.wait_for_scene();
        assert_eq!(s.scene_builds(), 1, "live resize frames reuse the scene");
        // At the same zoom the square stays centred, now at x = 300 of 600.
        let wide = last.unwrap();
        let px = gpu.read_rgba(&wide);
        assert_eq!(pixel(&px, 600, 300, 100), FILL, "the square, centred");
        assert_eq!(pixel(&px, 600, 150, 100), PAPER, "paper left of it");

        // The size settles: one rebuild for it, then reuse.
        let target = gpu.target(&wide);
        assert!(draw(&mut s, &target, view, Settled));
        s.wait_for_scene();
        assert!(!draw(&mut s, &target, view, Settled));
        assert_eq!(s.scene_builds(), 2, "the settled size rebuilds");
        let rebuilt = gpu.read_rgba(&wide);
        let differing = px
            .chunks_exact(4)
            .zip(rebuilt.chunks_exact(4))
            .filter(|(a, b)| a != b)
            .count();
        assert!(
            differing <= 600 * 200 / 100,
            "the rebuilt frame looks like the live one ({differing} pixels differ)"
        );
        assert!(!draw(&mut s, &target, view, Settled));
        assert_eq!(s.scene_builds(), 2);
    }

    #[test]
    fn canvas_without_data_draws_paper() {
        let Some(gpu) = Offscreen::for_test("canvas_without_data_draws_paper") else {
            return;
        };
        let mut s = Session::new("empty");
        let tex = gpu.texture(16, 16);
        let view = s.view_extent();
        unsafe { s.render_into_texture(&gpu.target(&tex), 1.0, view, FrameKind::Settled) }.unwrap();
        let px = gpu.read_rgba(&tex);
        assert!(px.chunks_exact(4).all(|p| p == PAPER));
    }

    /// `carto render --gpu`: the Metal path drawn offscreen gives the same
    /// picture as `render_png`, up to anti-aliasing.
    #[cfg(feature = "offscreen")]
    #[test]
    fn gpu_png_matches_the_cpu_png() {
        if Offscreen::for_test("gpu_png_matches_the_cpu_png").is_none() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (mut s, _) = square_session(dir.path());
        let (cpu_width, cpu) = decode_png(&s.render_png(160, 100).unwrap());
        let (gpu_width, gpu) = decode_png(&s.render_png_gpu(160, 100).unwrap());
        assert_eq!((cpu_width, gpu_width), (160, 160));
        assert_eq!(pixel(&gpu, 160, 80, 50), FILL, "the square in the centre");
        assert_eq!(pixel(&gpu, 160, 2, 2), PAPER, "paper in the corner");
        // The canvas anti-aliases with 4× MSAA, whose edge coverage comes in
        // quarters, the CPU raster analytically: edge pixels differ by up to
        // an eighth of the colours' difference, a wrong colour by far more.
        let differing = cpu
            .chunks_exact(4)
            .zip(gpu.chunks_exact(4))
            .filter(|(c, g)| c.iter().zip(g.iter()).any(|(a, b)| a.abs_diff(*b) > 40))
            .count();
        assert!(
            differing <= 160 * 100 / 50,
            "{differing} pixels differ from render_png"
        );
        assert!(matches!(
            s.render_png_gpu(0, 100),
            Err(SessionError::Render(RenderError::Surface(0, 100)))
        ));
    }

    /// Three places in Web Mercator's range.
    const PLACES: &str = r#"{"type":"FeatureCollection","features":[
      {"type":"Feature","properties":{"name":"A"},"geometry":{"type":"Point","coordinates":[-20,10]}},
      {"type":"Feature","properties":{"name":"B"},"geometry":{"type":"Point","coordinates":[0,0]}},
      {"type":"Feature","properties":{"name":"C"},"geometry":{"type":"Point","coordinates":[20,-10]}}
    ]}"#;

    /// The pin of the issue (#207): a dark body and a white dot.
    const PIN: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 16"><path d="M5 0a5 5 0 0 1 5 5c0 4-5 11-5 11S0 9 0 5a5 5 0 0 1 5-5z" fill="#333"/><circle cx="5" cy="5" r="2" fill="#fff"/></svg>"##;

    /// A session with `PLACES` imported, and `pin.svg` written next to it.
    fn places_session(dir: &Path) -> (Session, String, PathBuf) {
        let data = dir.join("places.geojson");
        std::fs::write(&data, PLACES).unwrap();
        let pin = dir.join("pin.svg");
        std::fs::write(&pin, PIN).unwrap();
        let mut s = Session::new("places");
        let id = s.import_vector(&data, None).unwrap().id;
        (s, id, pin)
    }

    /// Assets are imported under unique names, kept in memory until the
    /// first save, written by it, read back by `open_package`, and written
    /// at once into a session's package.
    #[test]
    fn published_package_location_is_atomic_and_distinct_from_cache_only_location() {
        let directory = tempfile::tempdir().unwrap();
        let published = directory.path().join("published.bcarto");
        let cache = directory.path().join("cache-only.bcarto");
        let replacement = directory.path().join("replacement.bcarto");
        let mut session = Session::new("Location");
        let before = session.project_json().unwrap();
        session
            .set_native_package_location(Some(published.clone()))
            .unwrap();
        session.set_tile_cache_directory(Some(cache.clone()));
        assert_eq!(session.package_dir(), Some(published.as_path()));
        assert_eq!(session.raster_package_dir(), Some(cache.as_path()));
        assert!(
            session
                .set_native_package_location(Some(PathBuf::from("relative.bcarto")))
                .is_err()
        );
        assert_eq!(session.package_dir(), Some(published.as_path()));
        assert_eq!(session.raster_package_dir(), Some(cache.as_path()));
        session
            .set_native_package_location(Some(replacement.clone()))
            .unwrap();
        assert_eq!(session.package_dir(), Some(replacement.as_path()));
        assert_eq!(session.raster_package_dir(), Some(replacement.as_path()));
        session.set_native_package_location(None).unwrap();
        assert!(session.package_dir().is_none());
        assert!(session.raster_package_dir().is_none());
        assert_eq!(session.project_json().unwrap(), before);
        assert!(!session.can_undo());
        assert!(!session.can_redo());
        assert!(!published.exists() && !cache.exists() && !replacement.exists());
    }

    #[test]
    fn assets_are_named_uniquely_and_saved_with_the_package() {
        let dir = tempfile::tempdir().unwrap();
        let pin = dir.path().join("pin.svg");
        std::fs::write(&pin, PIN).unwrap();
        let mut s = Session::new("assets");
        assert_eq!(s.import_asset(&pin).unwrap(), "pin.svg");
        assert_eq!(s.import_asset(&pin).unwrap(), "pin-2.svg");
        assert!(s.import_asset(&dir.path().join("missing.svg")).is_err());
        assert_eq!(
            s.list_assets(),
            [
                AssetInfo {
                    name: "pin-2.svg".into(),
                    bytes: PIN.len() as u64,
                    kind: "svg".into(),
                },
                AssetInfo {
                    name: "pin.svg".into(),
                    bytes: PIN.len() as u64,
                    kind: "svg".into(),
                },
            ]
        );

        let package = dir.path().join("Map.bcarto");
        s.save_package(&package).unwrap();
        let assets = package.join(carto_core::package::ASSETS_DIR);
        assert_eq!(
            std::fs::read(assets.join("pin-2.svg")).unwrap(),
            PIN.as_bytes()
        );

        let mut reopened = Session::open_package(&package).unwrap();
        assert_eq!(reopened.list_assets(), s.list_assets());
        assert_eq!(reopened.asset_data("pin.svg").unwrap(), PIN.as_bytes());
        // With a package, an import is written at once.
        assert_eq!(reopened.import_asset(&pin).unwrap(), "pin-3.svg");
        assert!(assets.join("pin-3.svg").is_file());
        // Save As writes every asset into the new package.
        let copy = dir.path().join("Copy.bcarto");
        reopened.save_package(&copy).unwrap();
        assert_eq!(Session::open_package(&copy).unwrap().list_assets().len(), 3);
        assert!(reopened.asset_data("nope.svg").is_err());
    }

    /// The acceptance case of #207: an imported pin drawn at every place,
    /// recoloured, as paths carrying the feature (named `<layer>.<fid>` in
    /// the Illustrator profile), and one warning for a missing asset
    /// however many rules use it.
    #[test]
    fn svg_markers_draw_the_package_asset() {
        if !spatial_available() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (mut s, id, pin) = places_session(dir.path());
        assert_eq!(s.import_asset(&pin).unwrap(), "pin.svg");
        let style = r##"{"rules":[{"name":"p","symbol":{"layers":[
            {"type":"svg_marker","asset":"pin.svg","size":14,"fill":"#e53935"}]}}]}"##;
        s.set_style_json(&id, style).unwrap();

        let options = SvgOptions {
            illustrator: true,
            ..SvgOptions::default()
        };
        let doc = s.render_svg(400, 200, None, &options).unwrap();
        assert!(
            s.last_render_warnings().is_empty(),
            "{:?}",
            s.last_render_warnings()
        );
        // Three pins of two paths each, all recoloured, each named after
        // its feature.
        assert_eq!(doc.svg.matches("id=\"places.").count(), 6, "{}", doc.svg);
        assert_eq!(
            doc.svg.matches("fill=\"#e53935\"").count(),
            6,
            "{}",
            doc.svg
        );

        let (width, px) = decode_png(&s.render_png(400, 200).unwrap());
        let vp = Viewport::fit(s.view_extent(), 400, 200);
        let [x, y] = vp.to_px(0.0, 0.0);
        // The pin's body, 2 pt above its centre.
        assert_eq!(
            pixel(&px, width as u32, x as u32, y as u32 - 2),
            rgb("#e53935")
        );

        let missing = r##"{"rules":[
            {"name":"a","symbol":{"layers":[{"type":"svg_marker","asset":"nope.svg","size":14}]}},
            {"name":"b","symbol":{"layers":[{"type":"svg_marker","asset":"nope.svg","size":9}]}}]}"##;
        s.set_style_json(&id, missing).unwrap();
        let doc = s.render_svg(400, 200, None, &options).unwrap();
        assert_eq!(
            s.last_render_warnings(),
            ["layer “places”: asset “nope.svg” is not in the package"]
        );
        assert!(!doc.svg.contains("id=\"places."), "nothing drawn");
    }

    /// The canvas draws SVG markers from the session's assets too, and
    /// picks up an asset imported after its first scene.
    #[cfg(feature = "offscreen")]
    #[test]
    fn the_canvas_draws_svg_markers() {
        if Offscreen::for_test("the_canvas_draws_svg_markers").is_none() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (mut s, id, pin) = places_session(dir.path());
        let style = r##"{"rules":[{"name":"p","symbol":{"layers":[
            {"type":"svg_marker","asset":"pin.svg","size":14,"fill":"#e53935"}]}}]}"##;
        s.set_style_json(&id, style).unwrap();
        s.render_png_gpu(400, 200).unwrap();
        assert_eq!(
            s.last_render_warnings(),
            ["layer “places”: asset “pin.svg” is not in the package"]
        );
        s.import_asset(&pin).unwrap();
        let (width, px) = decode_png(&s.render_png_gpu(400, 200).unwrap());
        assert!(
            s.last_render_warnings().is_empty(),
            "{:?}",
            s.last_render_warnings()
        );
        let vp = Viewport::fit(s.view_extent(), 400, 200);
        let [x, y] = vp.to_px(0.0, 0.0);
        assert_eq!(
            pixel(&px, width as u32, x as u32, y as u32 - 2),
            rgb("#e53935")
        );
    }

    #[test]
    fn svg_export_has_one_group_per_layer_and_feature_ids() {
        let dir = tempfile::tempdir().unwrap();
        let (s, layer) = square_session(dir.path());
        let doc = s
            .render_svg(160, 100, None, &SvgOptions::default())
            .unwrap();
        let svg = &doc.svg;
        assert!(svg.contains(&format!("<g id=\"layer-{layer}\" data-layer=\"square\">")));
        assert_eq!(svg.matches(" data-id=").count(), 1, "{svg}");
        assert!(doc.linked_images.is_empty());

        let xml = roxmltree::Document::parse(svg).expect("well-formed XML");
        let root = xml.root_element();
        assert_eq!(root.tag_name().name(), "svg");
        assert_eq!(root.attribute("viewBox"), Some("0 0 160 100"));
        let groups: Vec<_> = root.children().filter(|n| n.has_tag_name("g")).collect();
        assert_eq!(groups.len(), 1, "one top-level group per layer");
        let paths: Vec<_> = groups[0]
            .children()
            .filter(|n| n.has_tag_name("path"))
            .collect();
        assert_eq!(paths.len(), 1);
        assert_eq!(paths[0].attribute("fill"), Some("#cfd8dc"));

        let illustrator = SvgOptions {
            illustrator: true,
            unit: SvgUnit::Mm,
            ..Default::default()
        };
        let svg = s.render_svg(160, 100, None, &illustrator).unwrap().svg;
        roxmltree::Document::parse(&svg).expect("well-formed XML");
        assert!(
            svg.contains("<g id=\"square\" data-layer=\"square\">"),
            "{svg}"
        );
        assert!(
            svg.contains("width=\"56.444mm\" height=\"35.278mm\""),
            "{svg}"
        );

        let empty = Session::new("no data");
        assert!(matches!(
            empty.render_svg(160, 100, None, &SvgOptions::default()),
            Err(SessionError::NoDatabase)
        ));
    }

    /// #172: the app builds the scene under its engine lock and writes the
    /// SVG without it, so the job must need nothing of the session: it
    /// writes the scene as prepared after the session has changed and
    /// gone, the same bytes `export_svg` writes.
    #[test]
    fn svg_export_job_outlives_the_session() {
        let dir = tempfile::tempdir().unwrap();
        let (mut s, layer) = square_session(dir.path());
        let options = SvgExportOptions::default();
        let path = dir.path().join("map.svg");
        s.export_svg(&path, 160, 100, &options).unwrap();
        let direct = std::fs::read_to_string(&path).unwrap();

        let job = s.prepare_svg_export(160, 100, &options).unwrap();
        assert_eq!(job.size(), (160, 100));
        let red = r##"{"rules": [{"name": "red", "symbol": {"layers": [
            {"type": "fill", "color": "#ff0000"}]}}]}"##;
        assert!(s.set_style_json(&layer, red).unwrap());
        let restyled = s.render_svg(160, 100, None, &options.writer_options(&path));
        assert_ne!(restyled.unwrap().svg, direct, "the session moved on");
        drop(s);
        let mut steps = Vec::new();
        let written = job
            .run(&path, &mut |p| {
                steps.push((p.done_rows, p.total_rows));
                true
            })
            .unwrap();
        assert_eq!(steps, [(1, 2), (2, 2)], "the document, then the file");
        assert_eq!(written.svg, path);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), direct);
        assert_eq!(
            job.render(&options.writer_options(&path)).unwrap().svg,
            direct,
            "Copy as SVG's path"
        );
    }

    /// The road network and rules style of carto-render's `rules-3857`
    /// golden scene (#9): which rules draw depends on the scale.
    const STREETS: &str = r#"{"type":"FeatureCollection","features":[
      {"type":"Feature","properties":{"name":"A1","highway":"motorway"},"geometry":{"type":"LineString","coordinates":
        [[1,3],[14,8],[26,13],[39,19]]}},
      {"type":"Feature","properties":{"name":"High Street","highway":"primary"},"geometry":{"type":"LineString","coordinates":
        [[1,17],[15,14],[27,9],[39,6]]}},
      {"type":"Feature","properties":{"name":"Elm Street","highway":"residential"},"geometry":{"type":"LineString","coordinates":
        [[16,1],[18,11],[21,21]]}},
      {"type":"Feature","properties":{"name":"Oak Street","highway":"residential"},"geometry":{"type":"LineString","coordinates":
        [[31,1],[30,10],[33,21]]}}
    ]}"#;
    const RULES_STYLE: &str = r##"{"symbol_levels": true, "rules": [
      {"name": "streets", "filter": "highway <> 'motorway'", "max_scale": 2e7,
       "symbol": {"layers": [
         {"type": "stroke", "color": "#78909c", "width": 7},
         {"type": "stroke", "color": "#ffffff", "width": 5}]}},
      {"name": "primary overview", "filter": "highway = 'primary'", "min_scale": 2e7, "max_scale": 8e7,
       "symbol": {"layers": [
         {"type": "stroke", "color": "#78909c", "width": 1.5}]}},
      {"name": "motorway", "filter": "highway = 'motorway'",
       "symbol": {"layers": [
         {"type": "stroke", "color": "#bf360c", "width": 9},
         {"type": "stroke", "color": "#ffb74d", "width": 6}]}}]}"##;

    /// `extent` zoomed by `factor` about its centre: above 1 zooms in.
    fn zoomed(extent: Bbox, factor: f64) -> Bbox {
        let [cx, cy] = extent.center();
        let (hw, hh) = (
            extent.width() / factor / 2.0,
            extent.height() / factor / 2.0,
        );
        Bbox::new(cx - hw, cy - hh, cx + hw, cy + hh)
    }

    /// An export of another extent (#165) draws exactly what `carto render
    /// --extent` draws, which sets the view on an unsaved session, at each
    /// of the `rules-3857` scene's three zooms; and it moves neither the
    /// view nor the undo history.
    #[test]
    fn exporting_an_extent_leaves_the_view_and_history_alone() {
        if !spatial_available() {
            return;
        }
        const W: u32 = 320;
        const H: u32 = 200;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("streets.geojson");
        std::fs::write(&path, STREETS).unwrap();
        let mut s = Session::new("rules");
        let layer = s.import_vector(&path, None).unwrap().id;
        s.set_style_json(&layer, RULES_STYLE).unwrap();
        let region = s
            .data_extent()
            .unwrap()
            .expect("the streets have an extent");
        // Away from every export extent, so that "the view" is not one.
        s.set_view_extent(zoomed(region, 2.0)).unwrap();
        let view = s.view_extent();
        let undo = s.history.undo_label().map(str::to_string);
        let mut scenes: Vec<DisplayList> = Vec::new();
        for extent in [zoomed(region, 0.25), region, zoomed(region, 4.0)] {
            let redo = s.history.redo_label().map(str::to_string);
            let dl = s.export_scene(W, H, Some(extent)).unwrap();
            assert_eq!(s.view_extent(), view);
            assert_eq!(s.history.undo_label().map(str::to_string), undo);
            assert_eq!(s.history.redo_label().map(str::to_string), redo);

            // `carto render --extent`: the view set on the session, then
            // rendered (and here undone again).
            s.set_view_extent(extent).unwrap();
            let raster = RasterExportOptions {
                size: ExportSize::Pixels {
                    width: W,
                    height: H,
                    dpi: 72.0,
                },
                ..RasterExportOptions::default()
            };
            let rendered = s.prepare_raster_export(&raster).unwrap();
            s.undo().unwrap();
            assert_eq!(dl, rendered.dl, "{extent:?}");
            scenes.push(dl);

            let svg = |s: &Session, extent| s.render_svg(W, H, extent, &SvgOptions::default());
            let with_extent = svg(&s, Some(extent)).unwrap().svg;
            assert_ne!(with_extent, svg(&s, None).unwrap().svg, "not the view");
            let file = dir.path().join("extent.svg");
            let options = SvgExportOptions {
                extent: Some(extent),
                ..SvgExportOptions::default()
            };
            s.export_svg(&file, W, H, &options).unwrap();
            assert_eq!(std::fs::read_to_string(&file).unwrap(), with_extent);
            assert_eq!(s.view_extent(), view);
            assert_eq!(s.history.undo_label().map(str::to_string), undo);
        }
        // The three zooms draw different rules, so they are three scenes.
        assert_ne!(scenes[0].root, scenes[1].root);
        assert_ne!(scenes[1].root, scenes[2].root);
    }

    /// A custom extent narrower than the page is widened to the page's
    /// aspect around its centre, never cropped (#165).
    #[test]
    fn an_export_extent_is_widened_to_the_page() {
        let dir = tempfile::tempdir().unwrap();
        let (s, _) = square_session(dir.path());
        // 1 : 2 in map units onto a 16 : 10 page.
        let narrow = Bbox::new(-500_000.0, -1_000_000.0, 0.0, 0.0);
        let dl = s.export_scene(160, 100, Some(narrow)).unwrap();
        let widened = s.export_scene(160, 100, Some(fit_extent(narrow, 160.0, 100.0)));
        assert_eq!(dl, widened.unwrap());
        let fitted = fit_extent(narrow, 160.0, 100.0);
        assert_eq!((fitted.min_y, fitted.max_y), (narrow.min_y, narrow.max_y));
        assert!(fitted.min_x < narrow.min_x && fitted.max_x > narrow.max_x);
        assert_eq!(fitted.center(), narrow.center());
    }

    /// `data_extent` is the view `zoom_to_all` sets, and `None` without data.
    #[test]
    fn data_extent_is_the_zoom_to_all_view() {
        let dir = tempfile::tempdir().unwrap();
        let (mut s, _) = square_session(dir.path());
        let all = s.data_extent().unwrap().expect("the square has an extent");
        s.set_view_extent(Bbox::new(0.0, 0.0, 1.0, 1.0)).unwrap();
        assert!(s.zoom_to_all().unwrap());
        assert_eq!(s.view_extent(), all);
        assert_eq!(Session::new("empty").data_extent().unwrap(), None);
    }

    #[test]
    fn point_only_data_fits_a_finite_view_and_preserves_zoom_undo() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("point.geojson");
        std::fs::write(
            &path,
            r#"{"type":"FeatureCollection","features":[{"type":"Feature",
              "properties":{},"geometry":{"type":"Point","coordinates":[1,2]}}]}"#,
        )
        .unwrap();
        let mut session = Session::new("Point");
        let layer = session.import_vector(&path, None).unwrap().id;
        let before = Bbox::new(-500.0, -300.0, 500.0, 300.0);
        session.set_view_extent(before).unwrap();
        let point = session.features_extent(&layer, &[0]).unwrap().unwrap();
        let expected = Bbox::new(
            point.min_x - 500.0,
            point.min_y - 300.0,
            point.min_x + 500.0,
            point.min_y + 300.0,
        );
        assert_eq!(session.data_extent().unwrap(), Some(expected));
        assert!(session.zoom_to_all().unwrap());
        assert_eq!(session.view_extent(), expected);
        assert!(session.project_json().is_ok());
        assert!(session.undo().unwrap().is_some());
        assert_eq!(session.view_extent(), before);

        assert!(session.set_crs("EPSG:4326").unwrap());
        let geographic = session.view_extent();
        assert!(geographic.is_valid());
        assert!((geographic.center()[0] - 1.0).abs() < 1e-9);
        assert!((geographic.center()[1] - 2.0).abs() < 1e-9);
        assert!(geographic.width() <= 360.0 && geographic.height() <= 180.0);
        assert!(session.project_json().is_ok());
    }

    #[test]
    fn first_staged_vector_import_keeps_the_view_when_padding_would_overflow() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("finite-wide-polygon.geojson");
        std::fs::write(
            &path,
            r#"{"type":"FeatureCollection","features":[{"type":"Feature",
              "properties":{},"geometry":{"type":"Polygon","coordinates":[[
                [1.7e308,-5e307],[1.79e308,-5e307],[1.79e308,5e307],
                [1.7e308,5e307],[1.7e308,-5e307]
              ]]}}]}"#,
        )
        .unwrap();
        let mut session = Session::new("Finite staged vector import");
        session.set_crs("EPSG:4326").unwrap();
        let before = session.view_extent();
        let layer = session.import_vector(&path, None).unwrap().id;
        let bounds = session.features_extent(&layer, &[0]).unwrap().unwrap();
        assert!(bounds.is_valid());
        assert!(!bounds.padded(0.05).is_valid());
        assert_eq!(session.view_extent(), before);
        assert_eq!(session.list_layers().len(), 1);
        assert!(session.project_json().is_ok());
        assert!(session.undo().unwrap().is_some());
        assert!(session.list_layers().is_empty());
        assert_eq!(session.view_extent(), before);
        assert!(session.redo().unwrap().is_some());
        assert_eq!(session.list_layers().len(), 1);
        assert_eq!(session.view_extent(), before);
        assert!(session.project_json().is_ok());
    }

    #[test]
    fn first_raster_import_keeps_the_view_when_padding_would_overflow() {
        let mut session = Session::new("Finite import");
        let before = session.view_extent();
        let info = RasterInfo {
            driver: "GTiff".into(),
            width: 1,
            height: 1,
            bands: 1,
            band_type: Some("Byte".into()),
            geo_transform: Some([1.7e308, 9e306, 0.0, -5e307, 0.0, 1e308]),
            crs_wkt: None,
            alpha_band: None,
        };
        let bounds = info.extent_in(&session.crs()).unwrap();
        assert!(bounds.is_valid());
        assert!(!bounds.padded(0.05).is_valid());
        session
            .import_prepared_raster(
                PreparedRasterImport {
                    path: "prepared-local-raster.tif".into(),
                    info,
                },
                None,
            )
            .unwrap();
        assert_eq!(session.view_extent(), before);
        assert_eq!(session.list_layers().len(), 1);
        assert!(session.project_json().is_ok());
        assert!(session.undo().unwrap().is_some());
        assert!(session.list_layers().is_empty());
    }

    #[test]
    fn overflowing_data_dimensions_are_refused_without_changing_the_view_or_history() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wide-points.geojson");
        std::fs::write(
            &path,
            r#"{"type":"FeatureCollection","features":[
              {"type":"Feature","properties":{},"geometry":{"type":"Point","coordinates":[-1e308,0]}},
              {"type":"Feature","properties":{},"geometry":{"type":"Point","coordinates":[1e308,0]}}]}"#,
        )
        .unwrap();
        let mut session = Session::new("Overflowing bounds");
        session.set_crs("EPSG:4326").unwrap();
        session.import_vector(&path, None).unwrap();
        let project = session.project_json().unwrap();
        let revision = session.revision();
        let undo = session.undo_label().map(str::to_owned);
        assert!(session.data_extent().is_err());
        assert!(session.zoom_to_all().is_err());
        assert_eq!(session.project_json().unwrap(), project);
        assert_eq!(session.revision(), revision);
        assert_eq!(session.undo_label(), undo.as_deref());
    }

    #[test]
    fn export_svg_writes_the_view_to_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let (s, layer) = square_session(dir.path());
        let path = dir.path().join("world map.svg");
        let options = SvgExportOptions {
            illustrator: true,
            link_images: true,
            ..Default::default()
        };
        let written = s.export_svg(&path, 160, 100, &options).unwrap();
        assert_eq!(
            written,
            SvgExport {
                svg: path.clone(),
                images: vec![],
            },
            "the scene has no images to link"
        );
        let svg = std::fs::read_to_string(&path).unwrap();
        roxmltree::Document::parse(&svg).expect("well-formed XML");
        assert!(svg.contains("<g id=\"square\" data-layer=\"square\">"));
        assert_eq!(
            svg,
            s.render_svg(160, 100, None, &options.writer_options(&path))
                .unwrap()
                .svg,
            "the file is what render_svg writes"
        );
        assert!(!svg.contains(&layer), "Illustrator ids come from the name");
        let outlined = SvgExportOptions {
            outline_text: true,
            ..options
        };
        assert!(outlined.writer_options(&path).outline_text);
        assert!(!options.writer_options(&path).outline_text);

        let missing = dir.path().join("no such dir").join("map.svg");
        let err = s
            .export_svg(&missing, 160, 100, &SvgExportOptions::default())
            .unwrap_err();
        assert!(
            matches!(&err, SessionError::Write { path, .. } if *path == missing),
            "{err}"
        );
        assert!(err.to_string().starts_with("writing "), "{err}");
    }

    /// The writer's rule, which the app (`Engine.export_svg`) and the CLI
    /// reach through these methods: a page without area is refused as
    /// `render_png` refuses it, and so are more than six decimals, and
    /// nothing is written.
    #[test]
    fn svg_export_refuses_an_empty_page_and_too_many_decimals() {
        let dir = tempfile::tempdir().unwrap();
        let (s, _) = square_session(dir.path());
        let path = dir.path().join("map.svg");
        for (width, height) in [(0, 100), (160, 0)] {
            let surface = |r: Result<(), SessionError>| {
                matches!(r, Err(SessionError::Render(RenderError::Surface(w, h)))
                    if (w, h) == (width, height))
            };
            let (svg, export) = (SvgOptions::default(), SvgExportOptions::default());
            assert!(surface(s.render_png(width, height).map(drop)));
            assert!(surface(s.render_svg(width, height, None, &svg).map(drop)));
            assert!(surface(
                s.export_svg(&path, width, height, &export).map(drop)
            ));
        }
        let precise = |precision| SvgExportOptions {
            precision,
            ..Default::default()
        };
        let err = s.export_svg(&path, 160, 100, &precise(7)).unwrap_err();
        assert!(
            matches!(err, SessionError::Render(RenderError::SvgPrecision(7))),
            "{err}"
        );
        assert_eq!(err.to_string(), "SVG precision must be 0 to 6, got 7");
        assert!(!path.exists(), "nothing was written");
        s.export_svg(&path, 160, 100, &precise(6)).unwrap();
        assert!(path.exists());
    }

    /// The scene builder draws no images yet, so this exports a hand-built
    /// display list through the same options and file writer.
    #[test]
    fn linked_images_are_named_after_the_svg_and_written_next_to_it() {
        use carto_core::display_list::{Group, ImageItem, Item};

        let embed = SvgExportOptions::default();
        assert_eq!(
            embed.writer_options(Path::new("out/map.svg")).images,
            SvgImages::Embed
        );
        let link = SvgExportOptions {
            link_images: true,
            ..Default::default()
        };
        let prefix = |path: &str| match link.writer_options(Path::new(path)).images {
            SvgImages::Link { prefix } => prefix,
            SvgImages::Embed => panic!("embedded"),
        };
        assert_eq!(prefix("out/Europe 1914.svg"), "Europe 1914-image-");
        assert_eq!(prefix("/"), "map-image-", "no file name");

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Europe 1914.svg");
        let mut root = Group::named("relief");
        for _ in 0..2 {
            root.push(Item::Image(ImageItem {
                width: 1,
                height: 1,
                rgba: std::sync::Arc::new(vec![255, 0, 0, 255]).into(),
                dest: [0.0, 0.0, 4.0, 4.0],
            }));
        }
        let job = SvgExportJob {
            agent: None,
            dl: DisplayList {
                root,
                ..Default::default()
            },
            width: 4,
            height: 4,
            options: link,
        };
        let expected: Vec<PathBuf> = ["Europe 1914-image-1.png", "Europe 1914-image-2.png"]
            .iter()
            .map(|name| dir.path().join(name))
            .collect();

        // Cancelled after each step in turn: the document, either image,
        // the SVG. Nothing the run wrote is left.
        for cancel_at in 1..=4 {
            let mut seen = Vec::new();
            let err = job
                .run(&path, &mut |p| {
                    seen.push((p.done_rows, p.total_rows));
                    p.done_rows < cancel_at
                })
                .unwrap_err();
            assert!(matches!(err, SessionError::Cancelled), "{err}");
            let steps: Vec<_> = (1..=cancel_at).map(|d| (d, 4)).collect();
            assert_eq!(seen, steps);
            assert!(!path.exists(), "cancelled at {cancel_at}");
            assert!(
                expected.iter().all(|i| !i.exists()),
                "cancelled at {cancel_at}"
            );
        }

        let mut steps = 0;
        let written = job
            .run(&path, &mut |p| {
                steps = p.done_rows;
                true
            })
            .unwrap();
        assert_eq!(steps, 4, "the document, two images, the SVG");
        assert_eq!(written.images, expected);
        for image in &expected {
            let png = std::fs::read(image).unwrap();
            assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"), "{}", image.display());
        }
        let svg = std::fs::read_to_string(&written.svg).unwrap();
        assert!(
            svg.contains("xlink:href=\"Europe%201914-image-1.png\""),
            "{svg}"
        );
        assert!(
            svg.contains("xlink:href=\"Europe%201914-image-2.png\""),
            "{svg}"
        );
    }

    #[test]
    fn fit_extent_is_the_fit_the_canvas_draws() {
        let extent = Bbox::new(0.0, 0.0, 10.0, 10.0);
        assert_eq!(
            fit_extent(extent, 200.0, 100.0),
            Bbox::new(-5.0, 0.0, 15.0, 10.0)
        );
        assert_eq!(
            fit_extent(extent, 100.0, 200.0),
            Bbox::new(0.0, -5.0, 10.0, 15.0)
        );
        assert_eq!(
            fit_extent(extent, 400.0, 200.0),
            Viewport::fit(extent, 400, 200).extent
        );
        for (w, h) in [(0.0, 100.0), (100.0, 0.0), (f64::NAN, 1.0), (-1.0, 1.0)] {
            assert_eq!(fit_extent(extent, w, h), extent, "{w}×{h}");
        }
    }

    #[test]
    fn invalid_native_view_and_package_replacement_preserve_history_and_revision() {
        let mut session = Session::new("Finite native view");
        session
            .set_view_extent(Bbox::new(0.0, 0.0, 10.0, 10.0))
            .unwrap();
        let before = session.project_json().unwrap();
        let revision = session.revision();
        let undo = session.undo_label().map(str::to_owned);
        for invalid in [
            Bbox::new(-1e308, 0.0, 1e308, 1.0),
            Bbox::new(0.0, f64::NEG_INFINITY, 1.0, 1.0),
            Bbox::new(0.0, 0.0, f64::INFINITY, 1.0),
        ] {
            assert!(session.set_view_extent(invalid).is_err());
            assert_eq!(session.project_json().unwrap(), before);
            assert_eq!(session.revision(), revision);
            assert_eq!(session.undo_label(), undo.as_deref());
        }
        let mut invalid_package: serde_json::Value = serde_json::from_str(&before).unwrap();
        invalid_package["view"]["extent"] =
            serde_json::json!({"min_x":-1e308,"min_y":0.0,"max_x":1e308,"max_y":1.0});
        assert!(
            session
                .load_project_json(&invalid_package.to_string())
                .is_err()
        );
        assert_eq!(session.project_json().unwrap(), before);
        assert_eq!(session.revision(), revision);
        assert_eq!(session.undo_label(), undo.as_deref());
        let fit = session.invoke(InvokeRequest::new(
            "view.fitted_extent.get",
            serde_json::json!({
                "extent":{"min_x":0.0,"min_y":0.0,"max_x":1.0,"max_y":1e308},
                "width":2.0,"height":1.0,
            }),
        ));
        assert!(
            matches!(fit, Outcome::ValidationError { errors } if errors.iter().any(|e| e.path == "/width"))
        );
        assert_eq!(session.project_json().unwrap(), before);
        assert!(session.undo().unwrap().is_some());
    }

    /// A session with one table-backed polygon layer and no database, which
    /// is all the style API needs.
    fn session() -> (Session, String) {
        let mut project = Project::new("Styles");
        let layer = Layer::vector(
            "Countries",
            VectorSource::Table {
                table: "countries".into(),
                geometry_column: "geom".into(),
                crs: Crs::WGS84,
                derived: None,
            },
            VectorStyle::default_polygon(),
        );
        let id = layer.id.to_string();
        project.layers.push(layer);
        project.layers.push(Layer::group("Group", Vec::new()));
        let mut s = Session::new("Styles");
        s.load_project_json(&project.to_json().unwrap()).unwrap();
        (s, id)
    }

    const RED: Color = Color::rgb(255, 0, 0);

    #[test]
    fn style_json_round_trip_and_undo() {
        let (mut s, id) = session();
        let json = s.style_json(&id).unwrap();
        assert_eq!(
            VectorStyle::from_json(&json).unwrap(),
            VectorStyle::default_polygon()
        );
        assert!(!s.set_style_json(&id, &json).unwrap(), "same style: no-op");
        assert!(!s.can_undo());

        let red = json.replace("#cfd8dc", "#ff0000");
        assert!(s.set_style_json(&id, &red).unwrap());
        assert_eq!(s.simple_style(&id).unwrap().unwrap().fill, Some(RED));
        assert_eq!(s.undo().unwrap().as_deref(), Some("Change style"));
        assert_eq!(s.style_json(&id).unwrap(), json);
        s.redo().unwrap();
        assert_eq!(s.style_json(&id).unwrap(), red);
    }

    /// A table whose first feature is a point and the rest polygons gets a
    /// style that draws both (#170): the first feature's type alone gave it
    /// the point style, which draws nothing for a polygon.
    #[test]
    fn mixed_geometry_imports_draw_every_kind() {
        use carto_core::display_list::{Group, Item, PathItem};
        use carto_core::style::{Color, SymbolLayer};
        const MIXED: &str = r#"{"type": "FeatureCollection", "features": [
            {"type": "Feature", "properties": {"id": 1},
             "geometry": {"type": "Point", "coordinates": [5, 5]}},
            {"type": "Feature", "properties": {"id": 2},
             "geometry": {"type": "Polygon", "coordinates": [[[0, 0], [10, 0], [10, 10], [0, 10], [0, 0]]]}},
            {"type": "Feature", "properties": {"id": 3},
             "geometry": {"type": "MultiPolygon", "coordinates": [[[[20, 20], [30, 20], [30, 30], [20, 30], [20, 20]]]]}}]}"#;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("features.geojson");
        std::fs::write(&path, MIXED).unwrap();
        let mut s = Session::new("mixed");
        let id = s.import_vector(&path, None).unwrap().id;
        let schema = s.describe_layer(&id).unwrap();
        assert_eq!(schema.geometry_type.as_deref(), Some("POINT"), "first");

        let style = VectorStyle::from_json(&s.style_json(&id).unwrap()).unwrap();
        let names: Vec<_> = style.rules.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["polygons", "points"]);

        // Every feature is drawn: the polygons filled, the point marked,
        // and each by its own kind's rule only.
        let vp = Viewport::fit(s.view_extent(), 400, 400);
        let dl = build_scene(s.database().unwrap(), s.project(), &vp).unwrap();
        fn paths<'a>(g: &'a Group, out: &mut Vec<&'a PathItem>) {
            for item in &g.items {
                match item {
                    Item::Group(g) => paths(g, out),
                    Item::Path(p) => out.push(p),
                    _ => {}
                }
            }
        }
        let mut all = Vec::new();
        paths(&dl.root, &mut all);
        let land = VectorStyle::default_polygon().simple_style().unwrap();
        let marker = match &VectorStyle::default_point().rules[0].symbol.layers[0] {
            SymbolLayer::Marker(m) => *m.fill.constant().unwrap(),
            other => panic!("the point style is a marker: {other:?}"),
        };
        let mut drawn: Vec<(i64, Color)> = all
            .iter()
            .filter_map(|p| Some((p.feature?.feature_id, p.fill.as_ref()?.color)))
            .collect();
        drawn.sort_by_key(|(f, _)| *f);
        drawn.dedup();
        let fill = land.fill.unwrap();
        // The table's rowids, in the file's order.
        assert_eq!(drawn, [(0, marker), (1, fill), (2, fill)]);
    }

    /// Two named, populated squares, for the style inspector's tests (#161).
    const COUNTRIES: &str = r#"{"type": "FeatureCollection", "features": [
        {"type": "Feature", "properties": {"NAME": "A", "POP_EST": 10},
         "geometry": {"type": "Polygon", "coordinates": [[[0, 0], [10, 0], [10, 10], [0, 10], [0, 0]]]}},
        {"type": "Feature", "properties": {"NAME": "B", "POP_EST": 20},
         "geometry": {"type": "Polygon", "coordinates": [[[20, 20], [30, 20], [30, 30], [20, 30], [20, 20]]]}}]}"#;

    fn countries_session(dir: &Path) -> (Session, String) {
        let path = dir.join("countries.geojson");
        std::fs::write(&path, COUNTRIES).unwrap();
        let mut s = Session::new("inspector");
        let layer = s.import_vector(&path, None).unwrap();
        (s, layer.id)
    }

    #[test]
    fn describe_layer_lists_the_table_schema() {
        let dir = tempfile::tempdir().unwrap();
        let (mut s, id) = countries_session(dir.path());
        let schema = s.describe_layer(&id).unwrap();
        assert_eq!(schema.table, "countries");
        assert_eq!(schema.geometry_column, "geom");
        assert_eq!(schema.geometry_type.as_deref(), Some("POLYGON"));
        assert_eq!(schema.crs, "EPSG:4326");
        assert_eq!(schema.row_count, 2);
        let columns: Vec<_> = schema
            .columns
            .iter()
            .map(|c| (c.name.as_str(), c.data_type.as_str()))
            .collect();
        assert_eq!(
            columns,
            [
                ("NAME", "VARCHAR"),
                ("POP_EST", "INTEGER"),
                ("geom", "GEOMETRY('EPSG:4326')")
            ]
        );

        // Groups have no table; a project without a database has no data.
        let group = s.group_layers(std::slice::from_ref(&id), "G").unwrap();
        assert!(matches!(
            s.describe_layer(&group.id),
            Err(SessionError::NotVectorLayer(_))
        ));
        assert!(matches!(
            s.check_style_sql(&group.id, StyleSqlKind::Filter, "true"),
            Err(SessionError::NotVectorLayer(_))
        ));
        let mut bare = Session::new("bare");
        bare.load_project_json(&s.project_json().unwrap()).unwrap();
        assert!(matches!(
            bare.describe_layer(&id),
            Err(SessionError::NoDatabase)
        ));
        assert!(matches!(
            bare.check_style_sql(&id, StyleSqlKind::Color, "'#fff'"),
            Err(SessionError::NoDatabase)
        ));
    }

    /// The attribute table through the session: pages of a locked layer,
    /// filters checked against the table, and a zoom to chosen features
    /// that is one undo step and leaves the view when none is found (#202).
    #[test]
    fn attribute_table_reads_checks_and_zooms() {
        let dir = tempfile::tempdir().unwrap();
        let (mut s, id) = countries_session(dir.path());
        assert!(s.set_layer_locked(&id, true).unwrap(), "reads need no lock");
        let page = s
            .query_table(
                &id,
                &TableQuery {
                    sort: Some(SortSpec {
                        column: "POP_EST".into(),
                        descending: true,
                    }),
                    ..TableQuery::default()
                },
            )
            .unwrap();
        assert_eq!(page.total, 2);
        assert_eq!(page.columns.len(), 2, "no geometry column");
        assert_eq!(
            page.rows[0].cells,
            [CellValue::Text("B".into()), CellValue::Integer(20)]
        );
        let filtered = TableQuery {
            filter: Some("POP_EST < 15".into()),
            ..TableQuery::default()
        };
        assert_eq!(s.query_table(&id, &filtered).unwrap().total, 1);

        assert_eq!(s.check_table_filter(&id, "NAME = 'A'").unwrap(), None);
        let refusal = s.check_table_filter(&id, "POP > 1").unwrap().unwrap();
        assert!(refusal.starts_with("Binder Error"), "{refusal}");
        assert!(!refusal.contains('\n'), "{refusal}");
        let refusal = s
            .check_table_filter(&id, "true); DROP TABLE countries; SELECT (1")
            .unwrap()
            .unwrap();
        assert_eq!(refusal, "Multiple statements provided");
        assert_eq!(s.describe_layer(&id).unwrap().row_count, 2);

        // Feature 1 is the square at 20–30° E and N, in Web Mercator.
        let extent = s.features_extent(&id, &[1]).unwrap().unwrap();
        assert!((extent.min_x - 2_226_389.8).abs() < 1.0, "{extent:?}");
        assert!((extent.max_y - 3_503_549.8).abs() < 1.0, "{extent:?}");
        assert_eq!(s.features_extent(&id, &[7]).unwrap(), None);

        s.set_layer_locked(&id, false).unwrap();
        let before = s.view_extent();
        let undoable = s.can_undo();
        assert!(!s.zoom_to_features(&id, &[7]).unwrap());
        assert_eq!(s.view_extent(), before);
        assert_eq!(s.can_undo(), undoable, "no undo step");
        assert!(s.zoom_to_features(&id, &[1]).unwrap());
        assert_eq!(s.view_extent(), extent.padded(0.05));
        assert!(s.undo().unwrap().is_some());
        assert_eq!(s.view_extent(), before, "one undo step");

        // Groups have no table; a project without a database has no data.
        let group = s.group_layers(std::slice::from_ref(&id), "G").unwrap();
        assert!(matches!(
            s.query_table(&group.id, &TableQuery::default()),
            Err(SessionError::NotVectorLayer(_))
        ));
        assert!(matches!(
            s.zoom_to_features(&group.id, &[0]),
            Err(SessionError::NotVectorLayer(_))
        ));
        let mut bare = Session::new("bare");
        bare.load_project_json(&s.project_json().unwrap()).unwrap();
        assert!(matches!(
            bare.check_table_filter(&id, "true"),
            Err(SessionError::NoDatabase)
        ));
    }

    /// A point's extent has no size: the zoom keeps the view's size and
    /// centres it on the point.
    #[test]
    fn zoom_to_one_point_centres_the_view() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("points.geojson");
        std::fs::write(
            &path,
            r#"{"type":"FeatureCollection","features":[
              {"type":"Feature","properties":{"n":1},"geometry":{"type":"Point","coordinates":[0,0]}},
              {"type":"Feature","properties":{"n":2},"geometry":{"type":"Point","coordinates":[10,0]}}
            ]}"#,
        )
        .unwrap();
        let mut s = Session::new("points");
        let id = s.import_vector(&path, None).unwrap().id;
        s.set_view_extent(Bbox::new(-500.0, -300.0, 500.0, 300.0))
            .unwrap();
        assert!(s.zoom_to_features(&id, &[0]).unwrap());
        assert_eq!(s.view_extent(), Bbox::new(-500.0, -300.0, 500.0, 300.0));
        // Two points on the equator: as wide as they are apart, padded.
        assert!(s.zoom_to_features(&id, &[0, 1]).unwrap());
        let v = s.view_extent();
        assert!(v.width() > 1_113_194.0 && v.height() > 100_000.0, "{v:?}");
    }

    /// The acceptance case of #186: what `carto describe` reports for the
    /// Natural Earth fixtures in a reopened package, whether the layer was
    /// imported before the first save (the database copied into the
    /// package) or after (imported into the package's database): the
    /// geometry typed with its CRS, no made-up `OGC_FID`, integer columns
    /// as integers. Skipped without the fixtures (`make fixtures`).
    #[test]
    fn natural_earth_schemas_survive_a_reopened_package() {
        let fixtures =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../testdata/natural-earth");
        let file = |name: &str| fixtures.join(format!("{name}.geojson"));
        let before_save = ["ne_110m_admin_0_countries", "ne_110m_populated_places"];
        let after_save = ["ne_110m_rivers_lake_centerlines", "ne_110m_lakes"];
        let all = || before_save.iter().chain(&after_save);
        if all().any(|n| !file(n).exists()) || !spatial_available() {
            eprintln!(
                "skipped natural_earth_schemas_survive_a_reopened_package: run `make fixtures`"
            );
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("world.bcarto");
        let mut s = Session::new("world");
        let mut ids = Vec::new();
        for name in before_save {
            ids.push(s.import_vector(&file(name), None).unwrap().id);
        }
        s.save_package(&dir).unwrap();
        for name in after_save {
            ids.push(s.import_vector(&file(name), None).unwrap().id);
        }
        s.save_package(&dir).unwrap();
        drop(s);

        let s = Session::open_package(&dir).unwrap();
        for (name, id) in all().zip(&ids) {
            let schema = s.describe_layer(id).unwrap();
            assert_eq!(schema.table, *name);
            assert_eq!(schema.crs, "EPSG:4326", "{name}");
            let geom = schema.columns.last().unwrap();
            assert_eq!(
                (geom.name.as_str(), geom.data_type.as_str()),
                ("geom", "GEOMETRY('EPSG:4326')"),
                "{name}"
            );
            assert!(
                !schema.columns.iter().any(|c| c.name == "OGC_FID"),
                "{name}: {:?}",
                schema.columns[0]
            );
        }
        let type_of = |id: &str, column: &str| {
            s.describe_layer(id)
                .unwrap()
                .columns
                .into_iter()
                .find(|c| c.name == column)
                .unwrap_or_else(|| panic!("no {column}"))
                .data_type
        };
        let (countries, places, rivers, lakes) = (&ids[0], &ids[1], &ids[2], &ids[3]);
        assert_eq!(
            s.describe_layer(countries).unwrap().columns[0].name,
            "featurecla"
        );
        for (id, column, ty) in [
            (countries, "scalerank", "INTEGER"),
            (countries, "POP_RANK", "INTEGER"),
            (countries, "GDP_MD", "INTEGER"),
            // A Real in the source: one country's estimate has a fraction.
            (countries, "POP_EST", "DOUBLE"),
            (countries, "NAME", "VARCHAR"),
            (places, "POP_MAX", "INTEGER"),
            (places, "LATITUDE", "DOUBLE"),
            (rivers, "scalerank", "INTEGER"),
            (lakes, "scalerank", "INTEGER"),
        ] {
            assert_eq!(type_of(id, column), ty, "{column}");
        }
    }

    #[test]
    fn check_style_sql_reports_what_the_render_would_warn() {
        let dir = tempfile::tempdir().unwrap();
        let (mut s, id) = countries_session(dir.path());
        // Reprojected, as most maps are.
        s.set_crs("EPSG:8857").unwrap();
        let db = s.database().unwrap();
        let check = |kind, sql: &str| {
            let (result, statements) = db
                .statements_run_by(|| s.check_style_sql(&id, kind, sql))
                .unwrap();
            // Nothing runs: at most the prepared query (DuckDB logs what it
            // prepares) and the no-op that recovers the connection.
            assert!(
                statements
                    .iter()
                    .all(|q| q.starts_with("SELECT \"countries\".rowid") || q == "SELECT 1"),
                "{statements:?}"
            );
            assert_eq!(db.row_count("countries").unwrap(), 2, "{sql}");
            result.unwrap()
        };
        assert_eq!(check(StyleSqlKind::Filter, "POP_EST > 5"), None);
        assert_eq!(
            check(StyleSqlKind::Color, "color_ramp('viridis', POP_EST / 20)"),
            None
        );
        assert_eq!(
            check(
                StyleSqlKind::Number,
                "size_by_scale(1, scale_denominator, 1e7)"
            ),
            None
        );
        assert_eq!(check(StyleSqlKind::Text, "NAME || ' ' || POP_EST"), None);

        let unknown = check(StyleSqlKind::Color, "color_ramp('viridis', POP / 1e9)").unwrap();
        assert!(
            unknown.starts_with("Binder Error: Referenced column \"POP\" not found"),
            "{unknown}"
        );
        assert!(!unknown.contains('\n'), "{unknown}");
        let syntax = check(StyleSqlKind::Filter, "POP_EST >").unwrap();
        assert!(syntax.starts_with("Parser Error: syntax error"), "{syntax}");
        let smuggled = check(
            StyleSqlKind::Filter,
            "true) ; DROP TABLE countries; SELECT (1",
        );
        assert_eq!(smuggled.as_deref(), Some("Multiple statements provided"));

        // The render says the same of the same SQL.
        let style = r#"{"rules": [{"name": "r", "symbol": {"layers": [
            {"type": "fill", "color": {"sql": "color_ramp('viridis', POP / 1e9)"}}]}}]}"#;
        s.set_style_json(&id, style).unwrap();
        s.render_png(100, 100).unwrap();
        let warnings = s.last_render_warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].ends_with(&unknown), "{warnings:?}");

        assert!(style_sql_helpers().contains(&"color_ramp".to_string()));
        assert!(style_sql_helpers().contains(&"view_bbox".to_string()));
    }

    #[test]
    fn invalid_styles_are_rejected_without_an_undo_step() {
        let (mut s, id) = session();
        let SessionError::Validation(problems) =
            s.set_style_json(&id, r#"{"rules": 3}"#).unwrap_err()
        else {
            panic!("a native JSON edit has the shared style-document problems")
        };
        assert_eq!(problems[0].path, "/style/rules");
        assert_eq!(problems[0].code, "type");
        let negative = SimpleStyle {
            stroke_width: Some(-2.0),
            ..Default::default()
        };
        assert!(matches!(
            s.set_simple_style(&id, &negative),
            Err(SessionError::Validation(_))
        ));
        assert!(!s.can_undo());

        let group = s.list_layers()[1].id.clone();
        assert!(matches!(
            s.style_json(&group),
            Err(SessionError::NotVectorLayer(_))
        ));
        assert!(matches!(
            s.simple_style("not-a-uuid"),
            Err(SessionError::LayerNotFound(_))
        ));
    }

    #[test]
    fn simple_style_edits_are_undoable_and_saved() {
        let (mut s, id) = session();
        let database = Database::open_in_memory().unwrap();
        database
            .execute_batch("CREATE TABLE countries (geom GEOMETRY('EPSG:4326'))")
            .unwrap();
        s.db = Some(database);
        let before = s.simple_style(&id).unwrap().unwrap();
        let red = SimpleStyle {
            fill: Some(RED),
            ..Default::default()
        };
        assert!(s.set_simple_style(&id, &red).unwrap());
        assert!(!s.set_simple_style(&id, &red).unwrap(), "unchanged: no-op");
        let after = s.simple_style(&id).unwrap().unwrap();
        assert_eq!(after.fill, Some(RED));
        assert_eq!(after.stroke, before.stroke);

        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("Styles.bcarto");
        s.save_package(&dir).unwrap();
        let reopened = Session::open_package(&dir).unwrap();
        assert_eq!(reopened.simple_style(&id).unwrap(), Some(after));
        assert!(reopened.style_json(&id).unwrap().contains("\"#ff0000\""));

        s.undo().unwrap();
        assert_eq!(s.simple_style(&id).unwrap(), Some(before));
    }

    #[test]
    fn simple_label_edits_are_undoable_and_saved() {
        let (mut s, id) = session();
        let database = Database::open_in_memory().unwrap();
        database
            .execute_batch("CREATE TABLE countries (geom GEOMETRY('EPSG:4326'))")
            .unwrap();
        s.db = Some(database);
        let mut style: serde_json::Value =
            serde_json::from_str(&s.style_json(&id).unwrap()).unwrap();
        style["rules"][0]["symbol"]["layers"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({"type": "label", "text": "'Name'", "size": 9}));
        s.set_style_json(&id, &style.to_string()).unwrap();
        let before = s.simple_label(&id).unwrap().unwrap();
        let larger = SimpleLabel {
            size: Some(12.0),
            ..Default::default()
        };
        assert!(s.set_simple_label(&id, &larger).unwrap());
        assert!(
            !s.set_simple_label(&id, &larger).unwrap(),
            "unchanged: no-op"
        );
        let after = s.simple_label(&id).unwrap().unwrap();
        assert_eq!(after.size, Some(12.0));
        assert_eq!(after.color, before.color);

        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("Labels.bcarto");
        s.save_package(&dir).unwrap();
        let reopened = Session::open_package(&dir).unwrap();
        assert_eq!(reopened.simple_label(&id).unwrap(), Some(after));

        s.undo().unwrap();
        assert_eq!(s.simple_label(&id).unwrap(), Some(before));
    }

    // Map CRS

    fn spatial_available() -> bool {
        match Database::open_in_memory() {
            Ok(_) => true,
            Err(e) => {
                eprintln!("skipping: spatial extension unavailable ({e})");
                false
            }
        }
    }

    /// Two polygons in EPSG:4326 covering 0–40° E and 10–20° N, wider than
    /// tall so that swapped axes show.
    const STRIPS: &str = r#"{"type":"FeatureCollection","features":[
      {"type":"Feature","properties":{},"geometry":{"type":"Polygon","coordinates":[[[0,10],[15,10],[15,20],[0,20],[0,10]]]}},
      {"type":"Feature","properties":{},"geometry":{"type":"Polygon","coordinates":[[[25,10],[40,10],[40,15],[25,15],[25,10]]]}}
    ]}"#;

    /// A new Web Mercator session with `STRIPS` imported and zoomed to.
    fn session_with_strips() -> Session {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("strips.geojson");
        std::fs::write(&path, STRIPS).unwrap();
        let mut s = Session::new("t");
        s.import_vector(&path, None).unwrap();
        s
    }

    /// The data bounds behind a zoom-to-data view: `data_extent` pads every
    /// side by 5 % of the longer side.
    fn unpadded(view: Bbox) -> [f64; 4] {
        let pad = view.width().max(view.height()) / 1.1 * 0.05;
        [
            view.min_x + pad,
            view.min_y + pad,
            view.max_x - pad,
            view.max_y - pad,
        ]
    }

    fn assert_bounds(view: Bbox, expected: [f64; 4], tolerance: f64) {
        let got = unpadded(view);
        for (g, e) in got.iter().zip(expected) {
            assert!((g - e).abs() < tolerance, "{got:?} vs {expected:?}");
        }
    }

    /// One invalid geometry the clip to the map projection's domain cannot
    /// overlay (GEOS throws a `TopologyException` for a self-intersecting
    /// polygon) neither fails the import nor the render (#178): the
    /// feature is clipped once made valid and drawn, the rest as before,
    /// and a warning says how many were repaired.
    #[test]
    fn an_invalid_geometry_is_repaired_for_the_clip() {
        use carto_core::display_list::{Group, Item};
        use std::collections::BTreeSet;
        if !spatial_available() {
            return;
        }
        // A square safely inside Web Mercator's latitudes, which skips the
        // clip; a valid square and a bow tie that both reach past 85.05° N,
        // so are clipped.
        const SHAPES: &str = r#"{"type":"FeatureCollection","features":[
          {"type":"Feature","properties":{},"geometry":{"type":"Polygon","coordinates":[[[0,0],[10,0],[10,10],[0,10],[0,0]]]}},
          {"type":"Feature","properties":{},"geometry":{"type":"Polygon","coordinates":[[[20,80],[30,80],[30,89],[20,89],[20,80]]]}},
          {"type":"Feature","properties":{},"geometry":{"type":"Polygon","coordinates":[[[0,80],[10,89],[10,80],[0,89],[0,80]]]}}
        ]}"#;
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("shapes.geojson");
        std::fs::write(&path, SHAPES).unwrap();
        let mut s = Session::new("t");
        assert_eq!(s.crs(), "EPSG:3857");
        // The import zooms to the clipped data, through the same clip.
        s.import_vector(&path, None).unwrap();
        let top = s.view_extent().max_y;
        assert!(top > 1.5e7, "the clipped squares reach the top: {top}");

        fn features(g: &Group, out: &mut BTreeSet<i64>) {
            for item in &g.items {
                match item {
                    Item::Group(g) => features(g, out),
                    Item::Path(p) => out.extend(p.feature.map(|f| f.feature_id)),
                    _ => {}
                }
            }
        }
        let vp = Viewport::fit(s.view_extent(), 400, 400);
        let dl = build_scene(s.database().unwrap(), s.project(), &vp).unwrap();
        let mut drawn = BTreeSet::new();
        features(&dl.root, &mut drawn);
        assert_eq!(drawn.len(), 3, "every feature is drawn: {drawn:?}");
        assert_eq!(
            dl.warnings,
            [
                "layer “shapes”: repaired 1 feature(s) with invalid geometry to clip them to the \
              map projection"
            ]
        );
        // The PNG reports it too.
        s.render_png(200, 200).unwrap();
        assert_eq!(s.last_render_warnings(), dl.warnings);
    }

    #[test]
    fn set_crs_is_one_undo_step() {
        if !spatial_available() {
            return;
        }
        let mut s = Session::new("t");
        assert_eq!(s.crs(), "EPSG:3857");
        assert!(s.set_crs("EPSG:8857").unwrap());
        assert_eq!(s.crs(), "EPSG:8857");
        assert_eq!(s.undo().unwrap().as_deref(), Some("Change projection"));
        assert_eq!(s.crs(), "EPSG:3857");
        assert!(!s.can_undo());
        s.redo().unwrap();
        assert_eq!(s.crs(), "EPSG:8857");

        assert!(s.set_crs(" 4326 ").unwrap());
        assert_eq!(s.crs(), "EPSG:4326");
        assert!(s.set_crs("esri:54030").unwrap());
        assert_eq!(s.crs(), "ESRI:54030");
        assert!(s.database().is_none(), "checking a CRS keeps no database");
    }

    #[test]
    fn an_unchanged_crs_records_nothing() {
        let mut s = Session::new("t");
        let before = s.project_json().unwrap();
        for same in ["EPSG:3857", "3857", "epsg:3857", " EPSG: 3857 "] {
            assert!(!s.set_crs(same).unwrap(), "{same}");
        }
        assert_eq!(s.project_json().unwrap(), before);
        assert!(!s.can_undo());
    }

    #[test]
    fn invalid_crs_leaves_the_project_untouched() {
        let mut s = Session::new("t");
        let before = s.project_json().unwrap();
        // GDAL rejects these.
        for bad in [
            "EPSG:999999",
            "",
            "nonsense",
            "EPSG:5703",
            "ESRI::/etc/hosts",
            "etc/hosts",
        ] {
            assert!(
                matches!(
                    s.set_crs(bad),
                    Err(SessionError::Data(DataError::InvalidCrs { .. }))
                ),
                "{bad}"
            );
        }
        // GDAL accepts these and DuckDB's PROJ does not. The project has no
        // database yet, so without the DuckDB check they would be stored and
        // the first import would fail.
        if spatial_available() {
            for gdal_only in ["EPSGA:4326", "CRS:84", "osgb:BNG"] {
                let err = s.set_crs(gdal_only).unwrap_err();
                assert!(
                    matches!(err, SessionError::Data(DataError::InvalidCrs { .. })),
                    "{gdal_only}: {err:?}"
                );
                assert!(err.to_string().contains("DuckDB"), "{gdal_only}: {err}");
            }
        }
        assert_eq!(s.project_json().unwrap(), before);
        assert!(!s.can_undo());
    }

    /// Mercator to Equal Earth: the view is the data's extent computed in the
    /// new CRS, and one undo restores both the CRS and the Mercator view.
    /// Expected values are from PROJ's `cs2cs EPSG:4326 EPSG:8857`.
    #[test]
    fn set_crs_reprojects_the_view_and_undoes_with_it() {
        if !spatial_available() {
            return;
        }
        let mut s = session_with_strips();
        let mercator = s.view_extent();
        assert_bounds(
            mercator,
            [0.0, 1_118_889.975, 4_452_779.632, 2_273_030.927],
            1.0,
        );

        assert!(s.set_crs("EPSG:8857").unwrap());
        let equal_earth = s.view_extent();
        assert_bounds(
            equal_earth,
            [0.0, 1_281_605.510, 3_804_392.970, 2_543_374.082],
            1.0,
        );

        assert_eq!(s.undo().unwrap().as_deref(), Some("Change projection"));
        assert_eq!(s.crs(), "EPSG:3857");
        assert_eq!(s.view_extent(), mercator);
        s.redo().unwrap();
        assert_eq!(s.crs(), "EPSG:8857");
        assert_eq!(s.view_extent(), equal_earth);

        // The data's own CRS: degrees, x before y.
        assert!(s.set_crs("EPSG:4326").unwrap());
        assert_bounds(s.view_extent(), [0.0, 10.0, 40.0, 20.0], 1e-9);
    }

    /// The new extent is computed before anything changes. Here the target
    /// CRS passes both checks but DuckDB cannot transform the layer (its
    /// source CRS is a spelling only GDAL reads), so `set_crs` fails late,
    /// and the project and the history must be as they were.
    #[test]
    fn a_failed_reprojection_leaves_the_project_untouched() {
        if !spatial_available() {
            return;
        }
        let mut s = session_with_strips();
        let mut project: serde_json::Value =
            serde_json::from_str(&s.project_json().unwrap()).unwrap();
        project["layers"][0]["source"]["crs"] =
            serde_json::json!({"kind": "proj", "definition": "EPSGA:4326"});
        s.load_project_json(&project.to_string()).unwrap();
        let before = s.project_json().unwrap();
        assert!(!s.can_undo());

        let err = s.set_crs("EPSG:8857").unwrap_err();
        assert!(
            matches!(err, SessionError::Data(DataError::Db(_))),
            "{err:?}"
        );
        assert_eq!(s.project_json().unwrap(), before);
        assert!(!s.can_undo());
        assert_eq!(s.crs(), "EPSG:3857");

        // The connection is usable after the failed `set_crs`, so the render
        // below fails because DuckDB cannot reproject the layer, not because
        // a failure left the connection failing its next statement (#95).
        let db = s.database().unwrap();
        assert_eq!(db.row_count("strips").unwrap(), 2);

        // Not a style problem: rendering fails rather than warning, every
        // time.
        for _ in 0..2 {
            assert!(
                matches!(
                    s.render_png(40, 20),
                    Err(SessionError::Render(RenderError::Data(DataError::Db(_))))
                ),
                "a layer DuckDB cannot reproject fails the render"
            );
            assert_eq!(db.row_count("strips").unwrap(), 2);
        }
    }

    /// A statement that fails elsewhere on the connection must not change
    /// the next render: before #95 was fixed it left the connection failing
    /// its next statement in this binary, which used to be the render's
    /// styled query, so a ramp was drawn in default grey with a warning
    /// blaming its SQL (and cached so by the canvas).
    #[test]
    fn a_failed_statement_elsewhere_does_not_change_the_next_render() {
        if !spatial_available() {
            return;
        }
        let (mut s, id, _tmp) = pop_session();
        let ramp = fill_style(
            serde_json::json!({"sql": "color_ramp('viridis', pop / 20)"}),
            None,
        );
        s.set_style_json(&id, &ramp).unwrap();
        let expected = (rgb("#21908c"), rgb("#fde725"));

        // Through `Database`, which recovers after its own failures: the
        // next statement, whatever it is, succeeds.
        let db = s.database().unwrap();
        assert!(db.query_json("SELECT * FROM nope").is_err());
        assert_eq!(db.row_count("pop_squares").unwrap(), 2);
        assert!(db.query_json("SELECT * FROM nope").is_err());
        assert_eq!(centres(&s), expected);
        assert!(s.last_render_warnings().is_empty());

        // Through the raw connection, which does not recover: the failure no
        // longer reaches the next statement (#95), so the render, which runs
        // each styled query once, draws the ramp.
        let db = s.database().unwrap();
        assert!(db.conn().prepare("SELECT * FROM nope").is_err());
        assert_eq!(centres(&s), expected);
        assert!(s.last_render_warnings().is_empty());
    }

    // DuckDB's exception handling (#95). This test binary links Skia, whose
    // prebuilt `libskia-bindings.a` defines hidden copies of the typeinfo for
    // `std::exception` and a few subclasses; the linker took them over
    // libc++abi's, so DuckDB's `catch (std::exception &)` sites missed the
    // exceptions DuckDB throws. The vendored skia-bindings makes those copies
    // local (vendor/skia-bindings/PATCH.md). Without it every test
    // below fails (and a syntax error aborts the whole test binary).

    /// DuckDB's own message, not "Unhandled exception in
    /// ExecuteTaskInternal", for an error raised while a query runs, one
    /// from the spatial extension and a syntax error.
    #[test]
    fn duckdb_errors_keep_their_message() {
        if !spatial_available() {
            return;
        }
        let db = Database::open_in_memory().unwrap();
        let message = |sql: &str| match db.query_json(sql) {
            Ok(rows) => panic!("{sql} succeeded: {rows:?}"),
            Err(e) => e.to_string(),
        };
        let cast = message("SELECT CAST('abc' AS INTEGER)");
        assert!(
            cast.contains("Conversion Error: Could not convert string 'abc' to INT32"),
            "{cast}"
        );
        let projection =
            message("SELECT ST_Transform(ST_Point(0, 0), 'EPSG:4326', 'EPSGA:4326', true) AS g");
        assert!(
            projection.contains("Could not create projection: EPSG:4326 -> EPSGA:4326"),
            "{projection}"
        );
        // DuckDB's statement extraction catches only `std::exception &`, so
        // this one used to escape into Rust and abort the process.
        let syntax = message("SELECT FROM WHERE");
        assert!(syntax.contains("Parser Error"), "{syntax}");
    }

    /// A failed statement leaves no transaction open behind it, even on the
    /// raw connection, which does not [recover](Database::recover).
    #[test]
    fn a_failed_statement_does_not_fail_the_next_one() {
        if !spatial_available() {
            return;
        }
        let db = Database::open_in_memory().unwrap();
        let conn = db.conn();
        let answer = || conn.query_row("SELECT 42", [], |r| r.get::<_, i64>(0));
        assert!(conn.prepare("SELECT * FROM nope").is_err());
        assert_eq!(answer().unwrap(), 42);
        assert!(
            conn.query_row("SELECT CAST('abc' AS INTEGER)", [], |r| r.get::<_, i64>(0))
                .is_err()
        );
        assert_eq!(answer().unwrap(), 42);
    }

    /// Bound parameters inside spatial functions, and the empty-point cast
    /// that `Database::check_crs` avoids: DuckDB resolves both by catching
    /// exceptions while it binds.
    #[test]
    fn bound_parameters_work_inside_spatial_functions() {
        if !spatial_available() {
            return;
        }
        let db = Database::open_in_memory().unwrap();
        let mut point = db
            .conn()
            .prepare(
                "SELECT ST_AsText(ST_Transform(ST_Point(?, ?), 'EPSG:4326', 'EPSG:8857', true))",
            )
            .unwrap();
        let wkt: String = point.query_row([0.0, 0.0], |r| r.get(0)).unwrap();
        assert_eq!(wkt, "POINT (0 0)");
        let mut empty = db
            .conn()
            .prepare(
                "SELECT ST_IsEmpty(ST_Transform('POINT EMPTY'::GEOMETRY, 'EPSG:4326', ?, true))",
            )
            .unwrap();
        assert!(
            empty
                .query_row(["EPSG:8857"], |r| r.get::<_, bool>(0))
                .unwrap()
        );
    }

    /// DuckDB checks the body of a macro with untyped parameters by binding
    /// it and catching the "parameter not resolved" exception.
    #[test]
    fn macros_with_untyped_parameters_can_be_created() {
        if !spatial_available() {
            return;
        }
        let db = Database::open_in_memory().unwrap();
        db.execute_batch("CREATE TEMP MACRO plus_one(x) AS x + 1")
            .unwrap();
        assert_eq!(
            db.query_json("SELECT plus_one(41) AS v").unwrap(),
            [r#"{"v":42}"#]
        );
    }

    /// Style SQL that DuckDB rejects warns with the first line of DuckDB's
    /// own message, so the app and `carto render` can say what is wrong with
    /// it, on one line.
    #[test]
    fn style_sql_warnings_carry_duckdbs_message() {
        if !spatial_available() {
            return;
        }
        let (mut s, id, _tmp) = pop_session();
        for (bad, expected) in [
            (
                "color_ramp('viridis', no_such_column)",
                "Binder Error: Referenced column \"no_such_column\" not found",
            ),
            (
                "color_ramp('viridis', pop / )",
                "Parser Error: syntax error",
            ),
            (
                "CASE WHEN CAST(name AS INTEGER) > 0 THEN '#ff0000' END",
                "Conversion Error: Could not convert string",
            ),
            ("error('boom')", "Invalid Input Error: boom"),
            // Refused before it runs: the query must stay one statement.
            (
                "'#ff0000') AS VARCHAR) AS p0 FROM pop_squares; DROP TABLE pop_squares; \
                 SELECT CAST(('#ff0000'",
                "Multiple statements provided",
            ),
        ] {
            s.set_style_json(&id, &fill_style(serde_json::json!({"sql": bad}), None))
                .unwrap();
            s.render_png(W, H).unwrap();
            let warnings = s.last_render_warnings();
            assert_eq!(warnings.len(), 1, "{bad}: {warnings:?}");
            assert!(warnings[0].contains(expected), "{bad}: {}", warnings[0]);
            // One line: not DuckDB's `LINE 1:` with the compiled query and
            // the `^` under the error's position.
            assert!(!warnings[0].contains('\n'), "{bad}: {}", warnings[0]);
        }
        assert_eq!(s.database().unwrap().row_count("pop_squares").unwrap(), 2);
    }

    /// Style SQL written over several lines, here a `CASE` without `ELSE`
    /// that gives `NULL` for square A, is quoted on one line in the warning
    /// about the features it gave no usable value, for symbols and labels.
    #[test]
    fn multi_line_style_sql_warns_on_one_line() {
        if !spatial_available() {
            return;
        }
        let (mut s, id, _tmp) = pop_session();
        let case = |colour: &str| format!("CASE WHEN pop > 15\n     THEN '{colour}'\n END");
        let style = serde_json::json!({"rules": [{
            "name": "default",
            "symbol": {"layers": [
                {"type": "fill", "color": {"sql": case("#ff0000")}},
                {"type": "label", "text": {"sql": "name"}, "size": 10,
                 "color": {"sql": case("#000000")}}
            ]}
        }]});
        s.set_style_json(&id, &style.to_string()).unwrap();
        s.render_png(W, H).unwrap();
        let warnings = s.last_render_warnings();
        for (property, colour) in [("fill color", "#ff0000"), ("label color", "#000000")] {
            let expected = format!(
                "layer “pop_squares”: 1 of 2 features of rule “default” got no usable \
                 {property} from `CASE WHEN pop > 15 THEN '{colour}' END` (e.g. NULL) and \
                 use the default"
            );
            assert!(warnings.contains(&expected), "{expected}\n{warnings:?}");
        }
        for w in &warnings {
            assert!(!w.contains('\n'), "{w}");
        }
    }

    // Style SQL. These run in the test binary that links the whole engine,
    // where DuckDB's own exception handling used to be broken (#95), so they
    // also check that bad style SQL neither crashes the process nor breaks
    // the connection for the next query.

    /// Two squares with a `pop` property, A (10) west of B (20) of the
    /// meridian, each 18° wide and 20° tall.
    const POP_SQUARES: &str = r#"{"type":"FeatureCollection","features":[
      {"type":"Feature","properties":{"name":"A","pop":10},"geometry":{"type":"Polygon","coordinates":[[[-20,-10],[-2,-10],[-2,10],[-20,10],[-20,-10]]]}},
      {"type":"Feature","properties":{"name":"B","pop":20},"geometry":{"type":"Polygon","coordinates":[[[2,-10],[20,-10],[20,10],[2,10],[2,-10]]]}}
    ]}"#;

    /// A Web Mercator session with `POP_SQUARES`, the layer's id and the
    /// directory holding the GeoJSON.
    fn pop_session() -> (Session, String, tempfile::TempDir) {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("pop_squares.geojson");
        std::fs::write(&path, POP_SQUARES).unwrap();
        let mut s = Session::new("pop");
        let id = s.import_vector(&path, None).unwrap().id;
        (s, id, tmp)
    }

    #[test]
    fn svg_data_versions_notice_commands_undo_redo_and_imports() {
        let (mut s, id, tmp) = pop_session();
        let capture = |s: &Session| {
            s.snapshot_svg_export(160, 100, &SvgExportOptions::default())
                .unwrap()
                .data_version()
        };
        let rejected = |s: &Session, version| {
            // Even a failed scene preparation should report the data
            // change, rather than its incidental schema/binding error.
            let result = Err(SessionError::Other("stale column binding".into()));
            assert_eq!(
                s.complete_svg_export(version, &result)
                    .unwrap_err()
                    .to_string(),
                "Map data changed during export; try again"
            );
        };
        type Change = fn(&mut Session, &str) -> Result<(), SessionError>;
        let changes: [Change; 5] = [
            |s, id| s.add_column(id, "scratch", None, "1"),
            |s, id| s.set_column(id, "scratch", "2"),
            |s, id| s.drop_column(id, "scratch"),
            |s, _| s.undo().map(drop),
            |s, _| s.redo().map(drop),
        ];
        for change in changes {
            let version = capture(&s);
            change(&mut s, &id).unwrap();
            rejected(&s, version);
        }
        let version = capture(&s);
        s.import_vector(&tmp.path().join("pop_squares.geojson"), None)
            .unwrap();
        rejected(&s, version);
        rejected(&Session::new("replacement"), capture(&s));
    }

    /// A polygon style filling with `fill` (JSON: a colour string or a
    /// `{"sql": …}` object) under a thin constant stroke, with an optional
    /// rule filter.
    fn fill_style(fill: serde_json::Value, filter: Option<&str>) -> String {
        let mut rule = serde_json::json!({
            "name": "default",
            "symbol": {"layers": [
                {"type": "fill", "color": fill},
                {"type": "stroke", "color": "#455a64", "width": 0.6}
            ]}
        });
        if let Some(filter) = filter {
            rule["filter"] = filter.into();
        }
        serde_json::json!({"rules": [rule]}).to_string()
    }

    const W: u32 = 200;
    const H: u32 = 100;

    /// The centre pixels of squares A and B in a `W`×`H` render.
    fn centres(s: &Session) -> ([u8; 4], [u8; 4]) {
        let (width, px) = decode_png(&s.render_png(W, H).unwrap());
        assert_eq!(width, W as i32);
        let vp = Viewport::fit(s.view_extent(), W, H);
        // Longitude to Web Mercator x; both centres are on the equator.
        let probe = |lon: f64| {
            let [x, y] = vp.to_px(lon * 20_037_508.342_789_244 / 180.0, 0.0);
            pixel(&px, W, x as u32, y as u32)
        };
        (probe(-11.0), probe(11.0))
    }

    fn rgb(hex: &str) -> [u8; 4] {
        let c = Color::from_hex(hex).unwrap();
        [c.r, c.g, c.b, 255]
    }

    /// The fill used when a SQL colour gives nothing usable.
    const DEFAULT_SQL_FILL: [u8; 4] = [200, 200, 200, 255];

    /// The acceptance case of #8 on two features: a viridis ramp over `pop`.
    #[test]
    fn sql_fill_colours_each_feature_from_its_data() {
        if !spatial_available() {
            return;
        }
        let (mut s, id, _tmp) = pop_session();
        let style = fill_style(
            serde_json::json!({"sql": "color_ramp('viridis', pop / 20)"}),
            None,
        );
        assert!(s.set_style_json(&id, &style).unwrap());
        let (a, b) = centres(&s);
        assert_ne!(a, b, "the two features are coloured from their data");
        assert_ne!(a, FILL);
        assert_ne!(b, FILL);
        assert_eq!(a, rgb("#21908c"), "pop 10 is the middle of viridis");
        assert_eq!(b, rgb("#fde725"), "pop 20 is its end");
        assert!(s.last_render_warnings().is_empty());

        // The filter selects features: B alone.
        let style = fill_style(
            serde_json::json!({"sql": "color_ramp('viridis', pop / 20)"}),
            Some("pop > 15"),
        );
        s.set_style_json(&id, &style).unwrap();
        let (a, b) = centres(&s);
        assert_eq!((a, b), (PAPER, rgb("#fde725")));

        // Expressions can read the scale. The view is about 5 400 km across
        // 200 points (7 cm), about 1 : 76 000 000.
        let style = fill_style(
            serde_json::json!({"sql": "step(scale_denominator, '#0000ff', 5e7, '#ff0000')"}),
            None,
        );
        s.set_style_json(&id, &style).unwrap();
        assert_eq!(centres(&s).1, rgb("#ff0000"), "zoomed out beyond 1 : 5e7");
        let style = fill_style(
            serde_json::json!({"sql": "step(scale_denominator, '#0000ff', 1e8, '#ff0000')"}),
            None,
        );
        s.set_style_json(&id, &style).unwrap();
        assert_eq!(centres(&s).1, rgb("#0000ff"), "zoomed in beyond 1 : 1e8");
    }

    #[test]
    fn invalid_style_sql_warns_and_draws_defaults() {
        if !spatial_available() {
            return;
        }
        let (mut s, id, _tmp) = pop_session();
        // An unknown column, a syntax error (which DuckDB's parser would
        // otherwise throw straight through the C API, aborting the process),
        // and a type error, which fail while the query is prepared; then a
        // failed cast of the text 'A' and `error()`, which fail while it
        // runs, through the executor's error handling rather than the
        // prepare path.
        for bad in [
            "color_ramp('viridis', no_such_column)",
            "color_ramp('viridis', pop / )",
            "color_ramp('viridis', name)",
            "CASE WHEN CAST(name AS INTEGER) > 0 THEN '#ff0000' END",
            "error('boom')",
        ] {
            s.set_style_json(&id, &fill_style(serde_json::json!({"sql": bad}), None))
                .unwrap();
            let (a, b) = centres(&s);
            assert_eq!((a, b), (DEFAULT_SQL_FILL, DEFAULT_SQL_FILL), "{bad}");
            let warnings = s.last_render_warnings();
            assert_eq!(warnings.len(), 1, "{bad}: {warnings:?}");
            assert!(
                warnings[0].starts_with("layer “pop_squares”: the SQL of rule “default” failed"),
                "{}",
                warnings[0]
            );
        }

        // The connection is fine afterwards: a valid style draws the ramp.
        let good = fill_style(
            serde_json::json!({"sql": "color_ramp('viridis', pop / 20)"}),
            None,
        );
        s.set_style_json(&id, &good).unwrap();
        assert_eq!(centres(&s), (rgb("#21908c"), rgb("#fde725")));
        assert!(s.last_render_warnings().is_empty());

        // A filter that tries to run a second statement is an error: the rule
        // draws nothing, and the table is still there.
        let sneaky = fill_style(
            serde_json::json!("#ff0000"),
            Some("true) ; DROP TABLE pop_squares; SELECT (1"),
        );
        s.set_style_json(&id, &sneaky).unwrap();
        assert_eq!(centres(&s), (PAPER, PAPER));
        let warnings = s.last_render_warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("the filter of rule “default” failed"));
        assert_eq!(s.database().unwrap().row_count("pop_squares").unwrap(), 2);

        // A filter that fails while it runs draws nothing too.
        let failing = fill_style(
            serde_json::json!("#ff0000"),
            Some("CAST(name AS INTEGER) > 0"),
        );
        s.set_style_json(&id, &failing).unwrap();
        assert_eq!(centres(&s), (PAPER, PAPER));
        let warnings = s.last_render_warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("the filter of rule “default” failed"));
        s.set_style_json(&id, &good).unwrap();
        assert_eq!(centres(&s), (rgb("#21908c"), rgb("#fde725")));
        assert!(s.last_render_warnings().is_empty());

        // The SVG exports build the same scene and report its warnings too.
        let bad = fill_style(serde_json::json!({"sql": "nope("}), None);
        s.set_style_json(&id, &bad).unwrap();
        s.render_svg(W, H, None, &SvgOptions::default()).unwrap();
        assert_eq!(s.last_render_warnings().len(), 1);
        s.set_style_json(&id, &good).unwrap();
        s.render_svg(W, H, None, &SvgOptions::default()).unwrap();
        assert!(s.last_render_warnings().is_empty());
        s.set_style_json(&id, &bad).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let svg = dir.path().join("map.svg");
        s.export_svg(&svg, W, H, &SvgExportOptions::default())
            .unwrap();
        let warnings = s.last_render_warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("the SQL of rule “default” failed"));

        // The canvas path reports warnings too.
        if let Some(gpu) = Offscreen::for_test("invalid_style_sql_warns_and_draws_defaults") {
            s.set_style_json(&id, &good).unwrap();
            let tex = gpu.texture(W, H);
            let view = s.view_extent();
            settled_frame(&mut s, &gpu.target(&tex), 1.0, view);
            assert!(s.last_render_warnings().is_empty());
            let bad = fill_style(serde_json::json!({"sql": "nope("}), None);
            s.set_style_json(&id, &bad).unwrap();
            settled_frame(&mut s, &gpu.target(&tex), 1.0, view);
            assert_eq!(s.last_render_warnings().len(), 1);
        }
    }

    #[test]
    fn unusable_sql_values_draw_the_default_and_are_counted() {
        if !spatial_available() {
            return;
        }
        let (mut s, id, _tmp) = pop_session();
        // A gets NULL, B a colour; then A a malformed colour. A non-ASCII
        // character where `Color::from_hex` slices by byte must not panic
        // (which would poison the app's engine lock) but count like any other.
        for (sql, example) in [
            ("CASE WHEN pop > 15 THEN '#ff0000' END", "NULL"),
            ("CASE WHEN pop > 15 THEN '#ff0000' ELSE 'red' END", "“red”"),
            (
                "CASE WHEN pop > 15 THEN '#ff0000' ELSE '#' || 'éa' END",
                "“#éa”",
            ),
            (
                "CASE WHEN pop > 15 THEN '#ff0000' ELSE '#aéaaa' END",
                "“#aéaaa”",
            ),
        ] {
            s.set_style_json(&id, &fill_style(serde_json::json!({"sql": sql}), None))
                .unwrap();
            assert_eq!(centres(&s), (DEFAULT_SQL_FILL, rgb("#ff0000")), "{sql}");
            assert_eq!(
                s.last_render_warnings(),
                [format!(
                    "layer “pop_squares”: 1 of 2 features of rule “default” got no usable fill \
                     color from `{sql}` (e.g. {example}) and use the default"
                )]
            );
        }
    }

    #[test]
    fn a_scene_runs_one_query_per_visible_layer() {
        if !spatial_available() {
            return;
        }
        let (mut s, pop, tmp) = pop_session();
        let strips = tmp.path().join("strips.geojson");
        std::fs::write(&strips, STRIPS).unwrap();
        let strips = s.import_vector(&strips, None).unwrap().id;
        let style = fill_style(
            serde_json::json!({"sql": "color_ramp('magma', pop / 20)"}),
            Some("pop > 0"),
        );
        s.set_style_json(&pop, &style).unwrap();
        // Every statement DuckDB runs during a render, from its query log.
        let statements = |s: &Session| {
            let db = s.database().unwrap();
            let (png, statements) = db.statements_run_by(|| s.render_png(W, H)).unwrap();
            png.unwrap();
            assert!(s.last_render_warnings().is_empty());
            statements
        };
        let styled = |table: &str| format!("SELECT \"{table}\".rowid, ST_AsGeoJSON(");

        // The first render at this scale also makes each layer's copy
        // simplified for it (#11), once.
        let first = statements(&s);
        let creates = first.iter().filter(|q| q.contains("CREATE TABLE")).count();
        assert_eq!(creates, 2, "{first:#?}");
        let ran = statements(&s);
        assert_eq!(ran.len(), 2, "two visible layers: {ran:#?}");
        let pop_query = ran.iter().find(|q| q.starts_with(&styled("pop_squares")));
        assert!(
            pop_query.is_some_and(|q| q.contains("color_ramp('magma'")),
            "{ran:#?}"
        );
        assert!(
            ran.iter().any(|q| q.starts_with(&styled("strips"))),
            "{ran:#?}"
        );

        s.set_layer_visibility(&strips, false).unwrap();
        let ran = statements(&s);
        assert_eq!(ran.len(), 1, "one visible layer: {ran:#?}");
        assert!(ran[0].starts_with(&styled("pop_squares")), "{}", ran[0]);
    }

    /// `view_bbox` is in the layer's CRS, like `geom`, so
    /// `ST_Intersects(geom, view_bbox)` keeps what is in view on a
    /// reprojected layer (degrees here, the map in Web Mercator metres).
    #[test]
    fn view_bbox_filters_a_reprojected_layer() {
        if !spatial_available() {
            return;
        }
        let (mut s, id, _tmp) = pop_session();
        // A view of most of square B (2..20 E, 10 S..10 N) at the canvas's 2:1, A
        // outside it. In metres it does not contain B in degrees, so a view_bbox
        // in map units would keep nothing.
        let x = |lon: f64| lon * 20_037_508.342_789_244 / 180.0;
        s.set_view_extent(Bbox::new(x(5.0), -x(10.0), x(45.0), x(10.0)))
            .unwrap();
        let in_view = fill_style(
            serde_json::json!({"sql":
                "CASE WHEN ST_Intersects(geom, view_bbox) THEN '#ff0000' ELSE '#0000ff' END"}),
            Some("ST_Intersects(geom, view_bbox)"),
        );
        s.set_style_json(&id, &in_view).unwrap();
        let (width, px) = decode_png(&s.render_png(W, H).unwrap());
        assert_eq!(width, W as i32);
        let vp = Viewport::fit(s.view_extent(), W, H);
        let [bx, by] = vp.to_px(x(11.0), 0.0);
        assert_eq!(pixel(&px, W, bx as u32, by as u32), rgb("#ff0000"));
        assert!(s.last_render_warnings().is_empty());
    }

    /// Coordinates and feature ids of every path in `group`, in drawing
    /// order.
    fn path_coordinates_and_ids(group: &carto_core::display_list::Group) -> (usize, Vec<i64>) {
        use carto_core::display_list::{Item, PathCmd};
        let (mut coordinates, mut ids) = (0, Vec::new());
        for item in &group.items {
            match item {
                Item::Group(g) => {
                    let (n, more) = path_coordinates_and_ids(g);
                    coordinates += n;
                    ids.extend(more);
                }
                Item::Path(p) => {
                    coordinates += p
                        .path
                        .commands
                        .iter()
                        .filter(|c| !matches!(c, PathCmd::Close))
                        .count();
                    ids.extend(p.feature.map(|f| f.feature_id));
                }
                _ => {}
            }
        }
        (coordinates, ids)
    }

    /// The acceptance case of #11 on the 1:10 m countries, when the fixtures
    /// are there (`testdata/fetch.sh --10m`): at the world view the display
    /// list holds at least 80 % fewer coordinates than with `"generalize":
    /// false`, for the same features; zoomed in to 1 : 10 000 the raw
    /// geometry is read and no simplified copy is made.
    #[test]
    fn natural_earth_10m_world_view_is_generalized() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../testdata/natural-earth/ne_10m_admin_0_countries.geojson");
        if !path.exists() || !spatial_available() {
            eprintln!(
                "skipped natural_earth_10m_world_view_is_generalized: run `testdata/fetch.sh --10m`"
            );
            return;
        }
        let mut s = Session::new("world");
        s.set_crs("EPSG:8857").unwrap();
        let id = s.import_vector(&path, None).unwrap().id;
        s.zoom_to_all().unwrap();
        let derived = |s: &Session| -> Vec<String> {
            s.database()
                .unwrap()
                .query_json(
                    "SELECT table_name FROM duckdb_tables() \
                     WHERE table_name LIKE '%\\_\\_gen%' ESCAPE '\\' ORDER BY 1",
                )
                .unwrap()
        };
        const SIZE: (u32, u32) = (1600, 1000);
        let scene = |s: &Session, extent: Bbox| {
            let vp = Viewport::fit(extent, SIZE.0, SIZE.1);
            let dl = build_scene(s.database().unwrap(), s.project(), &vp).unwrap();
            let (n, ids) = path_coordinates_and_ids(&dl.root);
            let rgba = carto_render::render_rgba(&dl, SIZE.0, SIZE.1, Some(Color::WHITE)).unwrap();
            (n, ids, rgba)
        };
        let world = s.project().view.extent;
        // Zoomed in on Paris, 5 km across 1600 px, about 1 : 8 900: the raw
        // table.
        let rows = s
            .database()
            .unwrap()
            .query_json(
                "SELECT ST_X(p) AS x, ST_Y(p) AS y FROM (SELECT ST_Transform(ST_Point(2.35, \
                 48.86), 'EPSG:4326', 'EPSG:8857', true) AS p)",
            )
            .unwrap();
        let v: serde_json::Value = serde_json::from_str(&rows[0]).unwrap();
        let (x, y) = (v["x"].as_f64().unwrap(), v["y"].as_f64().unwrap());
        let paris = Bbox::new(x - 2_500.0, y - 1_500.0, x + 2_500.0, y + 1_500.0);
        let (n, _, _) = scene(&s, paris);
        assert!(n > 0, "Paris draws");
        assert!(derived(&s).is_empty(), "{:?}", derived(&s));

        let (generalized, generalized_ids, generalized_px) = scene(&s, world);
        assert_eq!(derived(&s).len(), 1, "{:?}", derived(&s));
        let mut style = s.style(&id).unwrap();
        style.generalize = false;
        s.set_style(&id, style).unwrap();
        let (raw, raw_ids, raw_px) = scene(&s, world);
        let score = carto_testkit::golden::dssim(&raw_px, &generalized_px, SIZE.0, SIZE.1);
        eprintln!(
            "1:10 m countries at the world view: {raw} coordinates raw, {generalized} \
             generalized, DSSIM {score:.5}"
        );
        assert!(
            generalized * 5 <= raw,
            "{generalized} coordinates generalized, {raw} raw"
        );
        assert_eq!(generalized_ids, raw_ids);
        // Indistinguishable by the golden tests' measure.
        assert!(score <= carto_testkit::golden::THRESHOLD, "DSSIM {score}");
    }

    /// The acceptance case of #8 on Natural Earth, when the fixtures are
    /// there (`make fixtures`): a viridis ramp over `POP_EST` gives the
    /// countries many distinct ramp colours.
    #[test]
    fn natural_earth_population_ramp() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../testdata/natural-earth/ne_110m_admin_0_countries.geojson");
        if !path.exists() || !spatial_available() {
            eprintln!("skipped natural_earth_population_ramp: run `make fixtures`");
            return;
        }
        let mut s = Session::new("world");
        let id = s.import_vector(&path, None).unwrap().id;
        let expr = "color_ramp('viridis', POP_EST / 1.4e9)";
        let style = fill_style(serde_json::json!({ "sql": expr }), None);
        s.set_style_json(&id, &style).unwrap();
        let (width, px) = decode_png(&s.render_png(800, 400).unwrap());
        assert_eq!(width, 800);
        assert!(s.last_render_warnings().is_empty());

        let ramp: std::collections::HashSet<[u8; 4]> = s
            .database()
            .unwrap()
            .query_json(&format!(
                "SELECT DISTINCT {expr} AS c FROM ne_110m_admin_0_countries"
            ))
            .unwrap()
            .iter()
            .map(|row| {
                let v: serde_json::Value = serde_json::from_str(row).unwrap();
                rgb(v["c"].as_str().unwrap())
            })
            .collect();
        let drawn: std::collections::HashSet<[u8; 4]> = px
            .chunks_exact(4)
            .map(|p| [p[0], p[1], p[2], p[3]])
            .filter(|p| ramp.contains(p))
            .collect();
        assert!(
            drawn.len() >= 10,
            "{} of {} ramp colours drawn",
            drawn.len(),
            ramp.len()
        );
        assert!(
            !px.chunks_exact(4)
                .any(|p| p == FILL || p == DEFAULT_SQL_FILL),
            "no country is drawn with a default fill"
        );
    }

    /// NTF (Paris) in degrees with a datum shift to WGS 84, as in #177.
    const NTF_TOWGS84: &str =
        "+proj=longlat +ellps=clrk80ign +pm=paris +towgs84=-168,-60,320 +no_defs +type=crs";

    /// The acceptance case of #177 on Natural Earth, when the fixtures and
    /// `ogr2ogr` are there (`make fixtures`; GDAL's tools come with the
    /// `gdal` the engine builds against): the countries written by `ogr2ogr
    /// -t_srs` on another datum than the map's, NAD27 and NTF (Paris) with
    /// `+towgs84`, render on Equal Earth and on Robinson centred on 150° E
    /// like the same data in WGS 84, in the same view. PROJ moves them by
    /// the datum shift on the way to the map, tens to hundreds of metres, a
    /// fraction of a pixel here, so only antialiasing may differ. Before,
    /// NAD27 failed on Robinson with a `TopologyException` (`ogr2ogr`'s
    /// shift folds Russia, and the clip ran GEOS's overlay on it) and NTF
    /// failed to import.
    ///
    /// `ogr2ogr` wraps the NTF longitudes into the Paris meridian's
    /// −180..180, which breaks the polygons that cross Greenwich's 177.66°
    /// E (Fiji, Russia, Antarctica) in the file itself, so the NTF case
    /// leaves them out, from the WGS 84 copy too. Its cut is then tested on
    /// Robinson, whose seam at 30° W crosses Greenland.
    #[test]
    fn natural_earth_on_another_datum_renders_like_wgs84() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../testdata/natural-earth/ne_110m_admin_0_countries.geojson");
        let ogr2ogr = std::process::Command::new("ogr2ogr")
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success());
        if !path.exists() || !ogr2ogr || !spatial_available() {
            eprintln!(
                "skipped natural_earth_on_another_datum_renders_like_wgs84: \
                 run `make fixtures`, and put GDAL's ogr2ogr on the PATH"
            );
            return;
        }
        const W: u32 = 800;
        const H: u32 = 400;
        let dir = tempfile::tempdir().unwrap();
        // The table under the same name in every copy, so that it gets the
        // same style.
        let copy = |datum: &str, crs: Option<&str>, filter: Option<&str>| {
            let folder = dir.path().join(datum);
            std::fs::create_dir(&folder).unwrap();
            let copy = folder.join("ne_110m_admin_0_countries.gpkg");
            let mut ogr2ogr = std::process::Command::new("ogr2ogr");
            if let Some(crs) = crs {
                ogr2ogr.args(["-t_srs", crs]);
            }
            if let Some(filter) = filter {
                ogr2ogr.args(["-where", filter]);
            }
            let status = ogr2ogr.arg(&copy).arg(&path).status().unwrap();
            assert!(status.success(), "ogr2ogr {datum}");
            copy
        };
        let wrapped = "NAME NOT IN ('Fiji', 'Russia', 'Antarctica')";
        let cases = [
            ("nad27", "EPSG:4267", None),
            ("ntf", NTF_TOWGS84, Some(wrapped)),
        ];
        for (datum, crs, filter) in cases {
            let wgs84 = copy(&format!("{datum}-wgs84"), None, filter);
            let shifted = copy(datum, Some(crs), filter);
            for target in ["EPSG:8857", "+proj=robin +lon_0=150"] {
                let mut expected = Session::new("wgs84");
                expected.import_vector(&wgs84, None).unwrap();
                expected.set_crs(target).unwrap();
                let view = expected.project.view.extent;
                let (_, expected) = decode_png(&expected.render_png(W, H).unwrap());
                let mut s = Session::new(datum);
                s.import_vector(&shifted, None).unwrap();
                s.set_crs(target).unwrap();
                s.set_view_extent(view).unwrap();
                let (_, px) = decode_png(&s.render_png(W, H).unwrap());
                assert!(s.last_render_warnings().is_empty(), "{datum} on {target}");
                // Pixels that differ by more than antialiasing does.
                let differing = expected
                    .chunks_exact(4)
                    .zip(px.chunks_exact(4))
                    .filter(|(a, b)| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > 64))
                    .count();
                assert!(
                    differing < 20,
                    "{datum} on {target}: {differing} pixels differ from WGS 84"
                );
            }
        }
    }

    // Scale ranges at the current view

    /// Every group id in a display list, at any depth.
    fn drawn_group_ids(list: &DisplayList) -> std::collections::HashSet<String> {
        fn walk(
            items: &[carto_core::display_list::Item],
            out: &mut std::collections::HashSet<String>,
        ) {
            for item in items {
                if let carto_core::display_list::Item::Group(g) = item {
                    out.extend(g.id.clone());
                    walk(&g.items, out);
                }
            }
        }
        let mut out = std::collections::HashSet::new();
        walk(&list.root.items, &mut out);
        out
    }

    /// `layers_hidden_by_scale` names exactly the layers the renderer leaves
    /// out at the view, for a projected and a geographic map, each with the
    /// layer or group whose range hides it.
    #[test]
    fn layers_hidden_by_scale_are_the_ones_the_scene_leaves_out() {
        let Ok(db) = Database::open_in_memory() else {
            eprintln!("skipped: spatial extension unavailable");
            return;
        };
        let (w, h) = (1000, 500);
        for (crs, extent) in [
            (
                Crs::WEB_MERCATOR,
                Bbox::new(0.0, 0.0, 1_000_000.0, 400_000.0),
            ),
            (Crs::WGS84, Bbox::new(0.0, 0.0, 10.0, 4.0)),
        ] {
            // The scale this view is drawn at, for the ranges below.
            let mut project = Project::new("Scale");
            project.crs = crs.clone();
            project.view.extent = extent;
            let scale = map_scale_denominator(&project, &Viewport::fit(extent, w, h));
            let ranged = |name: &str, min: Option<f64>, max: Option<f64>, children| {
                let mut g = Layer::group(name, children);
                (g.min_scale, g.max_scale) = (min, max);
                g
            };
            project.layers = vec![
                ranged("exact", Some(scale), Some(scale), Vec::new()),
                ranged("zoom out to see", Some(scale * 2.0), None, Vec::new()),
                ranged(
                    "zoom in to see",
                    None,
                    Some(scale / 2.0),
                    vec![ranged(
                        "inside",
                        None,
                        None,
                        vec![ranged("deeper", None, None, Vec::new())],
                    )],
                ),
                ranged(
                    "kept",
                    Some(scale / 2.0),
                    Some(scale * 2.0),
                    vec![ranged(
                        "own range",
                        Some(scale * 2.0),
                        None,
                        vec![ranged("both", None, Some(scale / 2.0), Vec::new())],
                    )],
                ),
            ];
            let mut s = Session::new("Scale");
            s.load_project_json(&project.to_json().unwrap()).unwrap();
            assert_eq!(s.view_scale_denominator(w, h), scale);

            let name = |id: &str| {
                s.list_layers()
                    .into_iter()
                    .find(|l| l.id == id)
                    .unwrap()
                    .name
            };
            let hidden: Vec<(String, String)> = s
                .layers_hidden_by_scale(w, h)
                .iter()
                .map(|l| (name(&l.id), name(&l.hidden_by)))
                .collect();
            let pairs = |v: &[(&str, &str)]| -> Vec<(String, String)> {
                v.iter()
                    .map(|(a, b)| (a.to_string(), b.to_string()))
                    .collect()
            };
            assert_eq!(
                hidden,
                pairs(&[
                    ("zoom out to see", "zoom out to see"),
                    ("zoom in to see", "zoom in to see"),
                    ("inside", "zoom in to see"),
                    ("deeper", "zoom in to see"),
                    ("own range", "own range"),
                    ("both", "both"),
                ]),
                "{crs:?}"
            );

            // The same layers are missing from the scene the renderer builds.
            let vp = Viewport::fit(s.view_extent(), w, h);
            let drawn = drawn_group_ids(&build_scene(&db, s.project(), &vp).unwrap());
            for l in s.list_layers() {
                let out = s.layers_hidden_by_scale(w, h).iter().any(|h| h.id == l.id);
                assert_eq!(!drawn.contains(&l.id), out, "{} in {crs:?}", l.name);
            }
        }
    }

    // The layer tree

    /// A session over `layers` (no database), and their ids by name.
    fn tree_session(layers: Vec<Layer>) -> (Session, std::collections::HashMap<String, String>) {
        let mut project = Project::new("Tree");
        project.layers = layers;
        let mut s = Session::new("Tree");
        s.load_project_json(&project.to_json().unwrap()).unwrap();
        let ids = s
            .list_layers()
            .into_iter()
            .map(|l| (l.name, l.id))
            .collect();
        (s, ids)
    }

    fn table_layer(name: &str) -> Layer {
        Layer::vector(
            name,
            VectorSource::Table {
                table: "t".into(),
                geometry_column: "geom".into(),
                crs: Crs::WGS84,
                derived: None,
            },
            VectorStyle::default_polygon(),
        )
    }

    /// `A G(B H(C D)) E`, as in the command tests.
    fn nested_session() -> (Session, std::collections::HashMap<String, String>) {
        tree_session(vec![
            table_layer("A"),
            Layer::group(
                "G",
                vec![
                    table_layer("B"),
                    Layer::group("H", vec![table_layer("C"), table_layer("D")]),
                ],
            ),
            table_layer("E"),
        ])
    }

    /// `list_layers` as text: each name with its parent's, in list order.
    fn listed(s: &Session) -> String {
        let layers = s.list_layers();
        let name_of = |id: &str| layers.iter().find(|l| l.id == id).unwrap().name.clone();
        layers
            .iter()
            .map(|l| match &l.parent_id {
                Some(p) => format!("{}<{}", l.name, name_of(p)),
                None => l.name.clone(),
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[test]
    fn layer_tree_edits_are_listed_and_undoable() {
        let (mut s, ids) = nested_session();
        let database = Database::open_in_memory().unwrap();
        database
            .execute_batch("CREATE TABLE t (geom GEOMETRY('EPSG:4326'))")
            .unwrap();
        s.db = Some(database);
        let original = "A G B<G H<G C<H D<H E";
        assert_eq!(listed(&s), original);
        let depths: Vec<u32> = s.list_layers().iter().map(|l| l.depth).collect();
        assert_eq!(depths, [0, 0, 1, 1, 2, 2, 0]);

        assert!(s.move_layer(&ids["E"], Some(&ids["H"]), 1).unwrap());
        assert_eq!(listed(&s), "A G B<G H<G C<H E<H D<H");
        let group = s.group_layers(&[&ids["D"], &ids["A"]], " Pair ").unwrap();
        assert_eq!(
            (group.name.as_str(), group.kind.as_str()),
            ("Pair", "group")
        );
        assert_eq!(group.parent_id, None);
        assert_eq!(listed(&s), "Pair A<Pair D<Pair G B<G H<G C<H E<H");
        s.ungroup_layer(&ids["G"]).unwrap();
        assert_eq!(listed(&s), "Pair A<Pair D<Pair B H C<H E<H");
        assert!(s.rename_layer(&ids["H"], "Hydro").unwrap());
        assert!(s.set_layer_opacity(&ids["H"], 0.4).unwrap());
        assert!(s.set_layer_blend(&ids["H"], "multiply").unwrap());
        assert!(s.set_layer_scale_range(&ids["H"], Some(1e5), None).unwrap());
        assert!(s.set_layer_locked(&ids["H"], true).unwrap());
        // A permission, not an edit: it works on the locked layer.
        assert!(s.set_layer_assistant_protected(&ids["H"], true).unwrap());
        assert!(!s.set_layer_assistant_protected(&ids["H"], true).unwrap());
        let hydro = s
            .layer_summary(Session::parse_id(&ids["H"]).unwrap())
            .unwrap();
        assert_eq!(hydro.name, "Hydro");
        assert_eq!(hydro.opacity, 0.4);
        assert_eq!(hydro.blend, "multiply");
        assert_eq!((hydro.min_scale, hydro.max_scale), (Some(1e5), None));
        assert!(hydro.locked);
        assert!(hydro.assistant_protected);

        // It all survives a save, and each step undoes on its own.
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("Tree.bcarto");
        s.save_package(&dir).unwrap();
        let reopened = Session::open_package(&dir).unwrap();
        assert_eq!(reopened.list_layers(), s.list_layers());
        let mut labels = Vec::new();
        while let Some(label) = s.undo().unwrap() {
            labels.push(label);
        }
        assert_eq!(
            labels,
            [
                "Protect layer from assistant",
                "Lock layer",
                "Change scale range",
                "Change blend mode",
                "Change opacity",
                "Rename layer",
                "Ungroup layers",
                "Group layers",
                "Move layer",
            ]
        );
        assert_eq!(listed(&s), original);
        while s.redo().unwrap().is_some() {}
        assert_eq!(reopened.list_layers(), s.list_layers());
    }

    #[test]
    fn unchanged_layer_edits_record_nothing() {
        let (mut s, ids) = nested_session();
        let before = s.project_json().unwrap();
        let c = &ids["C"];
        assert!(!s.move_layer(c, Some(&ids["H"]), 0).unwrap());
        // Past the end is the end, where D already is.
        assert!(!s.move_layer(&ids["D"], Some(&ids["H"]), 7).unwrap());
        assert!(!s.move_layer(&ids["E"], None, 2).unwrap());
        assert!(!s.rename_layer(c, "  C ").unwrap());
        assert!(!s.set_layer_opacity(c, 1.0).unwrap());
        assert!(!s.set_layer_blend(c, "Normal").unwrap());
        assert!(!s.set_layer_scale_range(c, None, None).unwrap());
        assert!(!s.set_layer_locked(c, false).unwrap());
        assert_eq!(s.project_json().unwrap(), before);
        assert!(!s.can_undo());
    }

    #[test]
    fn invalid_layer_edits_change_nothing() {
        let (mut s, ids) = nested_session();
        let before = s.project_json().unwrap();
        let (c, g, h) = (&ids["C"], &ids["G"], &ids["H"]);
        for opacity in [-0.1, 1.5, f32::NAN] {
            assert!(s.set_layer_opacity(c, opacity).is_err(), "{opacity}");
        }
        let err = s.set_layer_blend(c, "dissolve").unwrap_err();
        assert!(err.to_string().starts_with("unknown blend mode “dissolve”"));
        for (min, max) in [
            (Some(-1.0), None),
            (None, Some(0.0)),
            (Some(f64::INFINITY), None),
        ] {
            assert!(s.set_layer_scale_range(c, min, max).is_err());
        }
        let err = s
            .set_layer_scale_range(c, Some(5e6), Some(1e6))
            .unwrap_err();
        assert!(err.to_string().contains("is empty"), "{err}");
        assert!(s.rename_layer(c, "   ").is_err());
        assert!(s.group_layers(&[c], "").is_err());
        let empty: [&str; 0] = [];
        assert!(s.group_layers(&empty, "G2").is_err());
        let err = s.move_layer(g, Some(h), 0).unwrap_err();
        assert_eq!(
            err.to_string(),
            "cannot move group “G” into itself or a group inside it"
        );
        let err = s.move_layer(c, Some(&ids["A"]), 0).unwrap_err();
        assert_eq!(err.to_string(), "layer “A” is not a group");
        assert!(s.ungroup_layer(c).is_err());
        assert!(matches!(
            s.move_layer("nope", None, 0),
            Err(SessionError::LayerNotFound(_))
        ));
        assert!(matches!(
            s.move_layer(c, Some(&LayerId::new().to_string()), 0),
            Err(SessionError::LayerNotFound(_))
        ));
        assert!(matches!(
            s.set_layer_locked(&LayerId::new().to_string(), true),
            Err(SessionError::LayerNotFound(_))
        ));
        assert_eq!(s.project_json().unwrap(), before);
        assert!(!s.can_undo());
    }

    #[test]
    fn locked_layers_can_be_shown_hidden_and_unlocked_only() {
        let (mut s, ids) = nested_session();
        let (a, c, g, h) = (&ids["A"], &ids["C"], &ids["G"], &ids["H"]);
        assert!(s.set_layer_locked(c, true).unwrap());
        let locked = |r: Result<bool, SessionError>| match r {
            Err(SessionError::Locked(message)) => message,
            other => panic!("{other:?}"),
        };
        assert_eq!(locked(s.rename_layer(c, "X")), "layer “C” is locked");
        assert_eq!(
            locked(s.set_simple_style(
                c,
                &SimpleStyle {
                    fill: Some(RED),
                    ..Default::default()
                }
            )),
            "layer “C” is locked"
        );
        locked(s.move_layer(c, None, 0));
        locked(s.set_layer_opacity(c, 0.5));
        locked(s.set_layer_blend(c, "screen"));
        locked(s.set_layer_scale_range(c, Some(1.0), None));
        locked(s.group_layers(&[a, c], "N").map(|_| true));
        locked(s.remove_layer(c).map(|_| true));
        // The groups holding C would take it with them.
        locked(s.remove_layer(g).map(|_| true));
        locked(s.ungroup_layer(h).map(|_| true));
        s.set_layer_visibility(c, false).unwrap();
        assert_eq!(s.undo().unwrap().as_deref(), Some("Hide layer"));
        // Moving a group that holds a locked layer keeps it in the group.
        assert!(s.move_layer(g, None, 0).unwrap());
        s.undo().unwrap();
        assert!(s.set_layer_locked(c, false).unwrap());
        assert!(s.rename_layer(c, "X").unwrap());

        // A locked group locks what is in it, including as a destination.
        assert!(s.set_layer_locked(h, true).unwrap());
        assert_eq!(
            locked(s.set_layer_opacity(c, 0.5)),
            "layer “X” is in locked group “H”"
        );
        assert_eq!(locked(s.move_layer(a, Some(h), 0)), "layer “H” is locked");
        assert_eq!(
            locked(s.move_layer(c, None, 0)),
            "layer “X” is in locked group “H”"
        );
        assert!(s.move_layer(a, Some(g), 0).unwrap(), "G is not locked");
        assert_eq!(listed(&s), "G A<G B<G H<G X<H D<H E");
        assert!(s.set_layer_locked(h, false).unwrap());
        assert!(s.set_layer_opacity(c, 0.5).unwrap());
    }

    #[test]
    fn removing_several_layers_is_one_undo_step() {
        let (mut s, ids) = nested_session();
        let original = "A G B<G H<G C<H D<H E";
        let (a, b, c, e, g, h) = (
            &ids["A"], &ids["B"], &ids["C"], &ids["E"], &ids["G"], &ids["H"],
        );
        let before = s.project_json().unwrap();
        assert_eq!(s.remove_layers(&[a, c, e]).unwrap(), 3);
        assert_eq!(listed(&s), "G B<G H<G D<H");
        assert_eq!(s.undo().unwrap().as_deref(), Some("Remove 3 layers"));
        assert_eq!(listed(&s), original);
        assert_eq!(
            crate::revision::content_json(&s.project_json().unwrap()),
            crate::revision::content_json(&before),
            "restored as it was"
        );
        assert!(!s.can_undo());
        s.redo().unwrap();
        assert_eq!(listed(&s), "G B<G H<G D<H");
        s.undo().unwrap();

        // Layers inside a listed group go with it; repeats count once.
        assert_eq!(s.remove_layers(&[c, g, b, h, g]).unwrap(), 1);
        assert_eq!(listed(&s), "A E");
        assert_eq!(s.undo().unwrap().as_deref(), Some("Remove layer “G”"));
        assert_eq!(listed(&s), original);

        let empty: [&str; 0] = [];
        assert_eq!(s.remove_layers(&empty).unwrap(), 0);
        assert!(!s.can_undo());
    }

    /// A command whose `apply` always fails.
    #[derive(Debug)]
    struct Fails;

    impl carto_core::command::Command for Fails {
        fn label(&self) -> String {
            "Fail".into()
        }
        fn apply(&mut self, _: &mut Project) -> Result<(), carto_core::command::CommandError> {
            Err(carto_core::command::CommandError::Other("refused".into()))
        }
        fn revert(&mut self, _: &mut Project) -> Result<(), carto_core::command::CommandError> {
            Ok(())
        }
    }

    #[test]
    fn a_failed_import_leaves_no_transaction_open() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("square.geojson");
        std::fs::write(&path, SQUARE).unwrap();

        // The first import adds the layer and frames the view, then fails.
        let mut s = Session::new("t");
        let before = s.project_json().unwrap();
        s.import_failure = Some(Box::new(Fails));
        let error = s.import_vector(&path, None).unwrap_err();
        assert_eq!(error.to_string(), "refused");
        assert_eq!(s.project_json().unwrap(), before, "layer and view reverted");
        assert!(!s.can_undo());
        // The next edit is its own step, not part of the failed import.
        let extent = Bbox::new(0.0, 0.0, 10.0, 10.0);
        s.set_view_extent(extent).unwrap();
        assert_eq!(s.undo().unwrap().as_deref(), Some("Change view"));
        assert!(!s.can_undo());
        assert_eq!(
            crate::revision::content_json(&s.project_json().unwrap()),
            crate::revision::content_json(&before)
        );

        // A later import that fails leaves the earlier one its own step.
        let first = s.import_vector(&path, Some("First")).unwrap();
        let before = s.project_json().unwrap();
        s.import_failure = Some(Box::new(Fails));
        assert!(s.import_vector(&path, Some("Second")).is_err());
        assert_eq!(s.project_json().unwrap(), before);
        s.rename_layer(&first.id, "Renamed").unwrap();
        assert_eq!(s.undo().unwrap().as_deref(), Some("Rename layer"));
        assert_eq!(
            crate::revision::content_json(&s.project_json().unwrap()),
            crate::revision::content_json(&before)
        );
        assert_eq!(s.undo().unwrap().as_deref(), Some("Import “First”"));
        assert!(!s.can_undo());
    }

    #[test]
    fn removing_several_layers_refuses_all_for_one_locked_or_missing() {
        let (mut s, ids) = nested_session();
        let before = s.project_json().unwrap();
        let (a, c, g, h) = (&ids["A"], &ids["C"], &ids["G"], &ids["H"]);
        assert!(s.set_layer_locked(c, true).unwrap());
        let locked = |r: Result<usize, SessionError>| match r {
            Err(SessionError::Locked(message)) => message,
            other => panic!("{other:?}"),
        };
        assert_eq!(locked(s.remove_layers(&[a, c])), "layer “C” is locked");
        assert_eq!(locked(s.remove_layers(&[a, g])), "layer “C” is locked");
        assert!(s.set_layer_locked(c, false).unwrap());
        assert!(s.set_layer_locked(h, true).unwrap());
        assert_eq!(
            locked(s.remove_layers(&[a, c])),
            "layer “C” is in locked group “H”"
        );
        assert!(matches!(
            s.remove_layers(&[a.as_str(), "nope"]),
            Err(SessionError::LayerNotFound(_))
        ));
        for _ in 0..3 {
            s.undo().unwrap();
        }
        assert_eq!(
            crate::revision::content_json(&s.project_json().unwrap()),
            crate::revision::content_json(&before)
        );
        assert!(!s.can_undo());
    }

    /// `pop_session` with a second layer "top" over the same squares, A
    /// filled red below and B filled blue on top, and both layers' ids.
    fn stacked_session() -> (Session, String, String, tempfile::TempDir) {
        let (mut s, bottom, tmp) = pop_session();
        let top = s
            .import_vector(&tmp.path().join("pop_squares.geojson"), Some("top"))
            .unwrap()
            .id;
        let fill = |c| SimpleStyle {
            fill: Some(c),
            ..Default::default()
        };
        s.set_simple_style(&bottom, &fill(RED)).unwrap();
        s.set_simple_style(&top, &fill(Color::rgb(0, 0, 255)))
            .unwrap();
        (s, bottom, top, tmp)
    }

    /// Opacity and blend apply to the layer drawn as a whole, on the CPU and
    /// the canvas path alike.
    #[test]
    fn opacity_and_blend_composite_the_layer() {
        if !spatial_available() {
            return;
        }
        let (mut s, bottom, top, _tmp) = stacked_session();
        let blue = [0, 0, 255, 255];
        assert_eq!(centres(&s).1, blue, "blue on top of red");
        assert!(s.set_layer_blend(&top, "multiply").unwrap());
        assert_eq!(centres(&s).1, [0, 0, 0, 255], "red × blue");
        assert!(s.set_layer_blend(&top, "screen").unwrap());
        assert_eq!(centres(&s).1, [255, 0, 255, 255], "red ⊕ blue");
        s.undo().unwrap();
        s.undo().unwrap();
        assert!(s.set_layer_opacity(&top, 0.5).unwrap());
        let [r, g, b, a] = centres(&s).1;
        assert!(
            r.abs_diff(128) <= 2 && g == 0 && b.abs_diff(128) <= 2 && a == 255,
            "{r} {g} {b} {a}"
        );
        s.undo().unwrap();
        assert_eq!(centres(&s).1, blue);

        // A group's opacity applies to its children drawn together: at 50 %
        // the group shows blue (the top child covers the bottom one) over
        // paper, not blue over a half-visible red.
        let group = s.group_layers(&[&bottom, &top], "both").unwrap();
        assert!(s.set_layer_opacity(&group.id, 0.5).unwrap());
        let [r, g, b, _] = centres(&s).1;
        assert!(
            r.abs_diff(127) <= 1 && g.abs_diff(127) <= 1 && b == 255,
            "{r} {g} {b}"
        );

        if let Some(gpu) = Offscreen::for_test("opacity_and_blend_composite_the_layer") {
            let tex = gpu.texture(W, H);
            let view = s.view_extent();
            settled_frame(&mut s, &gpu.target(&tex), 1.0, view);
            let vp = Viewport::fit(view, W, H);
            let [x, y] = vp.to_px(11.0 * 20_037_508.342_789_244 / 180.0, 0.0);
            let [r, g, b, _] = pixel(&gpu.read_rgba(&tex), W, x as u32, y as u32);
            assert!(
                r.abs_diff(127) <= 2 && g.abs_diff(127) <= 2 && b == 255,
                "{r} {g} {b}"
            );
        }
    }

    #[test]
    fn scale_range_hides_a_layer_outside_it() {
        if !spatial_available() {
            return;
        }
        let (mut s, _bottom, top, _tmp) = stacked_session();
        // The view is about 1 : 76 000 000 at W points across.
        let blue = [0, 0, 255, 255];
        let red = [255, 0, 0, 255];
        assert!(s.set_layer_scale_range(&top, Some(1e7), Some(1e8)).unwrap());
        assert_eq!(centres(&s).1, blue, "in range");
        assert!(s.set_layer_scale_range(&top, None, Some(5e7)).unwrap());
        assert_eq!(centres(&s).1, red, "zoomed out beyond 1 : 5e7");
        assert!(s.set_layer_scale_range(&top, Some(1e8), None).unwrap());
        assert_eq!(centres(&s).1, red, "zoomed in beyond 1 : 1e8");
        s.undo().unwrap();
        s.undo().unwrap();
        assert_eq!(centres(&s).1, blue);
    }

    /// The acceptance case of #15 through the session: 20 imported layers
    /// reordered and nested; after every step the tree `list_layers` reports
    /// (what the sidebar and `carto layers` show) is the tree the scene draws.
    #[test]
    fn twenty_layers_stay_in_sync_with_the_scene() {
        if !spatial_available() {
            return;
        }
        let (mut s, first, tmp) = pop_session();
        let path = tmp.path().join("pop_squares.geojson");
        let mut ids = vec![first];
        for i in 1..20 {
            ids.push(s.import_vector(&path, Some(&format!("L{i}"))).unwrap().id);
        }
        let scene_tree = |s: &Session| {
            fn walk(g: &carto_core::display_list::Group, depth: u32, out: &mut Vec<(String, u32)>) {
                for item in &g.items {
                    if let carto_core::display_list::Item::Group(child) = item
                        && let Some(id) = &child.id
                    {
                        out.push((id.clone(), depth));
                        walk(child, depth + 1, out);
                    }
                }
            }
            let vp = Viewport::fit(s.view_extent(), W, H);
            let dl = build_scene(s.database().unwrap(), s.project(), &vp).unwrap();
            let mut out = Vec::new();
            walk(&dl.root, 0, &mut out);
            out
        };
        let listed_tree = |s: &Session| {
            s.list_layers()
                .into_iter()
                .map(|l| (l.id, l.depth))
                .collect::<Vec<_>>()
        };
        assert_eq!(scene_tree(&s), listed_tree(&s));
        let g1 = s.group_layers(&ids[2..6], "G1").unwrap().id;
        let g2 = s
            .group_layers(&[&ids[10], &ids[1], &ids[15]], "G2")
            .unwrap()
            .id;
        let g3 = s.group_layers(&[&ids[7], &g2], "G3").unwrap().id;
        assert_eq!(scene_tree(&s), listed_tree(&s));
        // L19, L16, … L1 to the top level, into G1 or into G3 in turn.
        for (i, id) in ids.iter().enumerate().rev().step_by(3) {
            let parent = [None, Some(g1.as_str()), Some(g3.as_str())][(i / 3) % 3];
            s.move_layer(id, parent, i % 4).unwrap();
            assert_eq!(scene_tree(&s), listed_tree(&s));
        }
        s.move_layer(&g3, Some(&g1), 0).unwrap();
        s.ungroup_layer(&g2).unwrap();
        s.move_layer(&ids[19], None, 0).unwrap();
        assert_eq!(scene_tree(&s), listed_tree(&s));
        let depth_of = |s: &Session, id: &str| {
            s.list_layers()
                .into_iter()
                .find(|l| l.id == id)
                .unwrap()
                .depth
        };
        assert_eq!(depth_of(&s, &g3), 1, "G1 › G3");
        assert_eq!(depth_of(&s, &ids[7]), 2, "G1 › G3 › L7");
        assert_eq!(depth_of(&s, &ids[15]), 2, "G1 › G3 › L15, out of G2");
        assert_eq!(s.list_layers().len(), 22, "20 layers, G1 and G3");

        // Undo every step, then redo them all: the scene follows.
        let end = listed_tree(&s);
        while s.can_undo() {
            s.undo().unwrap();
            assert_eq!(scene_tree(&s), listed_tree(&s));
        }
        assert_eq!(s.list_layers().len(), 0, "back before the imports");
        while s.can_redo() {
            s.redo().unwrap();
        }
        assert_eq!(listed_tree(&s), end);
        assert_eq!(scene_tree(&s), end);
    }

    // Labels (#20)

    use carto_core::display_list::TextItem;

    /// A style JSON: the layer's default symbol plus a label layer.
    fn with_label(base: VectorStyle, label: serde_json::Value) -> String {
        let mut style = serde_json::to_value(base).unwrap();
        style["rules"][0]["symbol"]["layers"]
            .as_array_mut()
            .unwrap()
            .push(label);
        style.to_string()
    }

    /// The placed labels of a `width`×`height` scene of the session's view,
    /// with the markers' boxes, and the scene's warnings.
    fn labels_of(
        s: &Session,
        width: u32,
        height: u32,
    ) -> (Vec<TextItem>, Vec<[f32; 4]>, Vec<String>) {
        use carto_core::display_list::{Group, Item};
        let vp = Viewport::fit(s.view_extent(), width, height);
        let dl = build_scene(s.database().unwrap(), s.project(), &vp).unwrap();
        let mut texts = Vec::new();
        let mut markers = Vec::new();
        fn walk(g: &Group, texts: &mut Vec<TextItem>, markers: &mut Vec<[f32; 4]>) {
            for item in &g.items {
                match item {
                    Item::Group(g) => walk(g, texts, markers),
                    Item::Text(t) => texts.push(t.clone()),
                    // Markers are the only curved paths in these scenes.
                    Item::Path(p)
                        if p.path.commands.iter().any(|c| {
                            matches!(c, carto_core::display_list::PathCmd::CubicTo(..))
                        }) =>
                    {
                        markers.extend(p.path.bounds());
                    }
                    _ => {}
                }
            }
        }
        walk(&dl.root, &mut texts, &mut markers);
        (texts, markers, dl.warnings)
    }

    /// Whether two convex quads share interior (separating axis test).
    fn quads_overlap(a: &[[f32; 2]; 4], b: &[[f32; 2]; 4]) -> bool {
        for quad in [a, b] {
            for i in 0..4 {
                let (p, q) = (quad[i], quad[(i + 1) % 4]);
                let axis = [p[1] - q[1], q[0] - p[0]];
                let project = |r: &[[f32; 2]; 4]| {
                    r.iter()
                        .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), v| {
                            let d = v[0] * axis[0] + v[1] * axis[1];
                            (lo.min(d), hi.max(d))
                        })
                };
                let ((a0, a1), (b0, b1)) = (project(a), project(b));
                if a1 <= b0 || b1 <= a0 {
                    return false;
                }
            }
        }
        true
    }

    fn quad_of(b: [f32; 4]) -> [[f32; 2]; 4] {
        [[b[0], b[1]], [b[2], b[1]], [b[2], b[3]], [b[0], b[3]]]
    }

    /// No glyph of one label overlaps a glyph of another or a marker, and
    /// every glyph is in the view.
    fn assert_no_overlaps(texts: &[TextItem], markers: &[[f32; 4]], width: u32, height: u32) {
        let glyphs: Vec<Vec<[[f32; 2]; 4]>> = texts.iter().map(carto_render::text_quads).collect();
        let bounds: Vec<[f32; 4]> = glyphs
            .iter()
            .map(|qs| {
                qs.iter().flatten().fold(
                    [
                        f32::INFINITY,
                        f32::INFINITY,
                        f32::NEG_INFINITY,
                        f32::NEG_INFINITY,
                    ],
                    |b, p| {
                        [
                            b[0].min(p[0]),
                            b[1].min(p[1]),
                            b[2].max(p[0]),
                            b[3].max(p[1]),
                        ]
                    },
                )
            })
            .collect();
        let apart = |a: &[f32; 4], b: &[f32; 4]| {
            a[2] <= b[0] || b[2] <= a[0] || a[3] <= b[1] || b[3] <= a[1]
        };
        for (i, t) in texts.iter().enumerate() {
            let b = bounds[i];
            assert!(
                b[0] >= -0.5
                    && b[1] >= -0.5
                    && b[2] <= width as f32 + 0.5
                    && b[3] <= height as f32 + 0.5,
                "“{}” leaves the view: {b:?}",
                t.text
            );
            for (j, u) in texts.iter().enumerate().skip(i + 1) {
                if apart(&b, &bounds[j]) {
                    continue;
                }
                for qa in &glyphs[i] {
                    for qb in &glyphs[j] {
                        assert!(!quads_overlap(qa, qb), "“{}” overlaps “{}”", t.text, u.text);
                    }
                }
            }
            for m in markers.iter().filter(|m| !apart(&b, m)) {
                for qa in &glyphs[i] {
                    assert!(
                        !quads_overlap(qa, &quad_of(*m)),
                        "“{}” covers a marker at {m:?}",
                        t.text
                    );
                }
            }
        }
    }

    /// A Web Mercator session with `layers` (name, GeoJSON) imported, their
    /// ids, viewing 10° × 5° around the origin.
    fn label_session(layers: &[(&str, &str)]) -> (Session, Vec<String>, tempfile::TempDir) {
        let tmp = tempfile::tempdir().unwrap();
        let mut s = Session::new("labels");
        let ids = layers
            .iter()
            .map(|(name, geojson)| {
                let path = tmp.path().join(format!("{name}.geojson"));
                std::fs::write(&path, geojson).unwrap();
                s.import_vector(&path, None).unwrap().id
            })
            .collect();
        let x = |deg: f64| deg * 20_037_508.342_789_244 / 180.0;
        s.set_view_extent(Bbox::new(x(-5.0), x(-2.5), x(5.0), x(2.5)))
            .unwrap();
        (s, ids, tmp)
    }

    const DOT: &str = r#"{"type":"FeatureCollection","features":[
      {"type":"Feature","properties":{"name":"Dot"},"geometry":{"type":"Point","coordinates":[0,0]}}]}"#;

    /// A road 0.3° north of the dot: about 12 points above it at 40 points
    /// per degree, through the label positions north of the dot.
    const ROAD: &str = r#"{"type":"FeatureCollection","features":[
      {"type":"Feature","properties":{"name":"Road"},"geometry":{"type":"LineString","coordinates":[[-5,0.3],[5,0.3]]}}]}"#;

    /// Labels keep off markers always and off the strokes of layers flagged
    /// as obstacles, but not off their own layer's.
    #[test]
    fn labels_avoid_obstacle_layers() {
        if !spatial_available() {
            return;
        }
        let (mut s, ids, _tmp) = label_session(&[("dot", DOT), ("road", ROAD)]);
        let label = serde_json::json!({"type": "label", "text": {"sql": "name"}, "size": 12});
        s.set_style_json(
            &ids[0],
            &with_label(VectorStyle::default_point(), label.clone()),
        )
        .unwrap();
        let (w, h) = (400, 200);
        let dot_label = |s: &Session| {
            let (texts, markers, warnings) = labels_of(s, w, h);
            assert!(warnings.is_empty(), "{warnings:?}");
            assert_no_overlaps(&texts, &markers, w, h);
            texts
                .into_iter()
                .find(|t| t.text == "Dot")
                .expect("labelled")
        };
        // The road is no obstacle: north-east, above the dot (y 100).
        let free = dot_label(&s);
        assert!(
            free.origin[1] < 100.0 && free.origin[0] > 200.0,
            "{:?}",
            free.origin
        );

        // As an obstacle it pushes the label south-east, below the dot.
        let mut road: serde_json::Value =
            serde_json::to_value(VectorStyle::default_line()).unwrap();
        road["obstacle"] = true.into();
        s.set_style_json(&ids[1], &road.to_string()).unwrap();
        let blocked = dot_label(&s);
        assert!(
            blocked.origin[1] > 100.0 && blocked.origin[0] > 200.0,
            "{:?}",
            blocked.origin
        );

        // The road's own label sits on the road all the same.
        let on_road = serde_json::json!({"type": "label", "text": {"sql": "name"}, "size": 12,
            "placement": {"type": "line"}});
        let mut labelled: serde_json::Value =
            serde_json::from_str(&with_label(VectorStyle::default_line(), on_road)).unwrap();
        labelled["obstacle"] = true.into();
        s.set_style_json(&ids[1], &labelled.to_string()).unwrap();
        let (texts, _, warnings) = labels_of(&s, w, h);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(texts.iter().any(|t| t.text == "Road" && t.path.is_some()));
    }

    /// A label keeps off a marker of any shape, by its drawn outline: a big
    /// square and a rotated star push the label out past their corners.
    #[test]
    fn labels_keep_off_shaped_markers() {
        use carto_core::display_list::{Group, Item};
        if !spatial_available() {
            return;
        }
        let (mut s, ids, _tmp) = label_session(&[("dot", DOT)]);
        let (w, h) = (400, 200);
        for marker in [
            serde_json::json!({"type": "marker", "shape": "square", "size": 30, "fill": "#e53935"}),
            serde_json::json!({"type": "marker", "shape": "star", "size": 30, "fill": "#e53935",
                               "rotation": {"sql": "length(name) * 10"}}),
        ] {
            let style = serde_json::json!({"rules": [{"name": "dot", "symbol": {"layers": [
                marker,
                {"type": "label", "text": {"sql": "name"}, "size": 12}]}}]});
            s.set_style_json(&ids[0], &style.to_string()).unwrap();
            let vp = Viewport::fit(s.view_extent(), w, h);
            let dl = build_scene(s.database().unwrap(), s.project(), &vp).unwrap();
            assert!(dl.warnings.is_empty(), "{:?}", dl.warnings);
            // The dot's marker is the scene's only path.
            fn walk(g: &Group, paths: &mut Vec<[f32; 4]>, texts: &mut Vec<TextItem>) {
                for item in &g.items {
                    match item {
                        Item::Group(g) => walk(g, paths, texts),
                        Item::Path(p) => paths.extend(p.path.bounds()),
                        Item::Text(t) => texts.push(t.clone()),
                        _ => {}
                    }
                }
            }
            let (mut paths, mut texts) = (Vec::new(), Vec::new());
            walk(&dl.root, &mut paths, &mut texts);
            assert_eq!(paths.len(), 1, "{style}");
            let b = paths[0];
            assert!(b[2] - b[0] > 20.0, "drawn at its size: {b:?}");
            assert_eq!(texts.len(), 1, "labelled: {style}");
            assert_no_overlaps(&texts, &paths, w, h);
        }
    }

    /// Labels belong to rules: a rule out of its scale range labels
    /// nothing, and every label layer of a symbol labels the feature.
    #[test]
    fn labels_follow_their_rules() {
        if !spatial_available() {
            return;
        }
        let (mut s, ids, _tmp) = label_session(&[("dot", DOT)]);
        // The view is about 1 : 140 000 000 at 400 points across.
        let style = serde_json::json!({"rules": [
            {"name": "near", "max_scale": 1e6, "symbol": {"layers": [
                {"type": "label", "text": "zoomed in"}]}},
            {"name": "far", "symbol": {"layers": [
                {"type": "marker", "shape": "circle", "size": 6, "fill": "#000000"},
                {"type": "label", "text": {"sql": "name"}, "size": 12},
                {"type": "label", "text": {"sql": "upper(name)"}, "size": 12}]}}]});
        s.set_style_json(&ids[0], &style.to_string()).unwrap();
        let (w, h) = (400, 200);
        let (texts, markers, warnings) = labels_of(&s, w, h);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_no_overlaps(&texts, &markers, w, h);
        let mut names: Vec<&str> = texts.iter().map(|t| t.text.as_str()).collect();
        names.sort();
        assert_eq!(names, ["DOT", "Dot"]);
    }

    /// Six places at one spot: the eight positions around it hold only some
    /// of them; leader lines fit the rest farther out.
    #[test]
    fn crowded_points_get_leader_lines() {
        if !spatial_available() {
            return;
        }
        let features: Vec<String> = (0..6)
            .map(|i| {
                format!(
                    r#"{{"type":"Feature","properties":{{"name":"Place {i}","pop":{i}}},
                    "geometry":{{"type":"Point","coordinates":[0,0]}}}}"#
                )
            })
            .collect();
        let crowd = format!(
            r#"{{"type":"FeatureCollection","features":[{}]}}"#,
            features.join(",")
        );
        let (mut s, ids, _tmp) = label_session(&[("crowd", &crowd)]);
        let style = |leader: Option<f64>| {
            let mut placement = serde_json::json!({"type": "point"});
            if let Some(l) = leader {
                placement["leader"] = l.into();
            }
            with_label(
                VectorStyle::default_point(),
                serde_json::json!({"type": "label", "text": {"sql": "name"}, "size": 12,
                    "priority": {"sql": "pop"}, "placement": placement}),
            )
        };
        let (w, h) = (400, 200);
        s.set_style_json(&ids[0], &style(None)).unwrap();
        let (texts, markers, warnings) = labels_of(&s, w, h);
        assert_no_overlaps(&texts, &markers, w, h);
        assert!(texts.len() < 6, "{} placed without leaders", texts.len());
        assert!(
            texts.iter().any(|t| t.text == "Place 5"),
            "the highest priority is placed"
        );
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("found no room"), "{}", warnings[0]);

        s.set_style_json(&ids[0], &style(Some(24.0))).unwrap();
        let (texts, markers, warnings) = labels_of(&s, w, h);
        assert_no_overlaps(&texts, &markers, w, h);
        assert_eq!(texts.len(), 6, "all placed with leaders: {warnings:?}");
        let vp = Viewport::fit(s.view_extent(), w, h);
        let dl = build_scene(s.database().unwrap(), s.project(), &vp).unwrap();
        use carto_core::display_list::Item;
        let Item::Group(labels) = dl.root.items.last().unwrap() else {
            panic!("a labels group");
        };
        // The layer's labels, in a group of their own.
        let [Item::Group(crowd)] = labels.items.as_slice() else {
            panic!("one group for the one layer: {:?}", labels.items);
        };
        assert_eq!(
            crowd.name.as_deref(),
            Some(s.project().layers[0].name.as_str())
        );
        let leaders: Vec<_> = crowd
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Path(p) => p.stroke.as_ref(),
                _ => None,
            })
            .collect();
        assert!(!leaders.is_empty(), "some labels hang off leader lines");
        // In the text's colour (black by default), 0.75 pt wide.
        assert!(
            leaders
                .iter()
                .all(|s| s.paint.color == carto_core::Color::BLACK && s.width == 0.75)
        );

        // A leader colour and width of their own (#106).
        let mut styled: serde_json::Value = serde_json::from_str(&style(Some(24.0))).unwrap();
        let placement = &mut styled["rules"][0]["symbol"]["layers"][1]["placement"];
        placement["leader_color"] = "#90a4ae".into();
        placement["leader_width"] = 1.5.into();
        s.set_style_json(&ids[0], &styled.to_string()).unwrap();
        let dl = build_scene(s.database().unwrap(), s.project(), &vp).unwrap();
        let Item::Group(labels) = dl.root.items.last().unwrap() else {
            panic!("a labels group");
        };
        let [Item::Group(crowd)] = labels.items.as_slice() else {
            panic!("one group for the one layer: {:?}", labels.items);
        };
        let leaders: Vec<_> = crowd
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Path(p) => p.stroke.as_ref(),
                _ => None,
            })
            .collect();
        assert!(!leaders.is_empty());
        assert!(leaders.iter().all(|s| {
            s.paint.color == carto_core::Color::rgb(0x90, 0xa4, 0xae) && s.width == 1.5
        }));
    }

    /// The acceptance case of #20, when the fixtures are there (`make
    /// fixtures`): Natural Earth countries, populated places and rivers
    /// labelled without overlaps at world and continent scales.
    #[test]
    fn natural_earth_labels() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../testdata/natural-earth");
        let file = |name: &str| dir.join(format!("{name}.geojson"));
        let names = [
            "ne_110m_admin_0_countries",
            "ne_110m_rivers_lake_centerlines",
            "ne_110m_populated_places",
        ];
        if names.iter().any(|n| !file(n).exists()) || !spatial_available() {
            eprintln!("skipped natural_earth_labels: run `make fixtures`");
            return;
        }
        let mut s = Session::new("world");
        let ids: Vec<String> = names
            .iter()
            .map(|n| s.import_vector(&file(n), None).unwrap().id)
            .collect();
        s.set_crs("EPSG:8857").unwrap();
        let halo = serde_json::json!({"color": "#ffffff", "width": 1.25});
        let countries = with_label(
            VectorStyle::default_polygon(),
            serde_json::json!({"type": "label", "text": {"sql": "NAME"}, "size": 10,
                "color": "#37474f", "font": {"weight": 600}, "halo": halo,
                "priority": {"sql": "POP_EST / 20"}}),
        );
        let rivers = with_label(
            VectorStyle::default_line(),
            serde_json::json!({"type": "label", "text": {"sql": "name"}, "size": 9,
                "color": "#1565c0", "font": {"italic": true}, "halo": halo,
                "placement": {"type": "line"}, "priority": 1e7}),
        );
        let places = with_label(
            VectorStyle::default_point(),
            serde_json::json!({"type": "label", "text": {"sql": "NAME"}, "size": 9,
                "color": "#212121", "halo": halo, "priority": {"sql": "POP_MAX"}}),
        );
        for (id, style) in ids.iter().zip([countries, rivers, places]) {
            s.set_style_json(id, &style).unwrap();
        }

        let (w, h) = (1200, 600);
        let (texts, markers, warnings) = labels_of(&s, w, h);
        assert_no_overlaps(&texts, &markers, w, h);
        assert!(texts.len() >= 80, "{} labels at world scale", texts.len());
        assert!(
            texts.iter().any(|t| t.path.is_some()),
            "rivers are labelled along their course"
        );
        for name in ["Brazil", "China", "Australia"] {
            assert!(texts.iter().any(|t| t.text == name), "{name} is labelled");
        }
        // Not every label fits at world scale; the warning says how many.
        assert!(
            warnings.iter().all(|w| w.contains("found no room")),
            "{warnings:?}"
        );
        assert!(s.render_png(w, h).is_ok());

        // Europe: 12° W to 40° E, 34° N to 62° N in Equal Earth metres.
        let row = s
            .database()
            .unwrap()
            .query_json(
                "SELECT ST_XMin(b) AS x0, ST_YMin(b) AS y0, ST_XMax(b) AS x1, ST_YMax(b) AS y1 \
                 FROM (SELECT ST_Transform(ST_MakeEnvelope(-12, 34, 40, 62), 'EPSG:4326', \
                 'EPSG:8857', true) AS b)",
            )
            .unwrap();
        let v: serde_json::Value = serde_json::from_str(&row[0]).unwrap();
        let n = |k: &str| v[k].as_f64().unwrap();
        s.set_view_extent(Bbox::new(n("x0"), n("y0"), n("x1"), n("y1")))
            .unwrap();
        let (texts, markers, _) = labels_of(&s, w, h);
        assert_no_overlaps(&texts, &markers, w, h);
        for name in ["France", "Germany", "Paris", "Berlin", "Rome"] {
            assert!(
                texts.iter().any(|t| t.text == name),
                "{name} is labelled in Europe: {:?}",
                texts.iter().map(|t| &t.text).collect::<Vec<_>>()
            );
        }
    }

    /// Label overrides through the session: each edit one undo step, an
    /// unchanged one `false` with nothing recorded, an empty one a removal,
    /// listed in feature-id order; refused on a locked layer, a group and
    /// for numbers that are not finite.
    #[test]
    fn label_overrides_are_undoable_edits() {
        let dir = tempfile::tempdir().unwrap();
        let (mut s, layer) = square_session(dir.path());
        let moved = LabelOverride {
            position: Some([12.0, 3.0]),
            ..Default::default()
        };
        let turned = LabelOverride {
            rotation_deg: Some(-20.0),
            text: Some("Box".into()),
            ..Default::default()
        };
        assert!(s.label_overrides(&layer).unwrap().is_empty());
        assert!(s.set_label_override(&layer, 5, moved.clone()).unwrap());
        assert!(!s.set_label_override(&layer, 5, moved.clone()).unwrap());
        assert!(s.set_label_override(&layer, 1, turned.clone()).unwrap());
        assert_eq!(
            s.label_overrides(&layer).unwrap(),
            [(1, turned.clone()), (5, moved.clone())]
        );
        assert_eq!(s.undo().unwrap().as_deref(), Some("Edit label"));
        assert_eq!(s.label_overrides(&layer).unwrap(), [(5, moved.clone())]);
        s.redo().unwrap();

        // Every field default: the override goes.
        assert!(
            s.set_label_override(&layer, 5, LabelOverride::default())
                .unwrap()
        );
        assert_eq!(s.label_overrides(&layer).unwrap(), [(1, turned.clone())]);
        assert!(!s.clear_label_override(&layer, 5).unwrap(), "none left");
        assert!(s.clear_label_override(&layer, 1).unwrap());
        assert!(s.label_overrides(&layer).unwrap().is_empty());
        assert_eq!(s.undo().unwrap().as_deref(), Some("Reset label"));
        assert_eq!(s.label_overrides(&layer).unwrap(), [(1, turned.clone())]);
        assert!(s.clear_label_overrides(&layer).unwrap());
        assert!(!s.clear_label_overrides(&layer).unwrap());
        assert_eq!(s.undo().unwrap().as_deref(), Some("Reset labels"));
        assert_eq!(s.label_overrides(&layer).unwrap().len(), 1);

        let bad = LabelOverride {
            position: Some([f64::NAN, 0.0]),
            ..Default::default()
        };
        assert!(matches!(
            s.set_label_override(&layer, 2, bad),
            Err(SessionError::Other(_))
        ));
        s.set_layer_locked(&layer, true).unwrap();
        assert!(matches!(
            s.set_label_override(&layer, 2, moved.clone()),
            Err(SessionError::Locked(_))
        ));
        assert!(matches!(
            s.clear_label_overrides(&layer),
            Err(SessionError::Locked(_))
        ));
        s.set_layer_locked(&layer, false).unwrap();
        let group = s.group_layers(&[layer.as_str()], "G").unwrap();
        assert!(matches!(
            s.label_overrides(&group.id),
            Err(SessionError::NotVectorLayer(_))
        ));
        assert!(matches!(
            s.label_overrides("nope"),
            Err(SessionError::LayerNotFound(_))
        ));
        // The overrides survive a style change, which replaces the style whole.
        s.set_style(&layer, VectorStyle::default_line()).unwrap();
        assert_eq!(s.label_overrides(&layer).unwrap().len(), 1);
    }

    /// The labels of the last canvas frame, in its points: each quad holds
    /// its anchor, and a canvas point taken into the layer's CRS and given
    /// to an override puts the label's anchor back there, within a pixel.
    #[test]
    fn placed_labels_and_anchors_come_from_the_last_canvas_frame() {
        let Some(gpu) =
            Offscreen::for_test("placed_labels_and_anchors_come_from_the_last_canvas_frame")
        else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let (mut s, layer) = square_session(dir.path());
        let style = with_label(
            VectorStyle::default_polygon(),
            serde_json::json!({"type": "label", "text": "Square", "size": 12}),
        );
        s.set_style_json(&layer, &style).unwrap();
        assert!(s.placed_labels().is_empty(), "no frame yet");
        assert!(s.label_anchor_from_canvas(&layer, 1.0, 1.0).is_err());

        // 800 × 400 pixels at 2 pixels per point: a 400 × 200 point canvas.
        let tex = gpu.texture(800, 400);
        let target = gpu.target(&tex);
        let view = Bbox::new(-2_500_000.0, -1_500_000.0, 2_500_000.0, 1_500_000.0);
        settled_frame(&mut s, &target, 2.0, view);
        let labels = s.placed_labels();
        let [label] = &labels[..] else {
            panic!("one label: {labels:?}");
        };
        assert_eq!(
            (label.layer_id.as_str(), label.feature_id),
            (layer.as_str(), 0)
        );
        assert_eq!((label.text.as_str(), label.overridden), ("Square", false));
        let source = label.source.expect("the exact class travels with the hit");
        let report = s.canvas_label_diagnostics().unwrap();
        let decision = &report.decisions[0];
        assert_eq!(source.class, [decision.rule, decision.symbol]);
        assert!(!source.follows_path);
        assert!(contains(&label.quad, label.anchor), "{label:?}");
        assert!(
            (label.anchor[0] - 200.0).abs() < 2.0 && (label.anchor[1] - 100.0).abs() < 8.0,
            "in the square's middle: {label:?}"
        );

        // Canvas → layer CRS → canvas.
        let target_pt = [120.0, 60.0];
        let lonlat = s
            .label_anchor_from_canvas(&layer, target_pt[0], target_pt[1])
            .unwrap();
        let moved = LabelOverride {
            position: Some(lonlat),
            rotation_deg: Some(30.0),
            ..Default::default()
        };
        assert!(s.set_label_override(&layer, 0, moved).unwrap());
        settled_frame(&mut s, &target, 2.0, view);
        let labels = s.placed_labels();
        let [label] = &labels[..] else {
            panic!("one label: {labels:?}");
        };
        assert!(label.overridden);
        assert!(
            (label.anchor[0] - target_pt[0] as f32).abs() < 1.0
                && (label.anchor[1] - target_pt[1] as f32).abs() < 1.0,
            "{label:?}"
        );
        assert!((label.rotation_deg - 30.0).abs() < 0.5, "{label:?}");
        assert!(contains(&label.quad, label.anchor), "{label:?}");

        // A live frame of a panned view moves the labels with the scene.
        let panned = Bbox::new(
            view.min_x + 500_000.0,
            view.min_y,
            view.max_x + 500_000.0,
            view.max_y,
        );
        unsafe { s.render_into_texture(&target, 2.0, panned, FrameKind::Live) }.unwrap();
        let shifted = s.placed_labels();
        // 500 km of the 6 000 km the 2 : 1 canvas shows across 400 points.
        let shift = (500_000.0 * 400.0 / fit_extent(view, 400.0, 200.0).width()) as f32;
        assert!(
            (shifted[0].anchor[0] - (label.anchor[0] - shift)).abs() < 0.5,
            "{shifted:?}"
        );
    }

    /// Whether convex `quad` holds `p`.
    fn contains(quad: &[[f32; 2]; 4], p: [f32; 2]) -> bool {
        (0..4).all(|i| {
            let (a, b) = (quad[i], quad[(i + 1) % 4]);
            (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]) >= -1e-3
        })
    }

    /// The acceptance case of #21, when the fixtures are there: "France"
    /// moved into the Bay of Biscay is drawn there with a leader, at the
    /// world view and over Europe, after a save and reopen, and in another
    /// projection; undo and clearing the override restore the automatic
    /// placement.
    #[test]
    fn natural_earth_label_override() {
        let file = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../testdata/natural-earth/ne_110m_admin_0_countries.geojson");
        if !file.exists() || !spatial_available() {
            eprintln!("skipped natural_earth_label_override: run `make fixtures`");
            return;
        }
        let mut s = Session::new("world");
        let id = s.import_vector(&file, None).unwrap().id;
        let style = with_label(
            VectorStyle::default_polygon(),
            serde_json::json!({"type": "label", "text": {"sql": "NAME"}, "size": 9}),
        );
        s.set_style_json(&id, &style).unwrap();
        let row = s
            .database()
            .unwrap()
            .query_json("SELECT rowid AS fid FROM ne_110m_admin_0_countries WHERE NAME = 'France'")
            .unwrap();
        let fid = serde_json::from_str::<serde_json::Value>(&row[0]).unwrap()["fid"]
            .as_i64()
            .unwrap();
        let biscay = [-5.0, 45.5];
        let (w, h) = (2400, 1200);

        // France's label as drawn, whether a leader joins it, and where the
        // Bay of Biscay is in the scene.
        let france = |s: &Session| -> (Option<TextItem>, bool, [f32; 2]) {
            use carto_core::display_list::{Group, Item};
            let vp = Viewport::fit(s.view_extent(), w, h);
            let dl = build_scene(s.database().unwrap(), s.project(), &vp).unwrap();
            fn walk(g: &Group, fid: i64, text: &mut Option<TextItem>, leader: &mut bool) {
                for item in &g.items {
                    match item {
                        Item::Group(g) => walk(g, fid, text, leader),
                        Item::Text(t) if t.feature.is_some_and(|f| f.feature_id == fid) => {
                            *text = Some(t.clone())
                        }
                        Item::Path(p) if p.feature.is_some_and(|f| f.feature_id == fid) => {
                            *leader = true
                        }
                        _ => {}
                    }
                }
            }
            let labels = dl.root.items.iter().find_map(|i| match i {
                Item::Group(g) if g.name.as_deref() == Some("labels") => Some(g),
                _ => None,
            });
            let (mut text, mut leader) = (None, false);
            if let Some(labels) = labels {
                walk(labels, fid, &mut text, &mut leader);
            }
            let [x, y] = carto_data::transform_points(&[biscay], "EPSG:4326", &s.crs())[0].unwrap();
            (text, leader, vp.to_px(x, y))
        };
        let in_biscay = |s: &Session, place: &str| {
            let (text, leader, at) = france(s);
            let text = text.unwrap_or_else(|| panic!("France is labelled {place}"));
            assert_eq!(text.text, "France");
            let o = text.origin;
            assert!(
                (o[0] - at[0]).abs() < 0.01 && (o[1] - at[1]).abs() < 0.01,
                "{place}: France at {o:?}, the bay at {at:?}"
            );
            assert!(leader, "{place}: a leader joins France");
        };

        let (automatic, leader, at) = france(&s);
        let automatic = automatic.expect("France is labelled");
        assert!(!leader && automatic.origin != at);

        let moved = LabelOverride {
            position: Some(biscay),
            ..Default::default()
        };
        assert!(s.set_label_override(&id, fid, moved).unwrap());
        in_biscay(&s, "at the world view");
        s.undo().unwrap();
        assert_eq!(france(&s).0.unwrap().origin, automatic.origin, "undone");
        s.redo().unwrap();

        // Europe.
        let corners =
            carto_data::transform_points(&[[-12.0, 34.0], [40.0, 62.0]], "EPSG:4326", &s.crs());
        let ([x0, y0], [x1, y1]) = (corners[0].unwrap(), corners[1].unwrap());
        let world = s.view_extent();
        s.set_view_extent(Bbox::new(x0, y0, x1, y1)).unwrap();
        in_biscay(&s, "over Europe");
        s.set_view_extent(world).unwrap();

        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("world.bcarto");
        s.save_package(&package).unwrap();
        let mut s = Session::open_package(&package).unwrap();
        in_biscay(&s, "after reopening");

        s.set_crs("ESRI:54030").unwrap();
        in_biscay(&s, "in Robinson");

        assert!(s.clear_label_override(&id, fid).unwrap());
        let (text, leader, at) = france(&s);
        assert!(!leader, "no leader once cleared");
        if let Some(text) = text {
            assert!((text.origin[0] - at[0]).abs() > 1.0, "back to automatic");
        }

        // Hidden: no label, and no warning about it.
        let hidden = LabelOverride {
            hidden: true,
            ..Default::default()
        };
        s.set_label_override(&id, fid, hidden).unwrap();
        assert!(france(&s).0.is_none());
    }

    /// The style of #184: `marker` and a `label` of the features matching
    /// `filter`, either in one rule (the label's text `NULL` where the
    /// filter fails) or split into a marker rule and a filtered label rule,
    /// in either order.
    fn marker_and_label(
        marker: &serde_json::Value,
        label: &serde_json::Value,
        filter: &str,
        split: Option<bool>,
    ) -> String {
        let one = |name: &str, layers: Vec<&serde_json::Value>, filter: Option<&str>| {
            let mut rule = serde_json::json!({"name": name, "symbol": {"layers": layers}});
            if let Some(f) = filter {
                rule["filter"] = f.into();
            }
            rule
        };
        let rules = match split {
            None => {
                let mut label = label.clone();
                let text = label["text"]["sql"].as_str().unwrap().to_owned();
                label["text"] = serde_json::json!({"sql": format!(
                    "CASE WHEN {filter} THEN {text} END"
                )});
                vec![one("places", vec![marker, &label], None)]
            }
            Some(label_first) => {
                let mut rules = vec![
                    one("markers", vec![marker], None),
                    one("labels", vec![label], Some(filter)),
                ];
                if label_first {
                    rules.reverse();
                }
                rules
            }
        };
        serde_json::json!({ "rules": rules }).to_string()
    }

    /// The placed labels' texts and anchors, sorted, and the warnings.
    fn placements(s: &Session, w: u32, h: u32) -> (Vec<(String, [i32; 2])>, Vec<String>) {
        let (texts, markers, warnings) = labels_of(s, w, h);
        assert_no_overlaps(&texts, &markers, w, h);
        let mut placed: Vec<(String, [i32; 2])> = texts
            .iter()
            .map(|t| {
                let at = [(t.origin[0] * 100.0) as i32, (t.origin[1] * 100.0) as i32];
                (t.text.clone(), at)
            })
            .collect();
        placed.sort();
        (placed, warnings)
    }

    /// #184: a label in a rule of its own is not blocked by its feature's
    /// marker from another rule of the layer. Splitting the marker and the
    /// label of a point layer into two rules, in either order, places the
    /// same labels at the same positions as one rule does.
    #[test]
    fn a_label_in_another_rule_sits_beside_its_own_marker() {
        if !spatial_available() {
            return;
        }
        // A crowded grid of places, one degree (40 points) apart: some
        // labels find no room among the other places' markers.
        let features: Vec<String> = (0..35)
            .map(|i| {
                let (x, y) = (i % 7 - 3, i / 7 - 2);
                format!(
                    r#"{{"type":"Feature","properties":{{"name":"Place {i}","pop":{i}}},
                    "geometry":{{"type":"Point","coordinates":[{x},{y}]}}}}"#
                )
            })
            .collect();
        let grid = format!(
            r#"{{"type":"FeatureCollection","features":[{}]}}"#,
            features.join(",")
        );
        let (mut s, ids, _tmp) = label_session(&[("grid", &grid)]);
        let marker = serde_json::json!({"type": "marker", "shape": "circle", "size": 6,
            "fill": "#37474f", "stroke": {"color": "#ffffff", "width": 1}});
        let label = serde_json::json!({"type": "label", "text": {"sql": "name"}, "size": 12,
            "halo": {"color": "#ffffff", "width": 1.25},
            "placement": {"type": "point", "offset": 2}, "priority": {"sql": "pop"}});
        let filter = "pop % 2 = 0";
        let (w, h) = (400, 200);

        s.set_style_json(&ids[0], &marker_and_label(&marker, &label, filter, None))
            .unwrap();
        let (one_rule, warnings) = placements(&s, w, h);
        assert!(one_rule.len() >= 5, "{one_rule:?}");
        assert!(
            warnings.iter().all(|w| w.contains("found no room")),
            "{warnings:?}"
        );
        for label_first in [false, true] {
            let style = marker_and_label(&marker, &label, filter, Some(label_first));
            s.set_style_json(&ids[0], &style).unwrap();
            let (two_rules, two_warnings) = placements(&s, w, h);
            assert_eq!(two_rules, one_rule, "label rule first: {label_first}");
            assert_eq!(two_warnings, warnings, "label rule first: {label_first}");
        }
    }

    /// The repro of #184 on Natural Earth's populated places at 1600 × 1000,
    /// when the fixtures are there (`make fixtures`).
    #[test]
    fn natural_earth_label_rule_apart_from_its_markers() {
        let file = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../testdata/natural-earth/ne_110m_populated_places.geojson");
        if !file.exists() || !spatial_available() {
            eprintln!(
                "skipped natural_earth_label_rule_apart_from_its_markers: run `make fixtures`"
            );
            return;
        }
        let mut s = Session::new("places");
        let id = s.import_vector(&file, None).unwrap().id;
        s.set_crs("EPSG:8857").unwrap();
        let marker = serde_json::json!({"type": "marker", "shape": "circle", "size": 4,
            "fill": "#37474f", "stroke": {"color": "#ffffff", "width": 0.75}});
        let label = serde_json::json!({"type": "label", "text": {"sql": "NAME"}, "size": 9,
            "color": "#212121", "halo": {"color": "#ffffff", "width": 1.25},
            "placement": {"type": "point", "offset": 2}, "priority": {"sql": "POP_MAX"}});
        let filter = "POP_MAX > 1000000";
        let (w, h) = (1600, 1000);

        s.set_style_json(&id, &marker_and_label(&marker, &label, filter, None))
            .unwrap();
        let (one_rule, warnings) = placements(&s, w, h);
        assert!(one_rule.len() >= 100, "{} labels placed", one_rule.len());
        s.set_style_json(&id, &marker_and_label(&marker, &label, filter, Some(false)))
            .unwrap();
        let (two_rules, two_warnings) = placements(&s, w, h);
        assert_eq!(two_rules, one_rule);
        assert_eq!(two_warnings, warnings);
    }

    /// Even–odd point in polygon.
    fn in_rings(p: [f32; 2], rings: &[Vec<[f32; 2]>]) -> bool {
        let mut inside = false;
        for ring in rings {
            for i in 0..ring.len() {
                let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
                if (a[1] > p[1]) != (b[1] > p[1])
                    && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0]
                {
                    inside = !inside;
                }
            }
        }
        inside
    }

    /// A glyph quad shrunk by a quarter point towards its centre, so that
    /// touching does not count, and its centre.
    fn shrunk(quad: &[[f32; 2]; 4]) -> ([[f32; 2]; 4], [f32; 2]) {
        let c = [
            quad.iter().map(|p| p[0]).sum::<f32>() / 4.0,
            quad.iter().map(|p| p[1]).sum::<f32>() / 4.0,
        ];
        let q = quad.map(|p| {
            let d = [p[0] - c[0], p[1] - c[1]];
            let len = d[0].hypot(d[1]).max(1e-6);
            let k = (len - 0.25).max(0.0) / len;
            [c[0] + d[0] * k, c[1] + d[1] * k]
        });
        (q, c)
    }

    /// Whether the boundary of the polygon `rings` passes through the quad
    /// `q`: a vertex of it inside the quad, or an edge crossing a side.
    fn rings_enter_quad(q: &[[f32; 2]; 4], rings: &[Vec<[f32; 2]>]) -> bool {
        let cross = |o: [f32; 2], a: [f32; 2], b: [f32; 2]| {
            (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
        };
        let in_quad = |p: [f32; 2]| {
            let s: Vec<f32> = (0..4).map(|i| cross(q[i], q[(i + 1) % 4], p)).collect();
            s.iter().all(|v| *v > 0.0) || s.iter().all(|v| *v < 0.0)
        };
        rings.iter().any(|ring| {
            (0..ring.len()).any(|i| {
                let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
                in_quad(a)
                    || (0..4).any(|j| {
                        let (p, r) = (q[j], q[(j + 1) % 4]);
                        cross(a, b, p) * cross(a, b, r) < 0.0
                            && cross(p, r, a) * cross(p, r, b) < 0.0
                    })
            })
        })
    }

    /// Whether a glyph quad, shrunk by a quarter point so that touching
    /// does not count, shares any point with the polygon `rings`: a corner
    /// inside it, a vertex of it inside the quad, or crossing edges.
    fn quad_meets_rings(quad: &[[f32; 2]; 4], rings: &[Vec<[f32; 2]>]) -> bool {
        let (q, c) = shrunk(quad);
        q.iter().chain([&c]).any(|p| in_rings(*p, rings)) || rings_enter_quad(&q, rings)
    }

    /// Whether a glyph quad, shrunk by a quarter point so that touching
    /// does not count, lies wholly inside the polygon `rings`: its corners
    /// inside, and no vertex or edge of the polygon in it.
    fn quad_inside_rings(quad: &[[f32; 2]; 4], rings: &[Vec<[f32; 2]>]) -> bool {
        let (q, _) = shrunk(quad);
        q.iter().all(|p| in_rings(*p, rings)) && !rings_enter_quad(&q, rings)
    }

    /// The acceptance case of #106, when the fixtures are there: with
    /// Natural Earth's lakes flagged as obstacles no place's label lies over
    /// a lake, where without the flag some do; and countries labelled with
    /// `follow_shape` read along their shape when they are long (Chile,
    /// Argentina) and straight when they are compact (Brazil).
    #[test]
    fn natural_earth_lakes_block_labels_and_countries_follow_their_shape() {
        use carto_core::display_list::{Group, Item, PathCmd};
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../testdata/natural-earth");
        let file = |name: &str| dir.join(format!("{name}.geojson"));
        let names = [
            "ne_110m_admin_0_countries",
            "ne_110m_lakes",
            "ne_110m_populated_places",
        ];
        if names.iter().any(|n| !file(n).exists()) || !spatial_available() {
            eprintln!("skipped natural_earth_lakes_block_labels: run `make fixtures`");
            return;
        }
        let mut s = Session::new("lakes");
        let ids: Vec<String> = names
            .iter()
            .map(|n| s.import_vector(&file(n), None).unwrap().id)
            .collect();
        s.set_crs("EPSG:8857").unwrap();
        let countries = with_label(
            VectorStyle::default_polygon(),
            serde_json::json!({"type": "label", "text": {"sql": "upper(NAME)"}, "size": 9,
                "font": {"weight": 600}, "placement": {"type": "polygon", "follow_shape": true},
                "priority": {"sql": "POP_EST / 20"}}),
        );
        let lakes = |obstacle: bool| {
            let mut style = serde_json::to_value(VectorStyle::default_polygon()).unwrap();
            style["obstacle"] = obstacle.into();
            style.to_string()
        };
        let places = with_label(
            VectorStyle::default_point(),
            serde_json::json!({"type": "label", "text": {"sql": "NAME"}, "size": 11,
                "halo": {"color": "#ffffff", "width": 1.25}, "priority": {"sql": "POP_MAX"}}),
        );
        s.set_style_json(&ids[0], &countries).unwrap();
        s.set_style_json(&ids[1], &lakes(true)).unwrap();
        s.set_style_json(&ids[2], &places).unwrap();

        // Equal Earth extents: the world, the Great Lakes, East Africa's lakes.
        let world = s.view_extent();
        let views = [
            (world, 1600, 1000),
            (Bbox::new(-8.6e6, 4.3e6, -6.6e6, 5.9e6), 1200, 800),
            (Bbox::new(2.4e6, -2.0e6, 4.4e6, 0.5e6), 1200, 800),
        ];
        // The places whose label lies over a lake, per view.
        let over_lakes = |s: &Session| -> Vec<Vec<String>> {
            views
                .iter()
                .map(|&(extent, w, h)| {
                    let vp = Viewport::fit(extent, w, h);
                    let dl = build_scene(s.database().unwrap(), s.project(), &vp).unwrap();
                    let group = |id: &str| {
                        dl.root.items.iter().find_map(|i| match i {
                            Item::Group(g) if g.id.as_deref() == Some(id) => Some(g),
                            _ => None,
                        })
                    };
                    let lakes: Vec<Vec<Vec<[f32; 2]>>> = group(&ids[1])
                        .expect("the lakes are drawn")
                        .items
                        .iter()
                        .filter_map(|i| match i {
                            Item::Path(p) => Some(p),
                            _ => None,
                        })
                        .map(|p| {
                            let mut rings: Vec<Vec<[f32; 2]>> = Vec::new();
                            for c in &p.path.commands {
                                match *c {
                                    PathCmd::MoveTo(q) => rings.push(vec![q]),
                                    PathCmd::LineTo(q) => rings.last_mut().unwrap().push(q),
                                    _ => {}
                                }
                            }
                            rings
                        })
                        .collect();
                    let Some(Item::Group(labels)) = dl.root.items.last() else {
                        panic!("a labels group");
                    };
                    let places = labels.items.iter().find_map(|i| match i {
                        Item::Group(g) if g.id == Some(format!("{}-labels", ids[2])) => Some(g),
                        _ => None,
                    });
                    places
                        .map(|g: &Group| g.items.as_slice())
                        .unwrap_or_default()
                        .iter()
                        .filter_map(|i| match i {
                            Item::Text(t) => Some(t),
                            _ => None,
                        })
                        .filter(|t| {
                            carto_render::text_quads(t)
                                .iter()
                                .any(|q| lakes.iter().any(|rings| quad_meets_rings(q, rings)))
                        })
                        .map(|t| t.text.clone())
                        .collect()
                })
                .collect()
        };
        let blocked = over_lakes(&s);
        assert!(blocked.iter().all(Vec::is_empty), "{blocked:?}");
        s.set_style_json(&ids[1], &lakes(false)).unwrap();
        let free = over_lakes(&s);
        assert!(
            free.iter().any(|v| !v.is_empty()),
            "without the flag some label lies over a lake"
        );

        // South America: Chile and Argentina along their length, Brazil
        // straight.
        s.set_view_extent(Bbox::new(-7.6e6, -6.5e6, -3.0e6, 1.4e6))
            .unwrap();
        let (texts, _, _) = labels_of(&s, 800, 1000);
        let label = |name: &str| {
            texts
                .iter()
                .find(|t| t.text == name)
                .unwrap_or_else(|| panic!("{name} is labelled"))
        };
        for name in ["CHILE", "ARGENTINA"] {
            let path = label(name).path.as_ref().expect("along the country");
            let points: Vec<[f32; 2]> = path
                .commands
                .iter()
                .filter_map(|c| match *c {
                    PathCmd::MoveTo(p) | PathCmd::LineTo(p) => Some(p),
                    _ => None,
                })
                .collect();
            assert!(points.len() >= 3, "{name}: {points:?}");
            let (a, b) = (points[0], points[points.len() - 1]);
            let steep = (b[1] - a[1]).abs() > (b[0] - a[0]).abs();
            assert!(steep, "{name} runs north–south: {points:?}");
        }
        assert!(label("BRAZIL").path.is_none(), "Brazil is compact");
    }

    /// Follow-shape labels keep their glyphs inside the country they name,
    /// not only their baseline (#116): over the world and over South
    /// America, every glyph of every country label along a path, curved or
    /// along a chord, lies inside that country (found by its name), with no
    /// vertex or edge of its border passing through the glyph.
    #[test]
    fn natural_earth_follow_shape_labels_keep_their_glyphs_inside() {
        use carto_core::display_list::{Group, Item, PathCmd};
        use std::collections::HashMap;
        let file = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../testdata/natural-earth/ne_110m_admin_0_countries.geojson");
        if !file.exists() || !spatial_available() {
            eprintln!("skipped natural_earth_follow_shape_labels: run `make fixtures`");
            return;
        }
        let mut s = Session::new("follow-shape");
        let id = s.import_vector(&file, None).unwrap().id;
        s.set_crs("EPSG:8857").unwrap();
        let style = with_label(
            VectorStyle::default_polygon(),
            serde_json::json!({"type": "label", "text": {"sql": "upper(NAME)"}, "size": 9,
                "font": {"weight": 600}, "placement": {"type": "polygon", "follow_shape": true},
                "priority": {"sql": "POP_EST / 20"}}),
        );
        s.set_style_json(&id, &style).unwrap();
        // The features each label names, by their id (the row id).
        let mut named: HashMap<String, Vec<i64>> = HashMap::new();
        for row in s
            .database()
            .unwrap()
            .query_json("SELECT rowid AS id, upper(NAME) AS name FROM ne_110m_admin_0_countries")
            .unwrap()
        {
            let v: serde_json::Value = serde_json::from_str(&row).unwrap();
            named
                .entry(v["name"].as_str().unwrap().to_owned())
                .or_default()
                .push(v["id"].as_i64().unwrap());
        }
        fn texts(g: &Group, out: &mut Vec<TextItem>) {
            for item in &g.items {
                match item {
                    Item::Group(g) => texts(g, out),
                    Item::Text(t) => out.push(t.clone()),
                    _ => {}
                }
            }
        }
        let views = [
            (s.view_extent(), 1600, 1000),
            (Bbox::new(-7.6e6, -6.5e6, -3.0e6, 1.4e6), 800, 1000),
        ];
        let mut curved = Vec::new();
        for (extent, w, h) in views {
            let vp = Viewport::fit(extent, w, h);
            let dl = build_scene(s.database().unwrap(), s.project(), &vp).unwrap();
            // Each country's rings, by feature id.
            let mut countries: HashMap<i64, Vec<Vec<[f32; 2]>>> = HashMap::new();
            let paths = dl
                .root
                .items
                .iter()
                .find_map(|i| match i {
                    Item::Group(g) if g.id.as_deref() == Some(id.as_str()) => Some(g),
                    _ => None,
                })
                .expect("the countries are drawn")
                .items
                .iter()
                .filter_map(|i| match i {
                    Item::Path(p) if p.fill.is_some() => Some(p),
                    _ => None,
                });
            for p in paths {
                let feature = p.feature.expect("a country's fill names it").feature_id;
                let rings = countries.entry(feature).or_default();
                for c in &p.path.commands {
                    match *c {
                        PathCmd::MoveTo(q) => rings.push(vec![q]),
                        PathCmd::LineTo(q) => rings.last_mut().unwrap().push(q),
                        _ => {}
                    }
                }
            }
            let mut all = Vec::new();
            texts(&dl.root, &mut all);
            for t in all.iter().filter(|t| t.path.is_some()) {
                let rings: Vec<Vec<[f32; 2]>> = named
                    .get(&t.text)
                    .unwrap_or_else(|| panic!("{} names a country", t.text))
                    .iter()
                    .filter_map(|feature| countries.get(feature))
                    .flatten()
                    .cloned()
                    .collect();
                for quad in carto_render::text_quads(t) {
                    assert!(
                        quad_inside_rings(&quad, &rings),
                        "a glyph of {} ({w}×{h}) leaves its country: {quad:?}",
                        t.text
                    );
                }
                if t.path.as_ref().is_some_and(|p| p.commands.len() >= 3) {
                    curved.push(t.text.clone());
                }
            }
        }
        for name in ["CHILE", "ARGENTINA"] {
            assert!(curved.iter().any(|t| t == name), "{name}: {curved:?}");
        }
    }

    // Style library (#27)

    #[test]
    fn the_style_library_is_listed() {
        let s = Session::new("t");
        let presets = s.list_style_presets();
        assert!(presets.len() >= 8);
        let rivers = presets.iter().find(|p| p.id == "rivers").unwrap();
        assert_eq!(rivers.geometry, "line");
        assert!(!rivers.description.is_empty());
        let ramps = s.color_ramps();
        assert!(
            ramps
                .iter()
                .any(|r| r.name == "RdBu" && r.kind == RampKind::Diverging)
        );
        assert!(ramps.iter().all(|r| r.stops.len() >= 2));
        assert!(s.swatches().iter().any(|w| w.group == "Water"));
    }

    #[test]
    fn apply_style_preset_is_one_undo_step() {
        if !spatial_available() {
            return;
        }
        let mut s = session_with_strips();
        let id = s.list_layers()[0].id.clone();
        let before = s.vector_style(&id).unwrap().clone();
        assert_eq!(before, VectorStyle::default_polygon());
        assert!(s.apply_style_preset(&id, "water").unwrap());
        let water = s.vector_style(&id).unwrap().clone();
        assert_eq!(water, carto_core::library::preset("water").unwrap().style);
        // Applying it again changes nothing and records nothing.
        assert!(!s.apply_style_preset(&id, "water").unwrap());
        s.undo().unwrap();
        assert_eq!(*s.vector_style(&id).unwrap(), before);
        s.redo().unwrap();
        assert_eq!(*s.vector_style(&id).unwrap(), water);
        // A preset for lines applies to polygons too: the user asked for it.
        assert!(s.apply_style_preset(&id, "boundaries").unwrap());

        let err = s.apply_style_preset(&id, "no-such-preset").unwrap_err();
        assert!(err.to_string().contains("no-such-preset"), "{err}");
        assert!(err.to_string().contains("rivers"), "{err}");

        assert!(s.set_layer_locked(&id, true).unwrap());
        assert!(matches!(
            s.apply_style_preset(&id, "admin"),
            Err(SessionError::Locked(_))
        ));
    }

    /// Places without a name column get the preset's marker and no label.
    #[test]
    fn the_places_preset_fits_the_columns() {
        if !spatial_available() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("towns.geojson");
        std::fs::write(
            &path,
            r#"{"type":"FeatureCollection","features":[
              {"type":"Feature","properties":{"id":1},"geometry":{"type":"Point","coordinates":[1,2]}}]}"#,
        )
        .unwrap();
        let mut s = Session::new("t");
        let id = s.import_vector(&path, None).unwrap().id;
        let style = s.vector_style(&id).unwrap();
        assert_eq!(style.rules[0].symbol.layers.len(), 1);
        assert!(matches!(
            style.rules[0].symbol.layers[0],
            carto_core::SymbolLayer::Marker(_)
        ));
        assert!(!s.apply_style_preset(&id, "places").unwrap());
    }

    /// The acceptance case of #27, when the fixtures are there (`make
    /// fixtures`): Natural Earth imported as is gets the library's presets,
    /// and renders with no warnings but labels that found no room.
    #[test]
    fn natural_earth_imports_get_presets() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../testdata/natural-earth");
        let file = |name: &str| dir.join(format!("{name}.geojson"));
        let names = [
            "ne_110m_admin_0_countries",
            "ne_110m_lakes",
            "ne_110m_rivers_lake_centerlines",
            "ne_110m_populated_places",
        ];
        if names.iter().any(|n| !file(n).exists()) || !spatial_available() {
            eprintln!("skipped natural_earth_imports_get_presets: run `make fixtures`");
            return;
        }
        let mut s = Session::new("world");
        let ids: Vec<String> = names
            .iter()
            .map(|n| s.import_vector(&file(n), None).unwrap().id)
            .collect();
        s.set_crs("EPSG:8857").unwrap();
        let preset = |id: &str| carto_core::library::preset(id).unwrap().style.clone();
        assert_eq!(*s.vector_style(&ids[0]).unwrap(), preset("admin"));
        let lakes = s.vector_style(&ids[1]).unwrap();
        assert_eq!(*lakes, preset("water"));
        assert!(lakes.obstacle.blocks_fills());
        let rivers = s.vector_style(&ids[2]).unwrap();
        assert_eq!(*rivers, preset("rivers"));
        let carto_core::SymbolLayer::Stroke(stroke) = &rivers.rules[0].symbol.layers[0] else {
            panic!("{rivers:?}");
        };
        assert_eq!(stroke.color, Color::from_hex("#5b9bd5").unwrap().into());
        let places = s.vector_style(&ids[3]).unwrap();
        let label = places.rules[0]
            .symbol
            .layers
            .iter()
            .find_map(|l| match l {
                carto_core::SymbolLayer::Label(l) => Some(l),
                _ => None,
            })
            .expect("places are labelled");
        assert_eq!(label.text.sql(), Some("NAME"));
        assert_eq!(label.priority.sql(), Some("POP_MAX"));

        let (w, h) = (1200, 600);
        let (texts, _, warnings) = labels_of(&s, w, h);
        assert!(texts.len() >= 40, "{} labels", texts.len());
        assert!(
            warnings.iter().all(|w| w.contains("found no room")),
            "{warnings:?}"
        );
        assert!(s.render_png(w, h).is_ok());
        assert!(
            s.last_render_warnings()
                .iter()
                .all(|w| w.contains("found no room")),
            "{:?}",
            s.last_render_warnings()
        );
    }

    // Raster export (#23).

    fn pixels(width: u32, height: u32, dpi: f64) -> RasterExportOptions {
        RasterExportOptions {
            size: ExportSize::Pixels { width, height, dpi },
            ..RasterExportOptions::default()
        }
    }

    fn no_progress() -> impl FnMut(ExportProgress) -> bool {
        |_| true
    }

    /// `carto render` and `carto export` write the same bytes (CI `cmp`s
    /// them): `render_png` is the export kept in memory.
    #[test]
    fn render_png_is_the_png_export() {
        let dir = tempfile::tempdir().unwrap();
        let (s, _) = square_session(dir.path());
        let path = dir.path().join("map.png");
        let written = s
            .export_raster(&path, &pixels(160, 100, 72.0), &mut no_progress())
            .unwrap();
        assert_eq!(written.files, vec![path.clone()]);
        assert_eq!((written.width, written.height), (160, 100));
        assert!(std::fs::read(&path).unwrap() == s.render_png(160, 100).unwrap());
        let (_, px) = decode_png(&s.render_png(160, 100).unwrap());
        assert_eq!(pixel(&px, 160, 80, 50), FILL);
        assert_eq!(pixel(&px, 160, 2, 2), PAPER);
    }

    /// Both export entry points carry physical page size, not just the
    /// right number of pixels. pHYs rounds resolution to pixels/metre.
    #[test]
    fn png_export_preserves_dpi_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let (s, _) = square_session(dir.path());
        for (dpi, pixels_per_metre, size) in [
            (72.0, 2835, (72, 36)),
            (300.0, 11811, (300, 150)),
            (300.25, 11821, (300, 150)),
        ] {
            let options = RasterExportOptions {
                size: ExportSize::Page {
                    width_mm: 25.4,
                    height_mm: 12.7,
                    dpi,
                },
                ..RasterExportOptions::default()
            };
            let job = s.prepare_raster_export(&options).unwrap();
            let path = dir.path().join("page.png");
            let written = job.run(&path, &mut no_progress()).unwrap();
            assert_eq!((written.width, written.height), size);
            let bytes = job.png_bytes().unwrap();
            assert_eq!(std::fs::read(path).unwrap(), bytes);
            let reader = png::Decoder::new(std::io::Cursor::new(&bytes))
                .read_info()
                .unwrap();
            let info = reader.info();
            assert_eq!((info.width, info.height), size);
            let density = info.pixel_dims.expect("PNG carries print resolution");
            assert_eq!(density.unit, png::Unit::Meter);
            assert_eq!(
                (density.xppu, density.yppu),
                (pixels_per_metre, pixels_per_metre)
            );
            assert!((f64::from(density.xppu) * 0.0254 - dpi).abs() <= 0.0127);
            if dpi == 72.0 {
                assert_eq!(bytes, s.render_png(size.0, size.1).unwrap());
            }
        }
    }

    /// Print density is independent of georeferencing and sample depth.
    #[test]
    fn tiff_export_preserves_dpi_metadata() {
        use gdal::Metadata;

        let dir = tempfile::tempdir().unwrap();
        let (s, _) = square_session(dir.path());
        for bits in [8, 16] {
            for dpi in [72.0, 300.0, 300.25] {
                let options = RasterExportOptions {
                    format: RasterFormat::Tiff {
                        compression: TiffCompression::Deflate,
                    },
                    bits,
                    world_file: true,
                    size: ExportSize::Page {
                        width_mm: 25.4,
                        height_mm: 12.7,
                        dpi,
                    },
                    ..RasterExportOptions::default()
                };
                let job = s.prepare_raster_export(&options).unwrap();
                let path = dir.path().join("page.tif");
                job.run(&path, &mut no_progress()).unwrap();
                let ds = gdal::Dataset::open(&path).unwrap();
                assert_eq!(
                    ds.raster_size(),
                    (dpi.round() as usize, (dpi / 2.0).round() as usize)
                );
                for tag in ["TIFFTAG_XRESOLUTION", "TIFFTAG_YRESOLUTION"] {
                    let resolution: f64 = ds.metadata_item(tag, "").unwrap().parse().unwrap();
                    assert!((resolution - dpi).abs() < 1e-6, "{tag}: {resolution}");
                }
                let unit = ds.metadata_item("TIFFTAG_RESOLUTIONUNIT", "").unwrap();
                assert_eq!(unit.split_whitespace().next(), Some("2"), "inches: {unit}");
                let info = carto_data::raster_info(&path).unwrap();
                assert_eq!(
                    info.band_type.as_deref(),
                    Some(if bits == 8 { "Byte" } else { "UInt16" })
                );
                assert_eq!(ds.geo_transform().unwrap(), job.geo_transform());
                assert_eq!(ds.projection(), job.crs_wkt.as_deref().unwrap());
                assert_eq!(
                    std::fs::read_to_string(path.with_extension("tfw")).unwrap(),
                    world_file_text(&job.geo_transform())
                );
                assert_eq!(
                    std::fs::read_to_string(path.with_extension("prj")).unwrap(),
                    job.prj.as_deref().unwrap()
                );
                assert!(
                    !path.with_extension("tif.aux.xml").exists(),
                    "density belongs in the TIFF itself"
                );
            }
        }
    }

    #[test]
    fn a_transparent_export_has_alpha_zero_off_the_data() {
        let dir = tempfile::tempdir().unwrap();
        let (s, _) = square_session(dir.path());
        let path = dir.path().join("clear.png");
        let options = RasterExportOptions {
            background: None,
            ..pixels(160, 100, 72.0)
        };
        s.export_raster(&path, &options, &mut no_progress())
            .unwrap();
        let (_, px) = decode_png(&std::fs::read(&path).unwrap());
        assert_eq!(pixel(&px, 160, 2, 2)[3], 0, "empty corner");
        assert_eq!(pixel(&px, 160, 80, 50), FILL);
    }

    /// At 144 dpi the page is the same 160×100 points, drawn at twice the
    /// pixels: the same picture, each point two pixels.
    #[test]
    fn dpi_scales_pixels_not_the_page() {
        let dir = tempfile::tempdir().unwrap();
        let (s, _) = square_session(dir.path());
        let job = s.prepare_raster_export(&pixels(320, 200, 144.0)).unwrap();
        let at_72 = s.prepare_raster_export(&pixels(160, 100, 72.0)).unwrap();
        assert_eq!(job.size(), (320, 200));
        assert_eq!(job.extent(), at_72.extent());
        assert_eq!(job.pixel_size() * 2.0, at_72.pixel_size());
        let (width, px) = decode_png(&job.png_bytes().unwrap());
        assert_eq!(width, 320);
        assert_eq!(pixel(&px, 320, 160, 100), FILL);

        // A1 at 300 dpi.
        let a1 = RasterExportOptions {
            size: ExportSize::Page {
                width_mm: 594.0,
                height_mm: 841.0,
                dpi: 300.0,
            },
            ..RasterExportOptions::default()
        };
        assert_eq!(a1.size.pixels().unwrap(), (7016, 9933));
        for bad in [0.0, -1.0, f64::NAN] {
            let options = pixels(10, 10, bad);
            assert!(s.prepare_raster_export(&options).is_err(), "{bad} dpi");
        }
    }

    /// A page of a fractional number of points: the viewport is whole
    /// points, and drawn at `dpi / 72` its map coordinates land on the
    /// image's pixel grid.
    #[test]
    fn page_viewport_puts_the_extent_on_the_pixel_grid() {
        let extent = Bbox::new(100.0, 50.0, 7116.0, 9983.0);
        let s = 300.0 / 72.0;
        let vp = page_viewport(extent, 7016, 9933, s);
        assert_eq!((vp.width_px, vp.height_px), (1684, 2384));
        let [x, y] = vp.to_px(extent.max_x, extent.min_y);
        assert!((f64::from(x) * s - 7016.0).abs() < 0.01, "{x}");
        assert!((f64::from(y) * s - 9933.0).abs() < 0.01, "{y}");
        assert_eq!(vp.to_px(extent.min_x, extent.max_y), [0.0, 0.0]);
        let exact = Viewport::fit(extent, 7016, 9933);
        assert_eq!(page_viewport(extent, 7016, 9933, 1.0), exact);
    }

    #[test]
    fn progress_counts_strips_and_cancel_leaves_no_file() {
        let dir = tempfile::tempdir().unwrap();
        let (s, _) = square_session(dir.path());
        for format in [
            RasterFormat::Png,
            RasterFormat::Tiff {
                compression: TiffCompression::Lzw,
            },
            RasterFormat::Jpeg { quality: 85 },
        ] {
            let options = RasterExportOptions {
                format,
                world_file: true,
                ..pixels(160, 100, 72.0)
            };
            let mut job = s.prepare_raster_export(&options).unwrap();
            job.tile = 16;
            assert_eq!(job.strips(), 7);
            let path = dir.path().join("progress.out");
            let mut seen = Vec::new();
            job.run(&path, &mut |p| {
                seen.push((p.done_rows, p.total_rows));
                true
            })
            .unwrap();
            assert_eq!(seen, (1..=7).map(|d| (d, 7)).collect::<Vec<_>>());
            for file in [&path, &path.with_extension("prj")] {
                std::fs::remove_file(file).unwrap();
            }

            let err = job.run(&path, &mut |p| p.done_rows < 1).unwrap_err();
            assert!(matches!(err, SessionError::Cancelled), "{err}");
            assert!(!path.exists(), "{format:?}: the partial file is deleted");
            assert!(!path.with_extension("prj").exists());
            let world = path.with_extension(format.world_file_extension());
            std::fs::remove_file(world).unwrap();
        }
    }

    /// A GeoTIFF carries the job's geotransform and the map CRS; a world
    /// file locates the centre of the top-left pixel.
    #[test]
    fn tiff_and_world_file_are_georeferenced() {
        let dir = tempfile::tempdir().unwrap();
        let (s, _) = square_session(dir.path());
        let path = dir.path().join("map.tif");
        let options = RasterExportOptions {
            format: RasterFormat::Tiff {
                compression: TiffCompression::Deflate,
            },
            world_file: true,
            ..pixels(160, 100, 150.0)
        };
        let job = s.prepare_raster_export(&options).unwrap();
        let written = job.run(&path, &mut no_progress()).unwrap();
        let tfw = path.with_extension("tfw");
        let prj = path.with_extension("prj");
        assert_eq!(written.files, [path.clone(), tfw.clone(), prj.clone()]);

        let info = carto_data::raster_info(&path).unwrap();
        assert_eq!((info.width, info.height, info.bands), (160, 100, 3));
        let gt = info.geo_transform.unwrap();
        let extent = job.extent();
        let px = extent.width() / 160.0;
        assert_eq!(gt, job.geo_transform());
        assert_eq!((gt[0], gt[3]), (extent.min_x, extent.max_y));
        assert!((gt[1] - px).abs() < 1e-9 * px && (gt[5] + px).abs() < 1e-9 * px);
        assert!(
            (extent.height() / 100.0 - px).abs() < 1e-9 * px,
            "square pixels"
        );
        let wkt = info.crs_wkt.unwrap();
        assert!(wkt.contains("Pseudo-Mercator"), "{wkt}");
        // ESRI WKT1, as ArcGIS writes .prj files.
        let prj = std::fs::read_to_string(&prj).unwrap();
        assert!(
            prj.starts_with("PROJCS[\"WGS_1984_Web_Mercator_Auxiliary_Sphere\""),
            "{prj}"
        );

        let numbers: Vec<f64> = std::fs::read_to_string(&tfw)
            .unwrap()
            .lines()
            .map(|l| l.parse().unwrap())
            .collect();
        assert_eq!(numbers.len(), 6);
        assert_eq!(numbers[..4], [px, 0.0, 0.0, -px]);
        assert!((numbers[4] - (extent.min_x + px / 2.0)).abs() < 1e-6 * px);
        assert!((numbers[5] - (extent.max_y - px / 2.0)).abs() < 1e-6 * px);

        // A PNG's world file is .pgw.
        let png = dir.path().join("map.png");
        let options = RasterExportOptions {
            world_file: true,
            ..pixels(160, 100, 72.0)
        };
        let written = s.export_raster(&png, &options, &mut no_progress()).unwrap();
        assert_eq!(written.files[1], png.with_extension("pgw"));
    }

    /// Bands 1–3 of a raster, read as `T`, interleaved as RGB.
    fn read_rgb<T: gdal::raster::GdalType + Copy>(path: &Path) -> (usize, usize, Vec<T>) {
        let ds = gdal::Dataset::open(path).unwrap();
        let (w, h) = ds.raster_size();
        let bands: Vec<Vec<T>> = (1..=3)
            .map(|b| {
                let band = ds.rasterband(b).unwrap();
                band.read_as::<T>((0, 0), (w, h), (w, h), None)
                    .unwrap()
                    .into_shape_and_vec()
                    .1
            })
            .collect();
        let rgb = (0..w * h)
            .flat_map(|i| [bands[0][i], bands[1][i], bands[2][i]])
            .collect();
        (w, h, rgb)
    }

    /// RGB as opaque RGBA.
    fn opaque(rgb: &[u8]) -> Vec<u8> {
        rgb.chunks_exact(3)
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect()
    }

    /// A JPEG export (#164) writes the image, `.jgw` and `.prj` without
    /// being asked: the world file is the TIFF's for the same job, and the
    /// image the PNG export within the golden threshold.
    #[test]
    fn jpeg_export_writes_its_world_file() {
        let dir = tempfile::tempdir().unwrap();
        let (s, _) = square_session(dir.path());
        let path = dir.path().join("map.jpg");
        let options = RasterExportOptions {
            format: RasterFormat::Jpeg { quality: 85 },
            ..pixels(160, 100, 150.0)
        };
        let job = s.prepare_raster_export(&options).unwrap();
        let written = job.run(&path, &mut no_progress()).unwrap();
        let jgw = path.with_extension("jgw");
        let prj = path.with_extension("prj");
        assert_eq!(written.files, [path.clone(), jgw.clone(), prj.clone()]);
        let info = carto_data::raster_info(&path).unwrap();
        assert_eq!(info.driver, "JPEG");
        assert_eq!((info.width, info.height, info.bands), (160, 100, 3));
        assert_eq!(info.band_type.as_deref(), Some("Byte"));
        assert_eq!(
            std::fs::read_to_string(&jgw).unwrap(),
            world_file_text(&job.geo_transform())
        );
        assert!(
            std::fs::read_to_string(&prj)
                .unwrap()
                .starts_with("PROJCS[")
        );

        let (w, h, rgb) = read_rgb::<u8>(&path);
        assert_eq!((w, h), (160, 100));
        let png = s
            .prepare_raster_export(&pixels(160, 100, 150.0))
            .unwrap()
            .png_bytes()
            .unwrap();
        let (_, reference) = decode_png(&png);
        let score = carto_testkit::golden::dssim(&reference, &opaque(&rgb), 160, 100);
        assert!(score < carto_testkit::golden::THRESHOLD, "dssim {score}");
    }

    /// A 16-bit GeoTIFF (#164) has `UInt16` bands, georeferenced like an
    /// 8-bit one, whose levels rounded to 8 bits are the 8-bit export's
    /// within the golden threshold.
    #[test]
    fn sixteen_bit_tiff_export_has_uint16_bands() {
        let dir = tempfile::tempdir().unwrap();
        let (s, _) = square_session(dir.path());
        let tiff = |bits: u8, name: &str| {
            let path = dir.path().join(name);
            let options = RasterExportOptions {
                format: RasterFormat::Tiff {
                    compression: TiffCompression::Deflate,
                },
                bits,
                ..pixels(160, 100, 72.0)
            };
            s.export_raster(&path, &options, &mut no_progress())
                .unwrap();
            path
        };
        let (path16, path8) = (tiff(16, "map16.tif"), tiff(8, "map8.tif"));
        let (info16, info8) = (
            carto_data::raster_info(&path16).unwrap(),
            carto_data::raster_info(&path8).unwrap(),
        );
        assert_eq!(info16.band_type.as_deref(), Some("UInt16"));
        assert_eq!(info8.band_type.as_deref(), Some("Byte"));
        assert_eq!(info16.geo_transform, info8.geo_transform);
        assert_eq!(info16.crs_wkt, info8.crs_wkt);
        let (_, _, wide) = read_rgb::<u16>(&path16);
        let (_, _, narrow) = read_rgb::<u8>(&path8);
        assert_eq!(wide[(50 * 160 + 80) * 3], 0xcfcf, "the fill, at 16 bits");
        let rounded: Vec<u8> = wide
            .iter()
            .map(|&v| ((u32::from(v) + 128) / 257) as u8)
            .collect();
        let score = carto_testkit::golden::dssim(&opaque(&narrow), &opaque(&rounded), 160, 100);
        assert!(score < carto_testkit::golden::THRESHOLD, "dssim {score}");
    }

    /// What no export can write is refused before the scene is built, with
    /// a message that says why.
    #[test]
    fn impossible_raster_exports_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let (s, _) = square_session(dir.path());
        let jpeg = |quality| RasterExportOptions {
            format: RasterFormat::Jpeg { quality },
            ..pixels(160, 100, 72.0)
        };
        let tiff = RasterFormat::Tiff {
            compression: TiffCompression::Lzw,
        };
        for (options, message) in [
            (
                RasterExportOptions {
                    background: None,
                    ..jpeg(85)
                },
                "no alpha channel",
            ),
            (
                RasterExportOptions {
                    background: Some(Color::rgba(255, 255, 255, 128)),
                    ..jpeg(85)
                },
                "no alpha channel",
            ),
            (jpeg(0), "quality must be 1 to 100"),
            (jpeg(101), "quality must be 1 to 100"),
            (
                RasterExportOptions {
                    size: ExportSize::Pixels {
                        width: 70_000,
                        height: 10,
                        dpi: 72.0,
                    },
                    ..jpeg(85)
                },
                "at most 65535 pixels",
            ),
            (
                RasterExportOptions {
                    bits: 16,
                    ..pixels(160, 100, 72.0)
                },
                "TIFF export only",
            ),
            (
                RasterExportOptions {
                    bits: 16,
                    ..jpeg(85)
                },
                "TIFF export only",
            ),
            (
                RasterExportOptions {
                    format: tiff,
                    bits: 12,
                    ..pixels(160, 100, 72.0)
                },
                "8 or 16 bits",
            ),
        ] {
            let err = s.prepare_raster_export(&options).unwrap_err().to_string();
            assert!(err.contains(message), "{options:?}: {err}");
        }
        assert!(s.prepare_raster_export(&jpeg(1)).is_ok());
        assert!(s.prepare_raster_export(&jpeg(100)).is_ok());
    }

    /// An export of another extent changes neither the view nor the
    /// history, and preparing records the scene's warnings.
    #[test]
    fn export_extent_and_warnings() {
        let dir = tempfile::tempdir().unwrap();
        let (mut s, layer) = square_session(dir.path());
        let view = s.view_extent();
        let history = (s.can_undo(), s.can_redo());
        let extent = Bbox::new(0.0, 0.0, 2e6, 1e6);
        let options = RasterExportOptions {
            extent: Some(extent),
            ..pixels(200, 100, 72.0)
        };
        let job = s.prepare_raster_export(&options).unwrap();
        assert_eq!(job.extent(), extent);
        assert_eq!(s.view_extent(), view);
        assert_eq!((s.can_undo(), s.can_redo()), history);

        let bad = r#"{"rules": [{"name": "bad", "symbol": {"layers": [
            {"type": "fill", "color": {"sql": "nope("}}]}}]}"#;
        s.set_style_json(&layer, bad).unwrap();
        s.prepare_raster_export(&pixels(160, 100, 72.0)).unwrap();
        let warnings = s.last_render_warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
    }

    /// Peak resident memory of the process, in bytes (macOS reports
    /// `ru_maxrss` in bytes).
    fn peak_rss() -> u64 {
        // SAFETY: getrusage fills the struct it is given.
        let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
        unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) };
        usage.ru_maxrss as u64
    }

    /// Export `options` at 30 000 × 20 000 px to `name`, print the time,
    /// the file size and the process's peak RSS, and return the first four
    /// bytes of the file (a TIFF's says whether it is BigTIFF).
    fn huge_export(name: &str, options: RasterExportOptions) -> [u8; 4] {
        let dir = tempfile::tempdir().unwrap();
        let (s, _) = square_session(dir.path());
        let before = peak_rss();
        let options = RasterExportOptions {
            size: pixels(30_000, 20_000, 72.0).size,
            ..options
        };
        let path = dir.path().join(name);
        let start = std::time::Instant::now();
        let written = s
            .export_raster(&path, &options, &mut no_progress())
            .unwrap();
        assert_eq!((written.width, written.height), (30_000, 20_000));
        let mb = |b: u64| b as f64 / 1e6;
        println!(
            "{name}: {:.1} s, {:.0} MB file, peak RSS {:.0} MB (before {:.0} MB)",
            start.elapsed().as_secs_f64(),
            mb(std::fs::metadata(&path).unwrap().len()),
            mb(peak_rss()),
            mb(before),
        );
        let mut magic = [0; 4];
        std::io::Read::read_exact(&mut std::fs::File::open(&path).unwrap(), &mut magic).unwrap();
        magic
    }

    /// A little-endian BigTIFF header (a classic TIFF's is `II*\0`).
    const BIG_TIFF: [u8; 4] = *b"II+\0";

    /// 30 000 × 20 000 pixels, which no single Skia surface takes (and which
    /// would be 2.4 GB in one), as a transparent PNG and an LZW GeoTIFF:
    /// memory stays at about one strip (30 000 × 2048 × 4 = 245 MB) plus a
    /// tile, and the TIFF's blocks for one strip in GDAL's cache. Measured
    /// on an M3 Max: peak RSS 351 MB for the PNG, 969 MB with the TIFF, the
    /// same (352, 929) at 30 000 × 40 000, so it does not grow with the
    /// height; with `PREDICTOR=2` (#164), 353 and 930–1010 MB. The TIFF, 2.4 GB
    /// uncompressed, is a BigTIFF: `BIGTIFF=IF_SAFER` takes one for a
    /// compressed image past 2 GB uncompressed, which could pass 4 GB.
    /// Ignored: it renders 600 M pixels twice; run it with `cargo test -p
    /// carto-session -- --ignored huge_export_is_bounded --nocapture`.
    #[test]
    #[ignore]
    fn huge_export_is_bounded() {
        let png = RasterExportOptions {
            background: None,
            ..RasterExportOptions::default()
        };
        huge_export("huge.png", png);
        let tiff = RasterExportOptions {
            format: RasterFormat::Tiff {
                compression: TiffCompression::Lzw,
            },
            ..png
        };
        assert_eq!(huge_export("huge.tif", tiff), BIG_TIFF);
        assert!(peak_rss() < 1_500_000_000, "{} bytes", peak_rss());
    }

    /// As [`huge_export_is_bounded`], a transparent 16-bit DEFLATE GeoTIFF
    /// (#164): strips of 1024 rows, 30 000 × 1024 × 8 = 245 MB as at 8
    /// bits, and the image, 4.8 GB uncompressed, is a BigTIFF. Measured on
    /// an M3 Max: peak RSS 1000 MB in 18 s (1805 MB with strips of 2048
    /// rows). Run it alone (its own process, for its own peak RSS): `cargo
    /// test -p carto-session -- --ignored --exact
    /// tests::huge_16_bit_tiff_is_bounded --nocapture`.
    #[test]
    #[ignore]
    fn huge_16_bit_tiff_is_bounded() {
        let tiff = RasterExportOptions {
            format: RasterFormat::Tiff {
                compression: TiffCompression::Deflate,
            },
            bits: 16,
            background: None,
            ..RasterExportOptions::default()
        };
        assert_eq!(huge_export("huge16.tif", tiff), BIG_TIFF);
        assert!(peak_rss() < 1_500_000_000, "{} bytes", peak_rss());
    }

    /// As [`huge_export_is_bounded`], a quality-85 JPEG (#164): one strip
    /// (245 MB) plus a tile and the encoder's one row of MCUs (30 000 × 16
    /// × 3 bytes). Measured on an M3 Max: peak RSS 356 MB in 13 s. Run it
    /// alone: `cargo test -p carto-session -- --ignored --exact
    /// tests::huge_jpeg_is_bounded --nocapture`.
    #[test]
    #[ignore]
    fn huge_jpeg_is_bounded() {
        let jpeg = RasterExportOptions {
            format: RasterFormat::Jpeg { quality: 85 },
            ..RasterExportOptions::default()
        };
        assert_eq!(huge_export("huge.jpg", jpeg)[..2], [0xff, 0xd8]);
        assert!(peak_rss() < 1_000_000_000, "{} bytes", peak_rss());
    }

    /// The Natural Earth countries in a new session, or `None` without the
    /// fixture (`make fixtures`) or the spatial extension.
    fn natural_earth_countries() -> Option<Session> {
        let file = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../testdata/natural-earth/ne_110m_admin_0_countries.geojson");
        if !file.exists() || !spatial_available() {
            eprintln!("skipped: run `make fixtures`");
            return None;
        }
        let mut s = Session::new("world");
        s.import_vector(&file, None).unwrap();
        Some(s)
    }

    /// The share of a PNG's pixels that are not white paper.
    fn inked(png: &[u8]) -> f64 {
        let (_, px) = decode_png(png);
        let n = px.len() / 4;
        let inked = px
            .chunks_exact(4)
            .filter(|p| p[..3] != [255, 255, 255])
            .count();
        inked as f64 / n as f64
    }

    #[test]
    fn suggestions_follow_the_data() {
        // No data: the world's.
        let empty = Session::new("t");
        let world = ["EPSG:8857", "ESRI:54030", "ESRI:54042"];
        let crss = |s: &Session| -> Vec<String> {
            s.suggest_crs()
                .unwrap()
                .into_iter()
                .map(|s| s.crs)
                .collect()
        };
        assert_eq!(crss(&empty), world);
        if !spatial_available() {
            return;
        }
        // Switzerland, roughly: LV95 first.
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("ch.geojson");
        std::fs::write(
            &path,
            r#"{"type": "FeatureCollection", "features": [{"type": "Feature",
            "properties": {}, "geometry": {"type": "Polygon", "coordinates":
            [[[5.96, 45.82], [10.49, 45.82], [10.49, 47.80], [5.96, 47.80], [5.96, 45.82]]]}}]}"#,
        )
        .unwrap();
        let mut ch = Session::new("ch");
        ch.import_vector(&path, None).unwrap();
        assert_eq!(crss(&ch)[0], "EPSG:2056");
        // The suggestion does not depend on the map's CRS.
        ch.set_crs("EPSG:8857").unwrap();
        assert_eq!(crss(&ch)[0], "EPSG:2056");

        if let Some(ne) = natural_earth_countries() {
            assert_eq!(crss(&ne)[0], "EPSG:8857");
        }
    }

    #[test]
    fn previews_change_nothing() {
        let Some(mut s) = natural_earth_countries() else {
            return;
        };
        s.zoom_to_all().unwrap();
        let before = s.project_json().unwrap();
        let (undo, builds) = (s.can_undo(), s.scene_builds());
        s.render_png(64, 40).unwrap();
        let warnings = s.last_render_warnings();

        let start = std::time::Instant::now();
        let png = s.preview_in_crs("EPSG:8857", 240, 150).unwrap();
        println!("Equal Earth preview: {:?}", start.elapsed());
        let (width, px) = decode_png(&png);
        assert_eq!((width, px.len()), (240, 240 * 150 * 4));
        let land = inked(&png);
        assert!(land > 0.1, "{land}");
        let laea = "+proj=laea +lat_0=45 +lon_0=10 +datum=WGS84 +units=m";
        let png = s.preview_in_crs(laea, 480, 300).unwrap();
        assert_eq!(decode_png(&png).0, 480);
        let land = inked(&png);
        assert!(land > 0.1, "{land}");

        for bad in ["EPSG:999999", "nonsense", "EPSGA:4326"] {
            let err = s.preview_in_crs(bad, 240, 150).unwrap_err();
            assert!(
                matches!(err, SessionError::Data(DataError::InvalidCrs { .. })),
                "{bad}: {err:?}"
            );
        }
        assert!(s.preview_in_crs("EPSG:8857", 0, 150).is_err());

        assert_eq!(s.project_json().unwrap(), before);
        assert_eq!(s.crs(), "EPSG:3857");
        assert_eq!((s.can_undo(), s.scene_builds()), (undo, builds));
        assert_eq!(s.last_render_warnings(), warnings);
    }

    /// Without data a preview shows the projected globe's frame: blank paper
    /// of the asked size, from a scratch database.
    #[test]
    fn a_preview_without_data_is_the_paper() {
        if !spatial_available() {
            return;
        }
        let s = Session::new("t");
        let png = s.preview_in_crs("EPSG:3031", 120, 80).unwrap();
        assert_eq!(decode_png(&png).0, 120);
        assert!(s.database().is_none(), "no database is kept");
    }

    // Raster layers (#212) --------------------------------------------------

    use carto_data::raster::test_rasters::{write_gradient, write_rgb};

    /// The gradient (0°–32° E and N, its top-left 2° nodata) in a fresh
    /// session; the session and the layer id.
    fn raster_session(dir: &Path) -> (Session, String) {
        let path = dir.join("dem.tif");
        write_gradient(&path);
        let mut s = Session::new("rasters");
        let layer = s.import_raster(&path, None).unwrap();
        (s, layer.id)
    }

    /// An import adds the layer and frames the view on it as one undo step;
    /// the style defaults by band count; save and reopen keeps both.
    #[test]
    fn remote_raster_import_reads_extensionless_urls_and_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("rgb.tif");
        carto_data::raster::test_rasters::write_rgb(&file);
        let bytes = std::fs::read(&file).unwrap();
        let server = carto_testkit::tiles::TileServer::start(move |path| {
            (path == "/cog?token=example").then(|| ("image/tiff", bytes.clone()))
        });
        let url = server.url("/cog?token=example");
        let mut session = Session::new("remote");
        let layer = session.import_file(Path::new(&url), None).unwrap();
        assert_eq!(layer.kind, "raster");
        assert_eq!(
            layer.name, "cog",
            "query tokens are not used as the display name"
        );
        assert_eq!(session.undo_label(), Some("Import “cog”"));
        let png = session.render_png(80, 60).unwrap();
        assert!(!png.is_empty());
        assert!(session.last_render_warnings().is_empty());
        let package = dir.path().join("remote.bcarto");
        session.save_package(&package).unwrap();
        let reopened = Session::open_package(&package).unwrap();
        let LayerKind::Raster { source, .. } = &reopened.project.layers[0].kind else {
            panic!("raster")
        };
        assert_eq!(source.file_path(), Some(Path::new(&url)));
        assert!(!reopened.render_png(80, 60).unwrap().is_empty());
        session.undo().unwrap();
        assert!(session.project.layers.is_empty());
        let error = session
            .import_raster(Path::new(&server.url("/missing")), None)
            .unwrap_err();
        assert!(error.to_string().contains("404"), "{error}");
        assert!(session.project.layers.is_empty());
    }

    #[test]
    fn prepared_raster_import_uses_the_current_map_crs() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rgb.tif");
        carto_data::raster::test_rasters::write_rgb(&path);
        let prepared = prepare_raster_import(&path).unwrap();
        let mut session = Session::new("prepared");
        session.set_crs("EPSG:4326").unwrap();
        session.import_prepared_raster(prepared, None).unwrap();
        let extent = session.project.view.extent;
        assert!(
            extent.min_x >= -190.0 && extent.max_x <= 190.0,
            "{extent:?}"
        );
        session.undo().unwrap();
        assert!(session.project.layers.is_empty());
    }

    #[test]
    fn import_raster_adds_a_layer_as_one_undo_step() {
        let dir = tempfile::tempdir().unwrap();
        let (mut s, id) = raster_session(dir.path());
        let layer = s.layer(&id).unwrap();
        assert_eq!(
            (layer.name.as_str(), layer.kind.as_str()),
            ("dem", "raster")
        );
        assert_eq!(s.raster_style(&id).unwrap(), RasterStyle::default());
        // The view is the raster in Web Mercator, padded.
        let view = s.view_extent();
        assert!(view.min_x < 0.0 && view.max_x > 3_562_223.0, "{view:?}");
        assert!(view.min_y < 0.0 && view.max_y > 3_763_310.0, "{view:?}");
        assert_eq!(s.undo().unwrap().as_deref(), Some("Import “dem”"));
        assert!(s.list_layers().is_empty());
        s.redo().unwrap();

        let rgb = dir.path().join("rgb.tif");
        write_rgb(&rgb);
        let rgb = s.import_raster(&rgb, Some("Imagery")).unwrap();
        assert_eq!(rgb.name, "Imagery");
        assert_eq!(
            s.raster_style(&rgb.id).unwrap(),
            RasterStyle::default_for(3, None)
        );

        let package = dir.path().join("r.bcarto");
        s.save_package(&package).unwrap();
        let reopened = Session::open_package(&package).unwrap();
        assert_eq!(reopened.project().layers, s.project().layers);
        let LayerKind::Raster { source, .. } = &reopened.project().layers[0].kind else {
            panic!("a raster layer");
        };
        assert!(source.file_path().unwrap().is_absolute());

        let err = s
            .import_raster(&dir.path().join("missing.tif"), None)
            .unwrap_err()
            .to_string();
        assert!(err.starts_with("could not read "), "{err}");
        assert!(err.contains("missing.tif"), "{err}");
        let err = s.describe_layer(&id).unwrap_err();
        assert!(matches!(err, SessionError::NotVectorLayer(_)), "{err}");
    }

    /// `file_kind` tells a raster from a vector file and from neither;
    /// `import_file` adds each through its importer; `layer_raster_info`
    /// reads a raster layer's bands and refuses other layers.
    #[test]
    fn import_file_routes_by_file_kind() {
        let dir = tempfile::tempdir().unwrap();
        let tif = dir.path().join("dem.tif");
        write_gradient(&tif);
        let rgb = dir.path().join("rgb.tif");
        write_rgb(&rgb);
        let geojson = dir.path().join("pt.geojson");
        std::fs::write(
            &geojson,
            r#"{"type": "FeatureCollection", "features": [{"type": "Feature",
            "properties": {}, "geometry": {"type": "Point", "coordinates": [1, 2]}}]}"#,
        )
        .unwrap();
        let missing = dir.path().join("none.tif");
        let calls = carto_data::vector_info_calls();
        assert_eq!(file_kind(&tif), FileKind::Raster);
        assert_eq!(file_kind(&geojson), FileKind::Vector);
        assert_eq!(file_kind(&missing), FileKind::Unknown);
        assert_eq!(
            carto_data::vector_info_calls(),
            calls,
            "file_kind counts no features"
        );

        let mut s = Session::new("t");
        let dem = s.import_file(&tif, None).unwrap();
        assert_eq!(dem.kind, "raster");
        assert_eq!(s.layer_raster_info(&dem.id).unwrap().bands, 1);
        let image = s.import_file(&rgb, Some("Imagery")).unwrap();
        assert_eq!(s.layer_raster_info(&image.id).unwrap().bands, 3);
        assert!(s.import_file(&missing, None).is_err());
        if spatial_available() {
            let calls = carto_data::vector_info_calls();
            let points = s.import_file(&geojson, None).unwrap();
            assert_eq!(
                carto_data::vector_info_calls(),
                calls,
                "routing a vector import must not count its features"
            );
            assert_eq!(points.kind, "vector");
            let err = s.layer_raster_info(&points.id).unwrap_err();
            assert!(matches!(err, SessionError::NotRasterLayer(_)), "{err}");
        }
        assert!(s.layer_raster_info("nope").is_err());
    }

    /// `zoom_to_all` frames the raster and a vector layer together.
    #[test]
    fn zoom_to_all_frames_rasters_and_vectors() {
        let dir = tempfile::tempdir().unwrap();
        let (mut s, _) = raster_session(dir.path());
        let square = dir.path().join("square.geojson");
        std::fs::write(&square, SQUARE).unwrap();
        s.import_vector(&square, None).unwrap();
        s.set_view_extent(Bbox::new(0.0, 0.0, 1.0, 1.0)).unwrap();
        assert!(s.zoom_to_all().unwrap());
        let view = s.view_extent();
        // The square reaches 10° W and S, the raster 32° E and N.
        assert!(
            view.min_x < -1_113_194.0 && view.min_y < -1_118_889.0,
            "{view:?}"
        );
        assert!(
            view.max_x > 3_562_223.0 && view.max_y > 3_763_310.0,
            "{view:?}"
        );
        // A new CRS frames them too.
        assert!(s.set_crs("EPSG:4326").unwrap());
        let view = s.view_extent();
        assert!(view.min_x < -10.0 && view.max_x > 32.0, "{view:?}");
    }

    /// Concurrent source/style changes or locking cannot apply a stale preparation.
    #[test]
    fn prepared_raster_style_refuses_changes_during_metadata_read() {
        for changed in ["source", "package", "cache", "style", "locked"] {
            let dir = tempfile::tempdir().unwrap();
            let (mut session, id) = raster_session(dir.path());
            let original = session.raster_style(&id).unwrap();
            let mut style = original.clone();
            style.resampling = carto_core::Resampling::Nearest;
            let prepared = session
                .raster_source_snapshot(&id)
                .unwrap()
                .prepare_style(style)
                .unwrap();
            match changed {
                "source" => {
                    let LayerKind::Raster { source, .. } = &mut session.project.layers[0].kind
                    else {
                        panic!("raster")
                    };
                    *source = RasterSource::File {
                        path: dir.path().join("replacement.tif"),
                        managed: None,
                    };
                }
                "package" => session.package_dir = Some(dir.path().join("elsewhere.bcarto")),
                "cache" => session.set_tile_cache_directory(Some(dir.path().join("saved.bcarto"))),
                "style" => {
                    let mut another = original;
                    another.resampling = carto_core::Resampling::Cubic;
                    session.set_raster_style(&id, another).unwrap();
                }
                "locked" => {
                    session.set_layer_locked(&id, true).unwrap();
                }
                _ => unreachable!(),
            }
            let before = session.project.clone();
            let undo = session.undo_label().map(str::to_owned);
            let error = session
                .apply_prepared_raster_style(&id, prepared)
                .unwrap_err()
                .to_string();
            assert!(
                error.contains("changed") || error.contains("locked"),
                "{error}"
            );
            assert_eq!(session.project, before, "{changed}");
            assert_eq!(session.undo_label(), undo.as_deref(), "{changed}");
        }
    }

    /// The raster style is one undo step, validated against the raster,
    /// refused when locked, and `false` when unchanged; the style JSON
    /// commands serve it.
    /// The hit-test on the conformance square (#327): a point inside and
    /// outside it, a rectangle across its corner, in the map CRS.
    #[test]
    fn features_at_finds_the_square_by_point_and_rect() {
        let (s, _dir, layer) = crate::capabilities::conformance::session_with_layer();
        let square = s.features_extent(&layer, &[0]).unwrap().unwrap();
        let (w, h) = (square.width(), square.height());
        let found = |probe| s.features_at(None, probe, 10).unwrap();
        let hit = FeatureHits {
            features: vec![FeatureRef {
                layer_id: layer.clone(),
                feature_id: 0,
            }],
            truncated: false,
        };
        let inside = FeatureProbe::Point {
            x: square.min_x + w / 2.0,
            y: square.min_y + h / 2.0,
            tolerance: 0.0,
        };
        assert_eq!(found(inside), hit);
        let outside = FeatureProbe::Point {
            x: square.max_x + w,
            y: square.max_y + h,
            tolerance: 0.0,
        };
        assert_eq!(found(outside), FeatureHits::default());
        let near = FeatureProbe::Point {
            x: square.max_x + w,
            y: square.max_y,
            tolerance: 1.5 * w,
        };
        assert_eq!(found(near), hit);
        let corner = FeatureProbe::Rect(Bbox::new(
            square.max_x - w / 4.0,
            square.max_y - h / 4.0,
            square.max_x + w,
            square.max_y + h,
        ));
        assert_eq!(found(corner), hit);
        assert_eq!(
            s.features_at(Some(std::slice::from_ref(&layer)), corner, 10)
                .unwrap(),
            hit
        );
        let away = FeatureProbe::Rect(Bbox::new(
            square.max_x + w,
            square.max_y + h,
            square.max_x + 2.0 * w,
            square.max_y + 2.0 * h,
        ));
        assert_eq!(found(away), FeatureHits::default());
        // A limit of zero still says whether anything was there.
        let none = s.features_at(None, inside, 0).unwrap();
        assert!(none.features.is_empty() && none.truncated);
        assert!(matches!(
            s.features_at(
                Some(&["3f0c1b2a-0000-4000-8000-000000000001".into()]),
                inside,
                10
            ),
            Err(SessionError::LayerNotFound(_))
        ));
    }

    #[test]
    fn raster_styles_change_as_one_undo_step() {
        let dir = tempfile::tempdir().unwrap();
        let (mut s, id) = raster_session(dir.path());
        let hyps = RasterStyle {
            bands: carto_core::BandStyle::SingleBand {
                band: 1,
                ramp: carto_core::RampSpec::Named("hypsometric".into()),
                min: Some(0.0),
                max: Some(400.0),
                interpolate: true,
            },
            ..RasterStyle::default()
        };
        assert!(s.set_raster_style(&id, hyps.clone()).unwrap());
        assert!(!s.set_raster_style(&id, hyps.clone()).unwrap());
        assert_eq!(s.raster_style(&id).unwrap(), hyps);
        assert_eq!(s.undo().unwrap().as_deref(), Some("Change style"));
        assert_eq!(s.raster_style(&id).unwrap(), RasterStyle::default());

        let json =
            r#"{"bands":{"type":"single_band","band":1,"ramp":"hypsometric","min":0,"max":400}}"#;
        assert!(s.set_style_json(&id, json).unwrap());
        assert_eq!(s.raster_style(&id).unwrap(), hyps);
        assert_eq!(
            RasterStyle::from_json(&s.style_json(&id).unwrap()).unwrap(),
            hyps
        );
        let err = s
            .set_style_json(&id, r#"{"bands":{"type":"single_band","band":2}}"#)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("band 2 does not exist: the raster has 1"),
            "{err}"
        );
        let err = s
            .set_style_json(&id, r#"{"rules": []}"#)
            .unwrap_err()
            .to_string();
        assert!(err.contains("invalid style JSON"), "{err}");

        s.set_layer_locked(&id, true).unwrap();
        assert!(matches!(
            s.set_raster_style(&id, RasterStyle::default()),
            Err(SessionError::Locked(_))
        ));
        let square = dir.path().join("square.geojson");
        std::fs::write(&square, SQUARE).unwrap();
        let vector = s.import_vector(&square, None).unwrap();
        assert!(matches!(
            s.raster_style(&vector.id),
            Err(SessionError::NotRasterLayer(_))
        ));
        assert!(s.style_json(&vector.id).unwrap().contains("rules"));
    }

    /// Rendered, the raster draws through viridis; on a transparent export
    /// its nodata corner has alpha 0. An unreadable raster renders with a
    /// warning.
    #[test]
    fn rasters_render_and_nodata_is_transparent() {
        let dir = tempfile::tempdir().unwrap();
        let (mut s, id) = raster_session(dir.path());
        // Exactly the raster, 320 × 320 points: 10 points a degree.
        let options = RasterExportOptions {
            size: ExportSize::Pixels {
                width: 320,
                height: 320,
                dpi: 72.0,
            },
            background: None,
            extent: Some(Bbox::new(0.0, 0.0, 32.0, 32.0)),
            ..RasterExportOptions::default()
        };
        s.set_crs("EPSG:4326").unwrap();
        let job = s.prepare_raster_export(&options).unwrap();
        assert!(s.last_render_warnings().is_empty());
        let (width, px) = decode_png(&job.png_bytes().unwrap());
        assert_eq!(width, 320);
        // The top-left 2° are nodata; east of them, the gradient's lowest.
        assert_eq!(pixel(&px, 320, 5, 5)[3], 0, "nodata is transparent");
        let low = pixel(&px, 320, 22, 1);
        let high = pixel(&px, 320, 315, 315);
        assert_eq!((low[3], high[3]), (255, 255));
        let viridis = &carto_core::library::ramp("viridis").unwrap().stops;
        let near = |p: [u8; 4], c: carto_core::Color| {
            (i32::from(p[0]) - i32::from(c.r)).abs() <= 12
                && (i32::from(p[1]) - i32::from(c.g)).abs() <= 12
                && (i32::from(p[2]) - i32::from(c.b)).abs() <= 12
        };
        assert!(near(low, viridis[0]), "{low:?}");
        assert!(near(high, viridis[8]), "{high:?}");

        // The raster moved away: the render warns and still succeeds.
        std::fs::rename(dir.path().join("dem.tif"), dir.path().join("moved.tif")).unwrap();
        s.render_png(64, 64).unwrap();
        let warnings = s.last_render_warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].starts_with("layer “dem”: could not read "),
            "{warnings:?}"
        );
        let _ = id;
    }

    /// The rows of `pop_squares` by feature id, without the geometry.
    fn pop_rows(s: &Session) -> Vec<String> {
        s.database()
            .unwrap()
            .query_json("SELECT rowid AS fid, * EXCLUDE (geom) FROM pop_squares ORDER BY rowid")
            .unwrap()
    }

    fn column_types(s: &Session, id: &str) -> Vec<(String, String)> {
        s.describe_layer(id)
            .unwrap()
            .columns
            .into_iter()
            .map(|c| (c.name, c.data_type))
            .collect()
    }

    fn undo_tables(s: &Session) -> Vec<String> {
        s.database()
            .unwrap()
            .list_tables()
            .unwrap()
            .into_iter()
            .map(|t| t.name)
            .filter(|t| t.starts_with(UNDO_TABLE_PREFIX))
            .collect()
    }

    /// Joined values are immediately available to the SQL style query.
    #[test]
    fn joined_columns_feed_rendered_styles() {
        if !spatial_available() {
            return;
        }
        let (mut s, id, tmp) = pop_session();
        let csv = tmp.path().join("hdi.csv");
        std::fs::write(&csv, "name,hdi\nA,0.5\nB,1.0\n").unwrap();
        s.join_table(&id, &csv, "name", "name", None, None).unwrap();
        let style = fill_style(
            serde_json::json!({"sql": "color_ramp('viridis', hdi)"}),
            None,
        );
        s.set_style_json(&id, &style).unwrap();
        assert_eq!(centres(&s), (rgb("#21908c"), rgb("#fde725")));
        assert!(s.last_render_warnings().is_empty());
        s.undo().unwrap();
        s.undo().unwrap();
        assert!(!column_types(&s, &id).iter().any(|(name, _)| name == "hdi"));
    }

    /// The acceptance case of #203 on two features: a column computed from
    /// the data, which a style's SQL then uses, undone and redone.
    #[test]
    fn an_added_column_feeds_the_style_and_undoes() {
        if !spatial_available() {
            return;
        }
        let (mut s, id, _tmp) = pop_session();
        let fids: Vec<String> = s
            .database()
            .unwrap()
            .query_json("SELECT rowid AS fid FROM pop_squares ORDER BY rowid")
            .unwrap();
        s.add_column(&id, "density", None, "pop / ST_Area(geom)")
            .unwrap();
        assert_eq!(s.undo_label(), Some("Add column “density”"));
        assert_eq!(
            column_types(&s, &id).last().unwrap(),
            &("density".to_string(), "DOUBLE".to_string())
        );
        // Each square is 18° × 20°: densities 10 / 360 and 20 / 360, which
        // `* 18` puts at the middle and the end of viridis.
        let style = fill_style(
            serde_json::json!({"sql": "color_ramp('viridis', density * 18)"}),
            None,
        );
        s.set_style_json(&id, &style).unwrap();
        assert_eq!(centres(&s), (rgb("#21908c"), rgb("#fde725")));
        assert!(s.last_render_warnings().is_empty());
        assert_eq!(
            s.database()
                .unwrap()
                .query_json("SELECT rowid AS fid FROM pop_squares ORDER BY rowid")
                .unwrap(),
            fids,
            "feature ids are kept"
        );

        // Undo the style, then the column: the style SQL no longer binds.
        s.undo().unwrap();
        assert_eq!(s.undo().unwrap().as_deref(), Some("Add column “density”"));
        assert!(!column_types(&s, &id).iter().any(|(n, _)| n == "density"));
        s.redo().unwrap();
        s.redo().unwrap();
        assert_eq!(centres(&s), (rgb("#21908c"), rgb("#fde725")));
        s.undo().unwrap();
        s.undo().unwrap();
        s.redo().unwrap();
        assert!(s.check_column_expr(&id, "density * 2").unwrap().is_none());
        // The style macros are there; the render parameters are not.
        assert_eq!(
            s.check_column_expr(&id, "color_ramp('viridis', density * 18)")
                .unwrap(),
            None
        );
        let unbound = s.check_column_expr(&id, "scale_denominator").unwrap();
        assert!(
            unbound
                .as_deref()
                .is_some_and(|m| m.contains("Binder Error")),
            "{unbound:?}"
        );
        assert!(
            s.check_style_sql(&id, StyleSqlKind::Number, "density")
                .unwrap()
                .is_none()
        );

        // A given type casts; a NULL expression makes text.
        s.add_column(&id, "pop2", Some("decimal(6, 1)"), "pop / 3")
            .unwrap();
        s.add_column(&id, "note", None, "NULL").unwrap();
        let types = column_types(&s, &id);
        assert_eq!(
            types[types.len() - 2..],
            [
                ("pop2".to_string(), "DECIMAL(6,1)".to_string()),
                ("note".to_string(), "VARCHAR".to_string())
            ]
        );
        assert_eq!(
            pop_rows(&s)[0],
            r#"{"fid":0,"name":"A","pop":10,"density":0.027777777777777776,"pop2":3.3,"note":null}"#
        );
    }

    /// Recomputing a column undoes to exactly the old values, and dropping
    /// one undoes to the column with its values; the backup tables that
    /// hold them live while the step is done, and go when it is undone or
    /// leaves the history.
    #[test]
    fn set_and_drop_column_undo_to_the_old_values() {
        if !spatial_available() {
            return;
        }
        let (mut s, id, _tmp) = pop_session();
        let before = pop_rows(&s);
        s.set_column(&id, "POP", "pop * 1.5 + 0.4").unwrap();
        assert_eq!(s.undo_label(), Some("Recompute column “pop”"));
        // Cast back to the column's INTEGER.
        assert_eq!(
            pop_rows(&s),
            [
                r#"{"fid":0,"name":"A","pop":15}"#,
                r#"{"fid":1,"name":"B","pop":30}"#
            ]
        );
        assert_eq!(undo_tables(&s).len(), 1);
        s.undo().unwrap();
        assert_eq!(pop_rows(&s), before);
        assert!(undo_tables(&s).is_empty());
        s.redo().unwrap();
        assert_eq!(undo_tables(&s).len(), 1);

        s.drop_column(&id, "name").unwrap();
        assert_eq!(s.undo_label(), Some("Delete column “name”"));
        assert_eq!(undo_tables(&s).len(), 2);
        assert_eq!(
            pop_rows(&s),
            [r#"{"fid":0,"pop":15}"#, r#"{"fid":1,"pop":30}"#]
        );
        s.undo().unwrap();
        s.undo().unwrap();
        assert_eq!(
            column_types(&s, &id),
            [
                ("pop".to_string(), "INTEGER".to_string()),
                ("geom".to_string(), "GEOMETRY('EPSG:4326')".to_string()),
                ("name".to_string(), "VARCHAR".to_string()),
            ]
        );
        assert!(undo_tables(&s).is_empty());
        let restored = s
            .database()
            .unwrap()
            .query_json("SELECT rowid AS fid, name, pop FROM pop_squares ORDER BY rowid")
            .unwrap();
        assert_eq!(restored, before);

        // A redone step whose redo is then dropped from the history drops
        // its backup with it: redo, undo again, and make a new edit.
        s.redo().unwrap();
        assert_eq!(undo_tables(&s).len(), 1);
        s.add_column(&id, "x", None, "1").unwrap();
        assert_eq!(undo_tables(&s).len(), 1, "the redone step stays");
        s.undo().unwrap();
        s.undo().unwrap();
        s.rename_layer(&id, "Renamed").unwrap();
        assert!(undo_tables(&s).is_empty());
    }

    /// Everything is checked before anything runs, in order: the layer and
    /// its lock, the name, the expression, the type. A refusal records
    /// nothing.
    #[test]
    fn field_calculator_refusals_come_in_order_and_record_nothing() {
        if !spatial_available() {
            return;
        }
        let (mut s, id, _tmp) = pop_session();
        let before = pop_rows(&s);
        let label = s.undo_label().map(str::to_string);
        let error = |r: Result<(), SessionError>| r.unwrap_err().to_string();

        s.set_layer_locked(&id, true).unwrap();
        let locked = error(s.add_column(&id, "bad-name", Some("NOPE"), "nope"));
        assert!(locked.contains("is locked"), "{locked}");
        assert!(error(s.set_column(&id, "pop", "1")).contains("is locked"));
        assert!(error(s.drop_column(&id, "pop")).contains("is locked"));
        s.undo().unwrap();

        for (name, data_type, expr, expected) in [
            ("bad-name", Some("NOPE"), "nope", "is not a column name"),
            ("  ", None, "1", "a column needs a name"),
            ("Pop", None, "1", "already has a column “pop”"),
            ("rowid", None, "1", "is the name of the features' ids"),
            ("__carto_geom", None, "1", "reserved prefix “__carto_”"),
            (" __CaRtO_undo_1 ", None, "1", "reserved prefix “__carto_”"),
            (
                " RowID ",
                None,
                "1",
                "“RowID” is the name of the features' ids",
            ),
            (
                "ok",
                Some("NOPE"),
                "nope",
                "Referenced column \"nope\" not found",
            ),
            ("ok", Some("NOPE"), "1), (2", "must give one value"),
            ("ok", Some("NOPE"), "pop", "invalid type “NOPE”"),
            ("ok", Some("INT; DROP TABLE x"), "pop", "is not a type name"),
            ("ok", None, "scale_denominator", "scale_denominator"),
        ] {
            let message = error(s.add_column(&id, name, data_type, expr));
            assert!(message.contains(expected), "{name} {expr}: {message}");
        }
        for (column, expected) in [
            ("geom", "is the layer's geometry column"),
            ("missing", "has no column “missing”"),
        ] {
            assert!(error(s.set_column(&id, column, "1")).contains(expected));
            assert!(error(s.drop_column(&id, column)).contains(expected));
        }
        assert!(error(s.set_column(&id, "pop", "no_such")).contains("Binder Error"));
        // Fails while running, for B only: the transaction rolls back.
        let failing = "CASE WHEN name = 'B' THEN CAST(name AS INTEGER) ELSE 1 END";
        assert!(error(s.add_column(&id, "n", None, failing)).contains("Conversion Error"));
        assert!(error(s.set_column(&id, "pop", failing)).contains("Conversion Error"));
        let group = s.group_layers(std::slice::from_ref(&id), "G").unwrap();
        assert!(matches!(
            s.add_column(&group.id, "x", None, "1"),
            Err(SessionError::NotVectorLayer(_))
        ));
        s.undo().unwrap();

        assert_eq!(pop_rows(&s), before);
        assert_eq!(s.undo_label().map(str::to_string), label);
        assert!(undo_tables(&s).is_empty());
    }

    #[test]
    fn nested_field_calculations_preserve_data_ids_schema_and_history() {
        if !spatial_available() {
            return;
        }
        for (data_type, value) in [
            ("INTEGER[]", "[7, 8]"),
            ("INTEGER[2]", "[7, 8]::INTEGER[2]"),
            ("STRUCT(values INTEGER[])", "{'values': [7, 8]}"),
            ("MAP(VARCHAR, INTEGER)", "MAP {'a': 7}"),
            ("UNION(i INTEGER, s VARCHAR)", "union_value(i := 7)"),
            ("VARIANT", "{'values': [7, 8]}::VARIANT"),
            ("GEOMETRY", "ST_Point(7, 8)"),
        ] {
            let (mut s, id, _tmp) = pop_session();
            s.database()
                .unwrap()
                .execute_batch(&format!(
                    "ALTER TABLE pop_squares ADD COLUMN nested {data_type} DEFAULT ({value});"
                ))
                .unwrap();
            let rows = |s: &Session| {
                s.database()
                    .unwrap()
                    .query_json(
                        "SELECT rowid AS fid, name, pop, CAST(nested AS VARCHAR) AS nested \
                 FROM pop_squares ORDER BY rowid",
                    )
                    .unwrap()
            };
            let before = rows(&s);
            let schema = column_types(&s, &id);
            let undo = s.undo_label().map(str::to_owned);
            let redo = s.redo_label().map(str::to_owned);
            let snapshots = s.database().unwrap().list_tables().unwrap();
            let commands = [
                s.add_column(&id, "derived", None, "nested"),
                s.add_column(&id, "derived", Some(data_type), value),
                s.set_column(&id, "nested", "NULL"),
                s.drop_column(&id, "nested"),
            ];
            for result in commands {
                let error = result.unwrap_err().to_string();
                assert!(
                    error.contains("preserving feature IDs"),
                    "{data_type}: {error}"
                );
            }
            assert_eq!(rows(&s), before, "{data_type}");
            assert_eq!(column_types(&s, &id), schema, "{data_type}");
            assert_eq!(s.undo_label(), undo.as_deref());
            assert_eq!(s.redo_label(), redo.as_deref());
            assert_eq!(s.database().unwrap().list_tables().unwrap(), snapshots);
            assert!(undo_tables(&s).is_empty());

            // The expression itself can be nested when the stored target is
            // explicitly scalar; undo and redo still keep the original IDs.
            s.add_column(&id, "derived", Some("VARCHAR"), "nested")
                .unwrap();
            s.set_column(&id, "derived", "'text'").unwrap();
            s.undo().unwrap();
            s.undo().unwrap();
            assert_eq!(rows(&s), before);
            s.redo().unwrap();
            s.redo().unwrap();
            assert_eq!(rows(&s), before);
        }
    }

    /// An imported column named `rowid` shadows DuckDB's feature ids, so
    /// the field calculator neither recomputes nor drops it: undo restores
    /// values by feature id.
    #[test]
    fn a_column_named_rowid_is_refused() {
        if !spatial_available() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("shadow.geojson");
        std::fs::write(
            &path,
            r#"{"type": "FeatureCollection", "features": [
                {"type": "Feature", "properties": {"rowid": 7, "name": "A"},
                 "geometry": {"type": "Point", "coordinates": [0, 0]}}
            ]}"#,
        )
        .unwrap();
        let mut s = Session::new("shadow");
        let id = s.import_vector(&path, None).unwrap().id;
        let label = s.undo_label().map(str::to_string);
        for name in ["rowid", "ROWID"] {
            let set = s.set_column(&id, name, "1").unwrap_err().to_string();
            assert!(set.contains("is the name of the features' ids"), "{set}");
            let drop = s.drop_column(&id, name).unwrap_err().to_string();
            assert!(drop.contains("is the name of the features' ids"), "{drop}");
        }
        assert_eq!(s.undo_label().map(str::to_string), label);
    }

    /// The field calculator beside generalization (#11) and the attribute
    /// table (#202). Zoomed out, the squares are read from a generalized
    /// copy that holds only feature ids and simplified geometry, joined to
    /// the table by `rowid`: the data commands never change the geometry
    /// and keep the ids, so the copy stays valid through an added,
    /// recomputed and dropped column and their undo, and the style reads
    /// the new column through it. `query_table` sees each column come and
    /// go.
    #[test]
    fn data_commands_keep_generalized_copies_and_the_table_view_in_step() {
        if !spatial_available() {
            return;
        }
        let (mut s, id, _tmp) = pop_session();
        let copies = |s: &Session| -> Vec<String> {
            s.database()
                .unwrap()
                .query_json(
                    "SELECT table_name FROM duckdb_tables() \
                     WHERE starts_with(table_name, 'pop_squares__gen') ORDER BY 1",
                )
                .unwrap()
        };
        // Every copy holds exactly the table's feature ids.
        let copies_match = |s: &Session| {
            let db = s.database().unwrap();
            for copy in copies(s) {
                let name: serde_json::Value = serde_json::from_str(&copy).unwrap();
                let name = name["table_name"].as_str().unwrap();
                let counts: Vec<String> = db
                    .query_json(&format!(
                        "SELECT (SELECT count(*) FROM \"{name}\") AS copy, \
                         (SELECT count(*) FROM pop_squares \
                          JOIN \"{name}\" AS g USING (rowid)) AS joined"
                    ))
                    .unwrap();
                assert_eq!(counts, [r#"{"copy":2,"joined":2}"#], "{name}");
            }
        };
        let columns = |s: &Session| -> Vec<String> {
            s.query_table(&id, &TableQuery::default())
                .unwrap()
                .columns
                .into_iter()
                .map(|c| c.name)
                .collect()
        };
        let style = fill_style(
            serde_json::json!({"sql": "color_ramp('viridis', pop / 20)"}),
            None,
        );
        s.set_style_json(&id, &style).unwrap();
        let before = centres(&s);
        let made = copies(&s);
        assert!(!made.is_empty(), "the world view reads a generalized copy");

        s.add_column(&id, "density", None, "pop / ST_Area(geom)")
            .unwrap();
        assert_eq!(columns(&s), ["name", "pop", "density"]);
        let style = fill_style(
            serde_json::json!({"sql": "color_ramp('viridis', density * 18)"}),
            None,
        );
        s.set_style_json(&id, &style).unwrap();
        assert_eq!(centres(&s), (rgb("#21908c"), rgb("#fde725")));
        assert!(s.last_render_warnings().is_empty());
        assert_eq!(copies(&s), made, "the copies are reused, not remade");
        copies_match(&s);

        // Recomputed: the new values are drawn through the same copy.
        s.set_column(&id, "density", "(1 - pop / ST_Area(geom) * 18) / 18")
            .unwrap();
        assert_eq!(centres(&s), (rgb("#21908c"), rgb("#440154")));
        let page = s.query_table(&id, &TableQuery::default()).unwrap();
        assert_eq!(page.rows.len(), 2);
        assert!(
            matches!(page.rows[1].cells[2], CellValue::Real(v) if v.abs() < 1e-9),
            "{:?}",
            page.rows[1].cells
        );
        copies_match(&s);

        // Dropped and undone, step by step.
        s.undo().unwrap(); // the recompute
        s.undo().unwrap(); // the style
        s.drop_column(&id, "density").unwrap();
        assert_eq!(columns(&s), ["name", "pop"]);
        s.undo().unwrap();
        assert_eq!(columns(&s), ["name", "pop", "density"]);
        s.undo().unwrap(); // the added column
        assert_eq!(columns(&s), ["name", "pop"]);
        assert_eq!(centres(&s), before);
        assert_eq!(copies(&s), made);
        copies_match(&s);
    }

    /// The injection case: an expression that closes the query and starts
    /// another is refused by DuckDB's parser, and nothing of it runs.
    #[test]
    fn a_smuggled_statement_is_refused_before_anything_runs() {
        if !spatial_available() {
            return;
        }
        let (mut s, id, _tmp) = pop_session();
        let smuggled = "1); DROP TABLE pop_squares; SELECT (1";
        assert_eq!(
            s.check_column_expr(&id, smuggled).unwrap().as_deref(),
            Some("Multiple statements provided")
        );
        let db = s.database().unwrap().try_clone().unwrap();
        let (result, ran) = db
            .statements_run_by(|| s.add_column(&id, "x", None, smuggled))
            .unwrap();
        let message = result.unwrap_err().to_string();
        assert!(
            message.contains("Multiple statements provided"),
            "{message}"
        );
        assert!(
            !ran.iter()
                .any(|q| q.contains("DROP") || q.contains("ALTER")),
            "{ran:#?}"
        );
        assert_eq!(s.database().unwrap().row_count("pop_squares").unwrap(), 2);
        let (result, ran) = db
            .statements_run_by(|| s.set_column(&id, "pop", smuggled))
            .unwrap();
        assert!(result.is_err());
        assert!(!ran.iter().any(|q| q.contains("DROP")), "{ran:#?}");
        assert_eq!(s.database().unwrap().row_count("pop_squares").unwrap(), 2);
    }

    /// Backups a crash or a save left in the package's database are gone
    /// when it opens; the data commands of an unsaved project follow its
    /// database into the package on the first save.
    #[test]
    fn packages_open_without_stale_backups_and_undo_follows_the_save() {
        if !spatial_available() {
            return;
        }
        let (mut s, id, tmp) = pop_session();
        let before = pop_rows(&s);
        s.set_column(&id, "pop", "pop + 1").unwrap();
        let package = tmp.path().join("map.bcarto");
        s.save_package(&package).unwrap();
        // The step's undo changes the package's database now.
        s.undo().unwrap();
        assert_eq!(pop_rows(&s), before);
        s.redo().unwrap();
        assert_eq!(undo_tables(&s).len(), 1);
        // A backup no command owns, as a crash would leave one.
        s.database()
            .unwrap()
            .execute_batch("CREATE TABLE __carto_undo_99 AS SELECT 1 AS v;")
            .unwrap();
        s.save_package(&package).unwrap();
        assert_eq!(undo_tables(&s).len(), 2);
        // Closing the project drops the backup of the step in its history.
        drop(s);
        let reopened = Session::open_package(&package).unwrap();
        assert!(undo_tables(&reopened).is_empty());
        assert_eq!(
            pop_rows(&reopened),
            [
                r#"{"fid":0,"name":"A","pop":11}"#,
                r#"{"fid":1,"name":"B","pop":21}"#
            ]
        );
    }

    /// Data commands rebuild the canvas scene when they run, undo and redo,
    /// as the project does not change with them; project-only steps keep
    /// rebuilding by themselves.
    #[test]
    fn data_commands_rebuild_the_canvas_scene() {
        let Some(gpu) = Offscreen::for_test("data_commands_rebuild_the_canvas_scene") else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let (mut s, layer) = square_session(dir.path());
        let tex = gpu.texture(400, 200);
        let target = gpu.target(&tex);
        let view = s.view_extent();
        settled_frame(&mut s, &target, 2.0, view);
        assert_eq!(s.scene_builds(), 1);
        settled_frame(&mut s, &target, 2.0, view);
        assert_eq!(s.scene_builds(), 1, "nothing changed");
        s.add_column(&layer, "area", None, "ST_Area(geom)").unwrap();
        settled_frame(&mut s, &target, 2.0, view);
        assert_eq!(s.scene_builds(), 2, "execute rebuilds");
        s.undo().unwrap();
        settled_frame(&mut s, &target, 2.0, view);
        assert_eq!(s.scene_builds(), 3, "undo rebuilds");
        s.redo().unwrap();
        settled_frame(&mut s, &target, 2.0, view);
        assert_eq!(s.scene_builds(), 4, "redo rebuilds");
        // A refused command changes nothing, and draws from the scene.
        assert!(s.add_column(&layer, "area", None, "1").is_err());
        settled_frame(&mut s, &target, 2.0, view);
        assert_eq!(s.scene_builds(), 4);
    }
}

mod revision;
pub use revision::{
    ChangeEvent, ChangeFacet, ChangeKind, ChangeOrigin, ChangedLayer, DocumentInfo, LayerRevision,
    NativeChangeEvent,
};
mod agent_control;
mod asset_import;
#[cfg(test)]
mod external_export_tests;
mod inspection;
mod output;
pub use output::{
    ExtentInvocation, OutputAdvance, OutputInvocation, OutputWorker, PreparedExtentInvocation,
    PreparedOutputInvocation,
};
mod invoke;
pub use inspection::{
    CompletedPreviewInvocation, PreparedInvocation, PreparedPreviewInvocation, PreviewInvocation,
    RenderingPreviewInvocation,
};
mod native_host;
pub use agent_control::{
    AgentDocumentControl, AgentNativeEffectProof, AgentRunControl, ModelVerificationJob,
    ModelVerificationPreparation, NativeEffectAdmission, NativeSaveEffectPreparation,
};
pub use invoke::{InvokeRequest, InvokeTransport, Outcome, ValidationProblem};
pub use native_host::NativeHostPreparation;

mod feature_hits;
pub use feature_hits::{FeatureHits, FeatureProbe, FeatureRef};

// The data catalog (#51, ADR 0014): `Session::catalog_search`,
// `catalog_describe` and `catalog_plan`, offline inspections over the
// bundled descriptors of `carto-catalog`.
mod catalog;
pub mod catalog_directory;
mod water;
pub use carto_catalog::water::{WaterReview, WaterSelection, product as is_water_product};
mod catalog_library;
mod catalog_places;
pub mod outdoors;
pub use carto_catalog::places::{PlaceExtract, PlaceQuery};
pub use catalog_places::PlaceStore;
// Route corridor, selected polygon and typed bounds (#778).
mod catalog_area;
pub use carto_catalog::{
    AcquisitionPlan, Area, AreaKind, Blocker, Catalog, CredentialRef, DatasetDescriptor, Estimates,
    GeographicBounds, Licence, LicenceStatus, PLACE_PROVIDERS, PlanRequest, Release, SearchFilters,
    SearchPage as CatalogSearchPage, SourceSnapshot, Stage,
};
pub use carto_catalog::{AreaFootprint, AreaOutline, AreaRule, CUT_TO_AREA, FeatureBinding};
// The bundled Earth Search imagery (#835).
pub use carto_catalog::census::{CensusRequest, CensusReview, CensusTable};
pub use carto_catalog::{
    EARTH_SEARCH_API, LANDSAT_DATASET, LANDSAT_HOST, LANDSAT_PROFILE, SCENES_NOT_CHOSEN,
    UNTIL_SCENES_CHOSEN,
};
pub use carto_catalog::{EditionRights, OvertureOptions, PublicationReview, UseDecision};
pub use catalog::{CatalogReplay, CatalogSearchRequest};
// Compare up to three catalog datasets for one area, offline (#779).
mod catalog_compare;
mod catalog_natural_earth;
mod catalog_terrain;
pub use carto_catalog::natural_earth::{NaturalEarthComparison, NaturalEarthRequest};
pub use carto_catalog::{CompareRequest, Comparison, ComparisonEntry};
pub use carto_catalog::{TerrainChoice, TerrainOptions, TerrainOptionsRequest};
// The assistant's catalog plan proposal, offline (#362, CAT-07).
mod catalog_proposal;
mod catalog_registry;
pub use carto_catalog::{CatalogProposal, ProposalCandidate, ProposalRequest, opentopography};
// Connect a Service (#349): WFS 2.0.0 and OGC API Features descriptors,
// described on request and kept in the session.
mod catalog_service;
// WMS/WMTS capabilities and imagery plans (#348).
mod catalog_imagery;
pub use carto_catalog::ServiceInspection;
pub use carto_catalog::{
    ImageryAxisOrder, OgcImageryDelivery, OgcImageryPlan, OgcImageryRequest, OgcImageryStorageMode,
    RESULT_LIVE_SERVICE_LINK, RESULT_SERVICE_IMAGE,
};
pub use carto_catalog::{ServiceDescription, ServiceEndpoint, ServiceKind};
pub(crate) use catalog_service::arcgis;
pub use catalog_service::{ServiceLicence, describe_service, inspect_arcgis, inspect_service};
// STAC discovery and scene search (#347), reusable by #355.
mod stac;
pub use acquisition::swiss::SwissSearch;
pub use carto_catalog::swiss;
pub use carto_catalog::{
    DisplayStretch, IMAGERY_RECIPES, ImageryDelivered, ImageryRecipe, ImageryRequest,
    SceneCandidate, ScenePriority, SceneSearch, SceneSearchRequest, ServiceOptions, StacCollection,
    StacMode,
};
pub use stac::{
    AssetSelectionError, AssetSelector, BandWant, ItemSearch, PreparedSceneSearch, SceneFilters,
    SearchTraversal, scene_candidate, stac_search,
};
// USGS 3DEP: find products in The National Map for an area (#354).
mod tnm;
pub use carto_catalog::{
    ElevationCandidate, ElevationProductSearch, ExcludedProduct, SelectionConflict, TnmSelection,
};
pub use tnm::{
    ElevationProductQuery, PreparedElevationQuery, query_elevation_products, tnm_products_url,
};
// Add to Map as a cancellable network job (#336).
mod acquisition;
pub use acquisition::osm::PreparedOsmFiles;
pub use acquisition::{
    ACQUISITION_OPERATION, AcquisitionFailure, AcquisitionLimits, AcquisitionOptions,
    AcquisitionOutcome, AcquisitionSnapshot, AuthReason, PreparedAcquisition, Sleeper,
};
pub use acquisition::{
    LocalCover, PreparedRegion, PreparedSceneRead, RegionalFile, RegionalVector, VerifiedSceneRead,
};
pub use carto_catalog::{
    FIXTURE_ASSET_PATH, FixtureProvider, OVERTURE_RELEASE, overture_fixture_key, plan_id,
};
pub use carto_catalog::{SceneReadRequest, SceneReadResult};
// A suggested basemap: one recipe, one job, one grouped Undo step (#361).
pub use acquisition::{
    PreparedRecipe, RECIPE_ADD_GROUP_STAGE, RECIPE_OPERATION, RecipeOutcome, RecipePlanRequest,
    RecipeRoleOutcome, RecipeSnapshot, RoleStatus,
};
pub use carto_catalog::{
    BasemapRecipe, FIXTURE_RECIPE_ID, MissingRole, RecipePlan, RecipePlanRole, RecipeRole,
    RecipeSummary, TETONS_RECIPE_ID, fixture_recipe,
};
// Connection profiles and their secrets (#338).
mod credentials;
pub use credentials::{
    CatalogConnections, ConnectionCheck, ConnectionProfile, CredentialError, CredentialStore,
    FileCredentialStore, MemoryCredentialStore, Secret,
};
pub mod stroke_width;
pub mod style_patch;
pub mod table_review;

mod jobs;
mod native_resources;
pub use jobs::{
    Admission, JobAdmission, JobAdmissionEntry, JobAdmissionIdentity, JobAdmissionSnapshot,
    JobEvent, JobHandle, JobHookPublication, JobHookRegistration, JobId, JobKind, JobObserver,
    JobOutput, JobProgress, JobRecord, JobRegistry, JobRequest, JobRetirementSnapshot, JobSpec,
    JobState, JobTicket, NativeJobHooks, Started,
};
pub use native_resources::*;

mod job_cancel;
mod job_journal;
pub use job_cancel::{
    JobCancelAddress, JobCancelTarget, JobCancellationReceipt, JobPhysicalCompletion,
    cancel_job_from_local_host,
};
pub use job_journal::{
    JOB_JOURNAL_DIR_ENV, JOURNAL_VERSION, JobJournal, JournalHeader, default_job_journal_directory,
};

impl Session {
    /// Journal this session's jobs under `root`, keyed by the document id,
    /// and see other processes' jobs of the same document there (#538, see
    /// [`JobJournal`]); `None` (the default) journals nothing. The journal
    /// follows the document id: opening another project, Save As
    /// (`fork_document_identity`) and `adopt_document_identity` re-key it.
    pub fn set_job_journal_directory(&mut self, root: Option<PathBuf>) {
        self.job_journal_root = root;
        self.sync_job_journal();
    }

    /// Point the registry at the journal of the current document incarnation,
    /// keeping it only while root, UUID and actual lifecycle epoch still match.
    fn sync_job_journal(&self) {
        let document = self.project.document_id;
        let journal = self.job_journal_root.as_deref().map(|root| {
            let lifecycle = self.agent_document_control();
            let journal = match self.jobs.journal() {
                Some(current) if current.is_at(root, document, &lifecycle) => current,
                _ => {
                    scene_surface::build::recover_on_open(root, document);
                    JobJournal::open(root, document)
                }
            };
            self.jobs.bind_cancel_journal(&journal, lifecycle);
            journal
        });
        self.jobs.set_journal(journal);
    }
}

impl Drop for Session {
    /// Every job the session still knows gets a terminal record (#497).
    fn drop(&mut self) {
        self.agent_epoch.invalidate();
        // An acquisition preparing off the lock stops downloading (#336).
        self.cancel_acquisitions();
        self.cancel_offline_preparations();
        self.close_jobs();
    }
}

mod changeset;
pub mod eval;
pub use changeset::{
    ChangeSetError, ChangeSetOutcome, ChangeSetRecord, ChangeSetSpec, ChangeSetState, ChangeStep,
    Conflict, ConflictKind, Precondition, ReadRecord, ReadScope, STEP_ROWS, StepRecord,
};
mod host_context;
pub use host_context::{
    CARD_TOKENS, CHARS_PER_TOKEN, ConstraintKind, ConstraintPatch, ConstraintProvenance,
    ConstraintRecord, ConstraintScope, ConstraintSource, ContextPage, ContextPageQuery,
    ContextSection, ContextSnapshot, ConversationRef, DEFAULT_CARD_CHARS, HostContext, JobCard,
    LayerCard, Lifetime, LifetimeKind, LockCard, Omitted, ProjectCard, RECENT_CHANGES, RefKind,
    ReferenceQuery, ReferenceResolution, ReferenceTarget, SelectionCard, StaleRef, ViewCard,
};
// The Layout page, selected artwork and frames in the context (#911).
pub use host_context::{
    ArtSelectionCard, FrameCard, FrameLink, MAX_CARD_ART, PageCard, TextRangeRef,
};

/// The inline import jobs of #505 (`import_vector_job`, `import_file_job`;
/// `add_prepared_pmtiles_job` in `pmtiles.rs`'s tests).
#[cfg(test)]
mod import_job_tests {
    use super::*;

    fn key(k: &str) -> JobRequest {
        JobRequest {
            idempotency_key: Some(k.into()),
            label: None,
        }
    }

    #[test]
    fn import_jobs_return_the_recorded_job_for_a_retried_key() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("points.geojson");
        std::fs::write(
            &file,
            r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"n":1},
            "geometry":{"type":"Point","coordinates":[1,1]}}]}"#,
        )
        .unwrap();
        let mut s = Session::new("Jobs");
        let Started::New(layer) = s.import_vector_job(&file, None, key("v")).unwrap() else {
            panic!("not new");
        };
        let revision = s.revision();
        let Started::Existing(record) = s.import_vector_job(&file, None, key("v")).unwrap() else {
            panic!("imported twice");
        };
        assert_eq!(record.kind, JobKind::Import);
        assert_eq!(record.operation_id.as_deref(), Some("data.vector.import"));
        assert_eq!(record.label, "Import points.geojson");
        assert_eq!(record.state, JobState::Completed);
        assert_eq!(record.result.as_ref().unwrap()["layer_id"], layer.id);
        assert!(record.result.as_ref().unwrap()["import_diagnostics"].is_object());
        assert_eq!(
            record.progress.as_ref().map(|p| p.stage.as_str()),
            Some("commit")
        );
        assert_eq!(s.revision(), revision, "the retry committed nothing");
        assert_eq!(s.list_layers().len(), 1);
        // Another key is another job; the file route records its own row id.
        let Started::New(routed) = s.import_file_job(&file, Some("Routed"), key("f")).unwrap()
        else {
            panic!("not new");
        };
        assert_eq!(routed.kind, "vector");
        let Started::Existing(record) = s.import_file_job(&file, None, key("f")).unwrap() else {
            panic!("imported twice");
        };
        assert_eq!(record.operation_id.as_deref(), Some("data.file.import"));
        assert_eq!(record.label, "Import Routed");
        assert_eq!(s.list_layers().len(), 2);
        // A failed import is recorded failed; its key does not run it again.
        let missing = dir.path().join("missing.geojson");
        assert!(s.import_vector_job(&missing, None, key("m")).is_err());
        let Started::Existing(record) = s.import_vector_job(&missing, None, key("m")).unwrap()
        else {
            panic!("ran twice");
        };
        assert_eq!(record.state, JobState::Failed);
        assert!(record.diagnostic.is_some());
        // The plain calls delegate with `JobRequest::default()`: one
        // unkeyed job each, under the row's id.
        let jobs = s.job_list().len();
        s.import_vector(&file, None).unwrap();
        s.import_file(&file, None).unwrap();
        assert_eq!(s.list_layers().len(), 4);
        let list = s.job_list();
        assert_eq!(list.len(), jobs + 2);
        let plain: Vec<_> = list
            .iter()
            .filter(|r| r.idempotency_key.is_none())
            .map(|r| (r.operation_id.as_deref(), r.state))
            .collect();
        assert_eq!(
            plain,
            [
                (Some("data.vector.import"), JobState::Completed),
                (Some("data.file.import"), JobState::Completed)
            ]
        );
    }
}

pub mod label_visual;
pub use label_visual::{
    CompletedLabelOverlap, CompletedLabelPreview, LabelCollision, LabelOverlapIteration,
    LabelOverlapReport, LabelOverlapRequest, LabelOverlapState, LabelOverlapStop, LabelOverlapWork,
    LabelPlacementDiagnostics, LabelPreview, LabelPreviewOptions, LabelPreviewRecord,
    LabelPreviewWork, LabelRef,
};
mod proposal;
pub use proposal::{
    CompletedProposalBegin, CompletedProposalPreview, CompletedProposalRetry, PROPOSAL_STEP_ROWS,
    PageDetail, ProposalBeginInvocation, ProposalChangeRow, ProposalError, ProposalPreview,
    ProposalPreviewInvocation, ProposalPreviewOptions, ProposalRecord, ProposalRetryInvocation,
    ProposalRetrySpec, ProposalRowRevertSpec, ProposalRowRevertState, ProposalSession,
    ProposalSpec, ProposalState, ProposalStatus, ProposalValidity,
};

// Every catalog layer shows its source (#57): the record an acquisition
// stores on its layer, read back for the inspector, the CLI and credits.
mod catalog_rights;
mod layer_source;
pub use carto_catalog::{Completeness, ResolvedAsset};
pub use layer_source::{
    LayerSourceEntry, LayerSourceReport, LayerSourceSummary, LayerSourcesReport,
    UnreadableLayerSource, project_credits,
};

// Prepare a catalog layer for offline use (#359): the readiness inspection
// and the job that pins a catalog layer's source files into the package.
mod offline;
pub use acquisition::{
    OFFLINE_OPERATION, OfflineOutcome, OfflineSnapshot, PinnedAssetReport, PreparedOffline,
};
pub use carto_catalog::PinnedCopy;
pub use offline::{
    BytesEstimate, LayerOfflineReadiness, OfflineGap, OfflineGapCode, OfflineReadinessReport,
    OfflineState, SourcePinning,
};

// Refresh a catalog layer with a preview (#360).
pub use acquisition::{
    EditPolicy, PreparedRefresh, REFRESH_APPLY_OPERATION, REFRESH_COMPARE_STAGE,
    REFRESH_PREVIEW_OPERATION, RefreshAddedColumn, RefreshAnalysis, RefreshApplyRequest,
    RefreshApproval, RefreshAttributeChange, RefreshBlocker, RefreshChange, RefreshColumnMapping,
    RefreshConflict, RefreshCounts, RefreshDiff, RefreshEdits, RefreshFieldDelta, RefreshGrid,
    RefreshHistory, RefreshInspection, RefreshLabelOverrides, RefreshMappingChoice, RefreshOutcome,
    RefreshPreview, RefreshRecord, RefreshReference, RefreshResolution, RefreshSchema,
    RefreshSnapshot, RefreshVersion,
};
pub use acquisition::{RefreshFeatureOverride, RefreshFeatureOverrides};

// #318: replace or relink a terrain layer's DEM, list the conflicts, and
// prepare remote terrain offline.
mod terrain_source;
pub use terrain_source::{
    MaterialisedTerrainFile, PreparedTerrainOffline, PreparedTerrainSource, RETOUCH_NOTE,
    TERRAIN_OFFLINE_OPERATION, TERRAIN_SOURCE_LINK_OPERATION, TERRAIN_SOURCE_SET_OPERATION,
    TerrainConflictCode, TerrainLinkMode, TerrainOfflineOptions, TerrainOfflineOutcome,
    TerrainOfflineSnapshot, TerrainReplacementSpec, TerrainSourceConflict, TerrainSourceConflicts,
    TerrainSourceFacts, TerrainSourceOutcome, TerrainSourceSnapshot,
};

// Read-only vector tile attributes with snapshot-scoped selection (#273).
mod tile_table;
pub use tile_table::{
    CachedZoom, MaterializeStatus, TILE_MATERIALIZE_UNAVAILABLE, TILE_PAGE_MAX_ROWS,
    TILE_PROPERTY_COLUMNS_MAX, TILE_READ_ONLY_REASON, TILE_SELECTION_MAX_IDS,
    TILE_SNAPSHOT_MAX_TILES, TileFeatureKey, TileFeatureStatus, TilePropertyColumn,
    TileRangeSummary, TileScopeCounts, TileScopeRequest, TileSelectionResolution, TileTablePage,
    TileTableQuery, TileTableRow, TileTableScope,
};

// Pages and their artwork (#837).
mod art;
mod preflight;
pub use art::{
    AppearanceEdit, AppearanceRecord, SlotKindName, SlotPatch, SlotSpec, StrokeAlignRequest,
};
pub use art::{
    ArtRecord, AttributionCode, AttributionDiagnostic, AttributionPatch, AttributionRecord,
    AttributionRegeneration, AttributionSource, AttributionSpec, CreditOrigin, DEFAULT_TEXT_FILL,
    FramePatch, FrameRecord, FrameScalePolicy, FrameSpec, PageSize, PageSpec, PageSummary,
    PathNodes, PathRecord, PathSpec, RectSpec, ShapeSpec, ShapeType, TextAlign, TextLayout,
    TextLine, TextPatch, TextRecord, TextSpec,
};
pub use art::{ArtworkCopy, LayoutFrame, PageDependencies, PageDisposition, VAlign};
pub use art::{
    DEFAULT_IMAGE_PPI, ImageDetails, ImagePatch, ImageRecord, ImageSpec, MAX_IMAGE_FILE_BYTES,
};
pub use art::{
    EffectEdit, EffectKindName, EffectPatch, EffectRecord, EffectSpec, LayerEffectRecord,
};
pub use art::{
    ImageLinkInventory, ImageLinkRow, ImageUser, LinkObservation, LinkStatus, LinkedFile,
};
pub use art::{LinkedArt, ScaleBarPatch, ScaleBarRecord, ScaleBarSpec};
pub use art::{NorthArrowPatch, NorthArrowRecord, NorthArrowSpec, NorthReferenceSpec};
pub use preflight::{
    FindingCode, FindingSeverity, FindingTarget, PreflightBasis, PreflightFinding,
    PreflightProfile, PreflightReport, PreflightRequest, PreflightScope, PreflightSnapshot,
    WarningAcceptance,
};
// Paragraph and character styles (#867).
pub use art::{
    ResolvedStyle, TextRunRecord, TextStyleLink, TextStyleProps, TextStyleRecord, TextStyleSpec,
    TextStyleUpdate, TypographyEdit,
};
pub use carto_core::art::TextFrame;
pub use carto_render::page::north_arrow::{NorthArrowLayout, NorthMeasure};
pub use carto_render::page::scale_bar::{FrameMeasure, MeasureMethod, ScaleBarLayout};
// Dynamic legends (#856).
pub use art::{LegendOverrideAction, LegendOverridesRecord, LegendPatch, LegendRecord, LegendSpec};
pub use carto_render::page::legend::{LegendEntry, LegendLayout, SampleKind};
mod page_export;
pub use carto_core::command::{ArtPatch, FontPatch, PagePatch};
pub use page_export::frame_raster::{
    FrameRasterBasis, FrameRasterExport, FrameRasterFormat, FrameRasterJob, FrameRasterOptions,
    FrameRasterTarget, FrameRasterTargets,
};
pub use page_export::{
    MAX_PAGE_EXPORT_DPI, MAX_PAGE_EXPORT_SIDE_PX, PageExport, PageExportFormat, PageExportJob,
    PageExportOptions,
};
// Several pages into one PDF (#863).
pub use page_export::{
    ExportedPage, PAGE_TERRAIN_DPI, PagesExport, PagesExportJob, PagesExportOptions,
};
// PDF/X-4 export options (#899).
mod print_delivery;
pub use print_delivery::{
    CheckedPrintInspection, NamedExportPreset, PageCredits, PreparedPrintExport, PrintInspection,
    PrintResource, PrintReview, ReviewedPrintResult, manifest_path,
};
mod export_presets;
pub use export_presets::{PdfxReport, PdfxRequest, PdfxStandard};
// The Layout canvas draws a page's display list (#843).
mod page_canvas;
pub mod page_terrain;
pub mod terrain_proof;
pub use carto_render::separations::Region as PlateRegion;
pub use carto_render::separations::Separations;
pub use page_canvas::{
    MAX_PAGE_CANVAS_ZOOM, PageScene, PlateCanvas, PrintPageCapture, SeparationJob,
};
pub(crate) use scene_surface::scene_plate;
// Frame overrides and the locator frame (#859).
pub use art::{ADD_LOCATOR_FRAME, FrameOverrideRow, FrameOverrides};
// Graticules and projected grids of a map frame (#872).
pub use art::{FrameGridRow, FrameGrids};
// Hit-test, transform, align and order page artwork (#846).
mod art_select;
pub use art_select::{AlignEdge, AlignRequest, AlignTo, ArtHits, TransformOp, TransformRequest};
// Per-feature fill, stroke, hidden and offset overrides (#876).
mod feature_override;
pub use carto_core::feature_override::FeatureScope;
pub use carto_core::{FeatureOverride, FeatureOverrides};
pub use feature_override::{
    AnchorAction, AnchorEdit, AnchorInspection, AnchorQuery, AnchorSelector, AnchorSurface,
    FeatureGeometryEdit, FeatureGeometryInspection, FeatureOverrideEdit, FeatureOverrideEntry,
    FeatureOverrideField, FeatureOverrideFields, FeatureOverrideList, FeatureOverrideOrigin,
    FeatureOverridePatch, FeatureOverrideReport, FeatureOverrideValue,
};
// Feature overrides a refresh held back: list, keep, relink, reset (#883).
mod feature_override_conflict;
pub use carto_core::feature_override::{FeatureOverrideConflict, FeatureOverrideConflictReason};
pub use feature_override_conflict::{
    FeatureOverrideConflictEntry, FeatureOverrideConflictList, FeatureOverrideResolution,
    FeatureOverrideResolveEdit,
};
// Tagged colour and document swatches (#854).
mod color;
pub use carto_core::command::SwatchPatch;
pub use color::SwatchSpec;
// Group, ungroup and move page artwork into and out of groups (#855).
mod art_group;
// Reusable symbols and graphic styles (#890).
mod art_library;
pub use art_library::{ArtworkLibrary, LibraryEntry, LibraryPreview};
// Clipping groups of page artwork (#879).
mod art_clip;
// Fonts: the report, replacing a family and outlining text (#862).
mod fonts;
pub use carto_render::font_report::{Embeddability, FaceRole, FaceUse};
pub use carto_render::pdf::FontPolicy;
pub use fonts::{
    FontReplaceSpec, FontReplacement, FontReport, FontStatus, FontUse, OutlinedText, ReplacedText,
    RequestedFont, TextOutlines,
};

// Compound paths and path booleans (#873).
mod art_boolean;
// Node editing of page paths (#861).
mod art_path_edit;
pub use art::FireFinderPlacement;
pub use art::PageNode;
pub use art::{GuideEdit, SnapRequest, SnapResult, SnapSettings, SnapSource, SnapTarget};
// Offset path and outline stroke (#889).
mod art_offset;
pub use art_offset::{ArtPathPreview, MAX_PATH_PREVIEWS, PathEditDone, PathEditKind, PathEditWork};
// The document's colour profiles: inspect, assign and convert with ICC (#860).
mod color_profile;
pub use color_profile::{
    ColorProfileInfo, ProfileChange, ProfileOperation, ProfileReport, ProfileRequest, ProfileSkip,
    ProfileState, ProfileStatus,
};

// Opacity and luminance masks of page artwork (#882).
mod art_mask;

// Editable SVG import: paths, groups and a compatibility report (#907).
mod freeze;
pub use freeze::{FreezeCapture, FreezeReport, FreezeRequest, FreezeResult, PreparedFreeze};
mod svg_import;
pub use svg_import::{
    MAX_SVG_BYTES, PreparedSvg, SvgExternalRef, SvgImportReport, SvgImportResult, SvgImportSpec,
    SvgReportEntry, SvgStatus,
};

mod visibility;
pub use visibility::{VisibilityAssumptions, VisibilityInspection};
