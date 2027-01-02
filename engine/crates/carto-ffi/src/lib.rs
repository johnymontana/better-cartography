//! Swift-facing engine API. Keep this thin: all behaviour lives in
//! `carto-session`; this crate only adapts types and errors.

use std::path::Path;
use std::sync::Mutex;

use carto_session::{MetalTarget, Session, SessionError};

uniffi::setup_scaffolding!();

mod map_export;
mod render_preview;
pub use map_export::*;
mod terrain_runtime;
pub use terrain_runtime::*;
mod agent_control;
mod model_host;
pub use model_host::*;
mod changeset;
pub use agent_control::{
    AgentRunControl, DocumentLifecycleControl, NativeEffectAdmission, NativeEffectProof,
};
mod native_context;
mod native_history;
pub use native_history::{
    NativeEditAdmission, NativeHistoryObserver, NativeHistoryReceipt, NativeHistoryStackChange,
};
mod classes;
mod context;
mod contours;
mod raster;
mod scene_appearance;
mod scene_build;
mod scene_camera;
mod scene_compat;
mod scene_feature;
mod scene_handoff;
mod scene_kit;
mod scene_links;
mod scene_profile;
mod scene_repair;
mod scene_transfer;
mod scene_view;
mod terrain;
pub use scene_camera::*;
mod scene_compare;
pub use scene_compare::*;
mod scene_labels;
pub use scene_labels::*;
mod scene_routes;
pub use scene_routes::*;
mod scene_preview;
pub use scene_preview::*;
mod scene_surface;
pub use scene_surface::*;
mod terrain_frame;
mod terrain_proof;
mod terrain_scene;
pub use terrain_frame::*;
pub use terrain_proof::*;
mod terrain_surface;
pub use classes::*;
pub use contours::*;
pub use scene_appearance::*;
pub use scene_build::*;
pub use scene_compat::*;
pub use scene_feature::*;
pub use scene_handoff::*;
pub use scene_kit::*;
pub use scene_links::*;
pub use scene_profile::*;
pub use scene_repair::*;
pub use scene_transfer::*;
pub use scene_view::*;
pub use terrain::*;
pub use terrain_scene::*;
pub use terrain_surface::*;
mod package;
pub use package::*;
mod tile_status;
mod tile_table;
mod tiles;
pub use tiles::{
    PmtilesInfoSpec, PmtilesSpec, PmtilesVectorLayerSpec, PreparedPmtilesImport, TileTypeSpec,
    TileUrlSpec, VectorTileSpec,
};
#[cfg(test)]
mod capability_tests;
#[cfg(test)]
mod import_tests;
mod stroke_width;
mod style;
mod table;
mod table_review;
pub use raster::*;
mod jobs;
pub use jobs::*;
mod native_resources;
pub use native_resources::*;
pub use style::*;

#[derive(Debug, thiserror::Error, uniffi::Error)]
#[uniffi(flat_error)]
pub enum EngineError {
    #[error("{0}")]
    Failed(String),
}

impl From<SessionError> for EngineError {
    fn from(e: SessionError) -> Self {
        EngineError::Failed(e.to_string())
    }
}

/// Configure bundle resources before constructing an Engine. Development apps
/// and CLI callers omit this and keep their existing native runtime lookup.
#[uniffi::export]
pub fn initialize_bundled_runtime(resource_directory: String) -> Result<(), EngineError> {
    Ok(carto_session::initialize_bundled_runtime(Path::new(
        &resource_directory,
    ))?)
}

/// One row of the layer tree: `Engine.list_layers` lists them depth first in
/// drawing order (first drawn first, at the bottom), each group followed by
/// its children.
#[derive(Debug, Clone, uniffi::Record)]
pub struct LayerSummary {
    pub attribution: Option<String>,
    pub id: String,
    pub name: String,
    pub kind: String,
    pub visible: bool,
    pub depth: u32,
    /// The group the layer is in; `None` at the top level.
    pub parent_id: Option<String>,
    pub opacity: f32,
    /// Blend mode name, one of `blend_modes()`.
    pub blend: String,
    /// Whether this layer itself is locked; anything in a locked group is
    /// locked too.
    pub locked: bool,
    /// Whether this layer itself is protected from the assistant (it asks
    /// before changing it); anything in a protected group is protected too.
    pub assistant_protected: bool,
    /// Scale range as scale denominators (the N of 1 : N): the layer draws
    /// between 1 : `min_scale` (zoomed in) and 1 : `max_scale` (zoomed out).
    pub min_scale: Option<f64>,
    pub max_scale: Option<f64>,
    /// Where a catalog layer's data came from (#57); `None` for other
    /// layers. `Engine.layer_source` gives the whole record.
    pub source: Option<LayerSourceSummary>,
}

/// The short form of a catalog layer's source record (#57).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LayerSourceSummary {
    pub provider_id: String,
    /// `None` when the dataset's descriptor is not bundled.
    pub provider_name: Option<String>,
    pub dataset_id: String,
    pub release_id: String,
    /// `YYYY-MM-DD`.
    pub retrieved_on: String,
    pub feed_expires_at: Option<i64>,
    /// The exact credit text; `None` when none is given.
    pub attribution: Option<String>,
    /// `complete`, `partial` or `unknown`.
    pub completeness: String,
}

impl From<carto_session::LayerSourceSummary> for LayerSourceSummary {
    fn from(s: carto_session::LayerSourceSummary) -> Self {
        LayerSourceSummary {
            provider_id: s.provider_id,
            provider_name: s.provider_name,
            dataset_id: s.dataset_id,
            release_id: s.release_id,
            retrieved_on: s.retrieved_on,
            feed_expires_at: s.feed_expires_at,
            attribution: s.attribution,
            completeness: s.completeness,
        }
    }
}

impl From<carto_session::LayerSummary> for LayerSummary {
    fn from(l: carto_session::LayerSummary) -> Self {
        LayerSummary {
            attribution: l.attribution,
            id: l.id,
            name: l.name,
            kind: l.kind,
            visible: l.visible,
            depth: l.depth,
            parent_id: l.parent_id,
            opacity: l.opacity,
            blend: l.blend,
            locked: l.locked,
            assistant_protected: l.assistant_protected,
            min_scale: l.min_scale,
            max_scale: l.max_scale,
            source: l.source.map(Into::into),
        }
    }
}

/// A layer the current view leaves out because of a scale range:
/// `Engine.layers_hidden_by_scale` lists them.
/// One of the document's assets (`assets/` in the package).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AssetInfo {
    /// What styles call it, e.g. `pin.svg`.
    pub name: String,
    /// Its size in bytes.
    pub bytes: u64,
    /// `svg`, `png`, `jpeg` or `other`.
    pub kind: String,
}

impl From<carto_session::AssetInfo> for AssetInfo {
    fn from(a: carto_session::AssetInfo) -> Self {
        let carto_session::AssetInfo { name, bytes, kind } = a;
        AssetInfo { name, bytes, kind }
    }
}

/// An asset's name and contents, as a document's `assets/` holds it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AssetFile {
    pub name: String,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ScaleHiddenLayer {
    pub id: String,
    /// The layer whose range hides it: itself, or the nearest group
    /// containing it that is out of its range.
    pub hidden_by: String,
}

impl From<carto_session::ScaleHiddenLayer> for ScaleHiddenLayer {
    fn from(l: carto_session::ScaleHiddenLayer) -> Self {
        ScaleHiddenLayer {
            id: l.id,
            hidden_by: l.hidden_by,
        }
    }
}

/// The blend mode names `Engine.set_layer_blend` takes, in picker order:
/// `normal`, `multiply`, `screen`, …
#[uniffi::export]
pub fn blend_modes() -> Vec<String> {
    carto_session::blend_modes()
}

/// Visible extent in map CRS units.
#[derive(Debug, Clone, Copy, PartialEq, uniffi::Record)]
pub struct ViewExtent {
    pub min_x: f64,
    pub min_y: f64,
    pub max_x: f64,
    pub max_y: f64,
}

impl From<carto_session::Bbox> for ViewExtent {
    fn from(b: carto_session::Bbox) -> Self {
        ViewExtent {
            min_x: b.min_x,
            min_y: b.min_y,
            max_x: b.max_x,
            max_y: b.max_y,
        }
    }
}

impl From<ViewExtent> for carto_session::Bbox {
    fn from(v: ViewExtent) -> Self {
        carto_session::Bbox::new(v.min_x, v.min_y, v.max_x, v.max_y)
    }
}

/// An sRGB colour with straight alpha, 0–255 per channel. Stored in the
/// style JSON as `#rrggbb` or `#rrggbbaa`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct StyleColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl From<carto_session::Color> for StyleColor {
    fn from(c: carto_session::Color) -> Self {
        StyleColor {
            r: c.r,
            g: c.g,
            b: c.b,
            a: c.a,
        }
    }
}

impl From<StyleColor> for carto_session::Color {
    fn from(c: StyleColor) -> Self {
        carto_session::Color::rgba(c.r, c.g, c.b, c.a)
    }
}

/// Fill colour, stroke colour and stroke width of a layer's first rule.
/// Read: `None` means the rule has no such property. Write: `None` leaves
/// it unchanged.
#[derive(Debug, Clone, Copy, PartialEq, uniffi::Record)]
pub struct SimpleStyle {
    pub fill: Option<StyleColor>,
    pub stroke: Option<StyleColor>,
    pub stroke_width: Option<f64>,
}

impl From<carto_session::SimpleStyle> for SimpleStyle {
    fn from(s: carto_session::SimpleStyle) -> Self {
        SimpleStyle {
            fill: s.fill.map(Into::into),
            stroke: s.stroke.map(Into::into),
            stroke_width: s.stroke_width,
        }
    }
}

impl From<SimpleStyle> for carto_session::SimpleStyle {
    fn from(s: SimpleStyle) -> Self {
        carto_session::SimpleStyle {
            fill: s.fill.map(Into::into),
            stroke: s.stroke.map(Into::into),
            stroke_width: s.stroke_width,
        }
    }
}

/// A layer's label size, colour and halo width: its first rule's first
/// label layer (#731). Read: `None` means the label has no halo (or, for
/// the whole record, no label layer or SQL values). Write: `None` leaves it
/// unchanged.
#[derive(Debug, Clone, Copy, PartialEq, uniffi::Record)]
pub struct SimpleLabel {
    pub size: Option<f64>,
    pub color: Option<StyleColor>,
    pub halo_width: Option<f64>,
}

impl From<carto_session::SimpleLabel> for SimpleLabel {
    fn from(s: carto_session::SimpleLabel) -> Self {
        SimpleLabel {
            size: s.size,
            color: s.color.map(Into::into),
            halo_width: s.halo_width,
        }
    }
}

impl From<SimpleLabel> for carto_session::SimpleLabel {
    fn from(s: SimpleLabel) -> Self {
        carto_session::SimpleLabel {
            size: s.size,
            color: s.color.map(Into::into),
            halo_width: s.halo_width,
        }
    }
}

/// The unit of an SVG's `width` and `height`. The `viewBox` is always in
/// scene units (points), so only the page size the file reports changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SvgUnit {
    /// One scene unit per CSS pixel: a browser shows the SVG at the PNG's size.
    Px,
    /// One scene unit per point, the print size.
    Pt,
    /// The point size in millimetres.
    Mm,
}

impl From<SvgUnit> for carto_session::SvgUnit {
    fn from(u: SvgUnit) -> Self {
        match u {
            SvgUnit::Px => carto_session::SvgUnit::Px,
            SvgUnit::Pt => carto_session::SvgUnit::Pt,
            SvgUnit::Mm => carto_session::SvgUnit::Mm,
        }
    }
}

/// Options of `Engine.render_svg`.
#[derive(Debug, Clone, uniffi::Record)]
pub struct SvgOptions {
    /// Decimal places of coordinates, `0..=6` (the CLI's default is 2);
    /// `Engine.render_svg` fails for more, as for a zero width or height.
    /// Stroke widths, dashes and font sizes keep at least 3.
    pub precision: u8,
    pub unit: SvgUnit,
    /// Name groups and feature paths after layers and features, as
    /// Illustrator's Layers panel shows them.
    pub illustrator: bool,
    /// `None` embeds images as base64 PNG. `Some(prefix)` links them as
    /// `{prefix}{n}.png` and returns their bytes in
    /// `SvgDocument.linked_images` for the caller to write next to the SVG.
    pub link_prefix: Option<String>,
    /// Write text as glyph outlines instead of `<text>`, for a file that
    /// must look the same where the fonts are not installed.
    pub outline_text: bool,
    /// The extent to export (grown to the page's aspect, never cropped);
    /// `None` is the view. The view and the undo history are not changed.
    pub extent: Option<ViewExtent>,
}

impl From<SvgOptions> for carto_session::SvgOptions {
    fn from(o: SvgOptions) -> Self {
        carto_session::SvgOptions {
            precision: o.precision.into(),
            unit: o.unit.into(),
            illustrator: o.illustrator,
            images: match o.link_prefix {
                Some(prefix) => carto_session::SvgImages::Link { prefix },
                None => carto_session::SvgImages::Embed,
            },
            outline_text: o.outline_text,
        }
    }
}

/// An SVG and the PNGs it links to.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SvgDocument {
    pub svg: String,
    /// Empty when images are embedded.
    pub linked_images: Vec<LinkedImage>,
}

/// A linked image: its file name relative to the SVG, and its PNG bytes.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LinkedImage {
    pub path: String,
    pub png: Vec<u8>,
}

impl From<carto_session::SvgDocument> for SvgDocument {
    fn from(d: carto_session::SvgDocument) -> Self {
        SvgDocument {
            svg: d.svg,
            linked_images: d
                .linked_images
                .into_iter()
                .map(|i| LinkedImage {
                    path: i.path,
                    png: i.png,
                })
                .collect(),
        }
    }
}

/// Options of `Engine.export_svg`.
#[derive(Debug, Clone, Copy, uniffi::Record)]
pub struct SvgExportOptions {
    /// Decimal places of coordinates, `0..=6` (the CLI's default is 2);
    /// `Engine.export_svg` fails for more, as for a zero width or height,
    /// and writes nothing.
    pub precision: u8,
    pub unit: SvgUnit,
    /// Name groups and feature paths after layers and features, as
    /// Illustrator's Layers panel shows them.
    pub illustrator: bool,
    /// Write images as `<stem>-image-<n>.png` next to the SVG and link
    /// them, instead of embedding them.
    pub link_images: bool,
    /// Write text as glyph outlines instead of `<text>`, for a file that
    /// must look the same where the fonts are not installed.
    pub outline_text: bool,
    /// The extent to export (grown to the page's aspect, never cropped);
    /// `None` is the view. The view and the undo history are not changed.
    pub extent: Option<ViewExtent>,
}

impl From<SvgExportOptions> for carto_session::SvgExportOptions {
    fn from(o: SvgExportOptions) -> Self {
        carto_session::SvgExportOptions {
            precision: o.precision.into(),
            unit: o.unit.into(),
            illustrator: o.illustrator,
            link_images: o.link_images,
            outline_text: o.outline_text,
            extent: o.extent.map(Into::into),
        }
    }
}

/// The files `Engine.export_svg` wrote.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SvgExport {
    pub svg: String,
    /// The linked PNGs; empty when images are embedded.
    pub images: Vec<String>,
}

impl From<carto_session::SvgExport> for SvgExport {
    fn from(e: carto_session::SvgExport) -> Self {
        let path = |p: std::path::PathBuf| p.to_string_lossy().into_owned();
        SvgExport {
            svg: path(e.svg),
            images: e.images.into_iter().map(path).collect(),
        }
    }
}

/// Compression of a GeoTIFF export.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum TiffCompression {
    None,
    Lzw,
    Deflate,
}

impl From<TiffCompression> for carto_session::TiffCompression {
    fn from(c: TiffCompression) -> Self {
        match c {
            TiffCompression::None => carto_session::TiffCompression::None,
            TiffCompression::Lzw => carto_session::TiffCompression::Lzw,
            TiffCompression::Deflate => carto_session::TiffCompression::Deflate,
        }
    }
}

/// The file format of a raster export.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum RasterFormat {
    Png,
    /// A GeoTIFF: always georeferenced (geotransform and map CRS).
    Tiff {
        compression: TiffCompression,
    },
    /// A baseline JPEG at `quality` 1–100, always with its `.jgw` world
    /// file and `.prj`; it has no alpha, so a transparent background is
    /// refused.
    Jpeg {
        quality: u8,
    },
}

impl From<RasterFormat> for carto_session::RasterFormat {
    fn from(f: RasterFormat) -> Self {
        match f {
            RasterFormat::Png => carto_session::RasterFormat::Png,
            RasterFormat::Tiff { compression } => carto_session::RasterFormat::Tiff {
                compression: compression.into(),
            },
            RasterFormat::Jpeg { quality } => carto_session::RasterFormat::Jpeg { quality },
        }
    }
}

/// The size of a raster export: pixels at a resolution (the page is
/// `pixels × 72 / dpi` points), or a page in millimetres at a resolution.
#[derive(Debug, Clone, Copy, PartialEq, uniffi::Enum)]
pub enum ExportSize {
    Pixels {
        width: u32,
        height: u32,
        dpi: f64,
    },
    Page {
        width_mm: f64,
        height_mm: f64,
        dpi: f64,
    },
}

impl From<ExportSize> for carto_session::ExportSize {
    fn from(s: ExportSize) -> Self {
        match s {
            ExportSize::Pixels { width, height, dpi } => {
                carto_session::ExportSize::Pixels { width, height, dpi }
            }
            ExportSize::Page {
                width_mm,
                height_mm,
                dpi,
            } => carto_session::ExportSize::Page {
                width_mm,
                height_mm,
                dpi,
            },
        }
    }
}

/// Options of `Engine.prepare_raster_export`.
#[derive(Debug, Clone, Copy, uniffi::Record)]
pub struct RasterExportOptions {
    pub format: RasterFormat,
    pub size: ExportSize,
    /// Bits per sample: 8, or 16 for a TIFF (`UInt16` bands).
    pub bits: u8,
    /// The paper colour; `None` is transparent.
    pub background: Option<StyleColor>,
    /// Also write a world file (`.pgw`/`.tfw`) and `.prj` next to the
    /// image; a JPEG always has them (`.jgw`).
    pub world_file: bool,
    /// The extent to export (grown to the image's aspect); `None` is the
    /// view, which is not changed either way.
    pub extent: Option<ViewExtent>,
}

impl From<RasterExportOptions> for carto_session::RasterExportOptions {
    fn from(o: RasterExportOptions) -> Self {
        carto_session::RasterExportOptions {
            format: o.format.into(),
            size: o.size.into(),
            bits: o.bits,
            background: o.background.map(Into::into),
            world_file: o.world_file,
            extent: o.extent.map(Into::into),
        }
    }
}

/// The files `RasterExportJob.run` wrote: the image, then the world file
/// and `.prj` when asked for.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RasterExport {
    pub files: Vec<String>,
    pub width: u32,
    pub height: u32,
}

impl From<carto_session::RasterExport> for RasterExport {
    fn from(e: carto_session::RasterExport) -> Self {
        RasterExport {
            files: e
                .files
                .into_iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect(),
            width: e.width,
            height: e.height,
        }
    }
}

/// Hears how far a `RasterExportJob.run` or `SvgExportJob.run` is.
/// Implemented in Swift by the export sheet.
#[uniffi::export(with_foreign)]
pub trait ExportListener: Send + Sync {
    /// `done` of `total` steps are finished: strips of a raster export;
    /// for an SVG the document, each linked image, then the file. Called
    /// on the thread running the export; return `false` to cancel it (the
    /// files it wrote are deleted and `run` fails with "the export was
    /// cancelled").
    fn progress(&self, done: u32, total: u32) -> bool;

    /// Whether the listener's owner cancelled the export. Polled (about
    /// every 5 ms, on the export's thread) only while #325's admission hook
    /// holds the job queued, before any `progress`; `true` cancels the held
    /// job through the job registry, so Cancel never waits for the release.
    /// Must not call the engine.
    fn cancel_requested(&self) -> bool;
}

/// An SVG export with its scene built, from `Engine.prepare_svg_export`.
/// It holds nothing of the engine: run it on a background thread and the
/// canvas keeps drawing meanwhile.
#[derive(uniffi::Object)]
pub struct SvgExportJob {
    job: carto_session::SvgExportJob,
    /// The engine's current job registry, resolved when `run` starts: a
    /// session replaced (revert, open) between prepare and run must not
    /// receive a job into its closed registry.
    jobs: jobs::CurrentRegistry,
}

#[uniffi::export]
impl SvgExportJob {
    /// Write the SVG to `path` (and its linked images next to it),
    /// reporting each step to `listener`, which can cancel. Blocks until
    /// done; call it off the main thread.
    pub fn run(
        &self,
        path: String,
        listener: Option<std::sync::Arc<dyn ExportListener>>,
    ) -> Result<SvgExport, EngineError> {
        jobs::run_svg(&self.job, &self.jobs.get(), path, listener)
    }
}

/// A raster export with its scene built, from
/// `Engine.prepare_raster_export`. It holds nothing of the engine: run it
/// on a background thread and the canvas keeps drawing meanwhile.
#[derive(uniffi::Object)]
pub struct RasterExportJob {
    job: carto_session::RasterExportJob,
    /// The engine's current job registry, resolved when `run` starts: a
    /// session replaced (revert, open) between prepare and run must not
    /// receive a job into its closed registry.
    jobs: jobs::CurrentRegistry,
}

#[uniffi::export]
impl RasterExportJob {
    /// Image width in pixels.
    pub fn width(&self) -> u32 {
        self.job.size().0
    }

    /// Image height in pixels.
    pub fn height(&self) -> u32 {
        self.job.size().1
    }

    /// Render and write the image to `path` (and the world file and
    /// `.prj`), reporting each strip to `listener`, which can cancel.
    /// Blocks until done; call it off the main thread.
    pub fn run(
        &self,
        path: String,
        listener: Option<std::sync::Arc<dyn ExportListener>>,
    ) -> Result<RasterExport, EngineError> {
        jobs::run_raster(&self.job, &self.jobs.get(), path, listener)
    }
}

/// Whether the canvas view is moving; see `Engine.render_into_texture`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum CanvasFrame {
    /// Mid-gesture or mid-resize: the engine may draw its cached scene
    /// scaled and moved into the frame instead of rebuilding it.
    Live,
    /// The view at rest: drawn from a scene built for exactly this extent
    /// and size.
    Settled,
}

impl From<CanvasFrame> for carto_session::FrameKind {
    fn from(f: CanvasFrame) -> Self {
        match f {
            CanvasFrame::Live => carto_session::FrameKind::Live,
            CanvasFrame::Settled => carto_session::FrameKind::Settled,
        }
    }
}

/// Hears from the engine's render thread when a canvas scene is ready; see
/// `Engine.set_scene_observer`. Implemented in Swift by the canvas.
#[uniffi::export(with_foreign)]
pub trait SceneObserver: Send + Sync {
    /// A scene the canvas asked for is built: the next
    /// `render_into_texture` draws it. Called on the render thread, not the
    /// main thread; ask for a frame and return.
    fn scene_ready(&self);
}

/// The extent a `width`×`height` canvas (points) shows for `extent`: grown to
/// its aspect ratio around the centre, as the engine draws it. Measure pans
/// and zoom anchors against this.
#[uniffi::export]
pub fn fit_view_extent(extent: ViewExtent, width: f64, height: f64) -> ViewExtent {
    carto_session::fit_extent(extent.into(), width, height).into()
}

#[derive(uniffi::Object)]
pub struct Engine {
    session: std::sync::Arc<Mutex<Session>>,
    /// What `set_scene_observer` set, for the sessions of projects opened
    /// later.
    observer: Mutex<Option<carto_session::SceneObserver>>,
    /// What `set_change_observer` set; kept across sessions like `observer`.
    change_observer: Mutex<Option<std::sync::Arc<dyn ChangeObserver>>>,
    native_history_observer: Mutex<Option<std::sync::Arc<dyn NativeHistoryObserver>>>,
    /// The current session's job registry, replaced with the session, so
    /// `cancel_job` and the export jobs reach it without the engine lock.
    jobs: jobs::CurrentRegistry,
    /// Change events not yet delivered, in commit order; see
    /// [`Engine::deliver_pending`].
    outbox: Mutex<Outbox>,
    /// What `set_job_journal_directory` resolved (#538); applied to every
    /// later session like `job_observer`. `None`: no journal.
    job_journal_directory: Mutex<Option<std::path::PathBuf>>,
    native_frame_request: std::sync::atomic::AtomicU64,
    native_refusal: Mutex<Option<native_resources::NativeResourceRefusalReceipt>>,
    native_document: Mutex<carto_session::AgentDocumentControl>,
}

/// Change events waiting for the observer. Events go in while the session
/// lock is held, so the queue is in commit order whichever thread
/// committed; one thread at a time delivers.
#[derive(Default)]
struct Outbox {
    queue: std::collections::VecDeque<OutboxEvent>,
    last_native: Option<(uuid::Uuid, u64)>,
    /// A thread is delivering: it takes every event queued until the
    /// queue is empty, those of concurrent and nested calls included.
    delivering: bool,
}

enum OutboxEvent {
    Change(carto_session::ChangeEvent),
    NativeHistory(carto_session::AgentDocumentControl),
}

impl Engine {
    /// Make `session` the engine's, with the scene observer.
    fn replace_session(&self, session: Session) -> Result<(), EngineError> {
        self.with(|s| {
            s.replace_document(session)?;
            // Legacy native New/Open starts a manual caller, as before. Shared
            // registry replacement retains its CLI/agent invocation origin.
            s.set_change_origin(carto_session::ChangeOrigin::Manual);
            Ok(())
        })
    }

    /// Only snapshot capture and warning publication take the mutex. The
    /// injectable preparation step also lets the regression hold a slow
    /// scene build while another thread exercises the public engine API.
    fn svg_export_job_with(
        &self,
        width: u32,
        height: u32,
        options: &carto_session::SvgExportOptions,
        prepare: impl FnOnce(
            carto_session::SvgSceneSnapshot,
        ) -> Result<carto_session::SvgExportJob, SessionError>,
    ) -> Result<carto_session::SvgExportJob, EngineError> {
        let snapshot = self.with(|s| s.snapshot_svg_export(width, height, options))?;
        let version = snapshot.data_version();
        let result = prepare(snapshot);
        self.with(|s| s.complete_svg_export(version, &result))?;
        Ok(result?)
    }

    /// Run `f` on the session under the engine lock, then deliver the
    /// change events of what it committed to the change observer, after
    /// the lock is released so the observer may call back into the engine
    /// (#496; see [`ChangeObserver`] for the order). Only this function and
    /// [`replace_session`](Self::replace_session) drain the events; other
    /// modules wrap it rather than taking the lock.
    fn with<T>(
        &self,
        f: impl FnOnce(&mut Session) -> Result<T, SessionError>,
    ) -> Result<T, EngineError> {
        let s = self
            .session
            .lock()
            .map_err(|_| EngineError::Failed("engine lock poisoned".into()))?;
        self.run_and_deliver(s, f).map_err(Into::into)
    }

    /// [`with`](Self::with) for calls whose contract cannot fail: a
    /// poisoned lock still gives the session (a panic happened in another
    /// call; the session's state is what that call left).
    fn with_infallible<T>(&self, f: impl FnOnce(&mut Session) -> T) -> T {
        let s = self
            .session
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.run_and_deliver(s, f)
    }

    fn run_and_deliver<T>(
        &self,
        mut s: std::sync::MutexGuard<'_, Session>,
        f: impl FnOnce(&mut Session) -> T,
    ) -> T {
        let previous_registry = s.jobs();
        let previous_lifecycle = s.agent_document_control();
        let result = f(&mut s);
        let current_registry = s.jobs();
        let lifecycle = s.agent_document_control();
        if !std::sync::Arc::ptr_eq(&previous_registry, &current_registry) {
            // Every replacement route, including shared JSON adapters and
            // same-UUID Revert, invalidates old frame completion and recovery.
            // A rejected replacement keeps both the registry and receipt.
            self.begin_native_frame();
        }
        if !std::sync::Arc::ptr_eq(&previous_registry, &current_registry)
            || !previous_lifecycle.same_document(&lifecycle)
        {
            self.jobs.set(current_registry, lifecycle.clone());
        }
        // All replacement routes and identity adoption update this tiny native
        // close mirror before releasing Session; callers never select a session.
        let mut mirror = self
            .native_document
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let displaced = std::mem::replace(&mut *mirror, lifecycle);
        drop(mirror);
        drop(displaced);
        // No history transaction is ever open between two engine calls.
        debug_assert!(!s.history_is_open(), "a transaction outlived its call");
        self.queue_events(&mut s);
        drop(s);
        self.deliver_pending();
        result
    }

    /// Move the session's change events to the outbox. Called with the
    /// session lock held, so the outbox stays in commit order.
    fn queue_events(&self, s: &mut Session) {
        let events = s.take_change_events();
        let lifecycle = s.agent_document_control();
        let native = lifecycle
            .native_history_control()
            .publication_sequence(lifecycle.incarnation_id());
        let mut outbox = self
            .outbox
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(sequence) = native.filter(|sequence| *sequence != 0) {
            let stamp = (lifecycle.incarnation_id(), sequence);
            if outbox.last_native != Some(stamp) {
                outbox.last_native = Some(stamp);
                outbox
                    .queue
                    .push_back(OutboxEvent::NativeHistory(lifecycle));
            }
        }
        outbox
            .queue
            .extend(events.into_iter().map(OutboxEvent::Change));
    }

    /// Deliver queued events one at a time, in commit order, unless another
    /// call is already delivering: that one then delivers these too. No
    /// lock is held while the observer runs.
    fn deliver_pending(&self) {
        /// Lets another call deliver if the observer panics mid-delivery.
        struct Unwinding<'a>(&'a Mutex<Outbox>);
        impl Drop for Unwinding<'_> {
            fn drop(&mut self) {
                if std::thread::panicking()
                    && let Ok(mut outbox) = self.0.lock()
                {
                    outbox.delivering = false;
                }
            }
        }
        let lock = || {
            self.outbox
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        };
        {
            let mut outbox = lock();
            if outbox.delivering || outbox.queue.is_empty() {
                return;
            }
            outbox.delivering = true;
        }
        let _unwinding = Unwinding(&self.outbox);
        loop {
            let event = {
                let mut outbox = lock();
                match outbox.queue.pop_front() {
                    Some(event) => event,
                    None => {
                        // Under the outbox lock: an event queued after this
                        // finds no one delivering and delivers itself.
                        outbox.delivering = false;
                        return;
                    }
                }
            };
            match event {
                OutboxEvent::Change(event) => {
                    let observer = self
                        .change_observer
                        .lock()
                        .ok()
                        .and_then(|observer| observer.clone());
                    if let Some(observer) = observer {
                        observer.document_changed(event.into());
                    }
                }
                OutboxEvent::NativeHistory(control) => {
                    let observer = self
                        .native_history_observer
                        .lock()
                        .ok()
                        .and_then(|observer| observer.clone());
                    if let Some(observer) = observer {
                        observer.history_available(std::sync::Arc::new(DocumentLifecycleControl {
                            control,
                        }));
                    }
                }
            }
        }
    }
}

#[uniffi::export]
impl Engine {
    #[uniffi::constructor]
    pub fn new() -> std::sync::Arc<Self> {
        let mut session = Session::new("Untitled Map");
        // The process's connection profiles (#338); kept by every session
        // that replaces this one (`Session::replace_document`).
        session.set_credential_store(Some(catalog::credential_store()));
        let jobs = session.jobs();
        let native_document = session.agent_document_control();
        std::sync::Arc::new(Engine {
            session: std::sync::Arc::new(Mutex::new(session)),
            observer: Mutex::new(None),
            change_observer: Mutex::new(None),
            native_history_observer: Mutex::new(None),
            jobs: jobs::CurrentRegistry::new(jobs),
            outbox: Mutex::new(Outbox::default()),
            job_journal_directory: Mutex::new(None),
            native_frame_request: std::sync::atomic::AtomicU64::new(0),
            native_refusal: Mutex::new(None),
            native_document: Mutex::new(native_document),
        })
    }

    pub fn version(&self) -> String {
        env!("CARGO_PKG_VERSION").to_string()
    }

    pub fn new_project(&self, name: String) -> Result<(), EngineError> {
        self.replace_session(Session::new(name))
    }

    pub fn open_package(&self, path: String) -> Result<(), EngineError> {
        self.replace_session(Session::open_package(Path::new(&path))?)
    }

    pub fn save_package(&self, path: String) -> Result<(), EngineError> {
        let absolute =
            std::path::absolute(&path).map_err(|error| carto_session::SessionError::Write {
                path: Path::new(&path).to_owned(),
                error,
            })?;
        let prepared = self.prepare_package_write()?;
        let original = prepared
            .contents
            .original_package_dir()
            .or_else(|| absolute.exists().then_some(absolute.as_path()));
        prepared.contents.write_atomic(&absolute, original)?;
        self.with(|session| {
            session.record_package_write(&prepared.contents, absolute);
            Ok(())
        })
    }

    /// Published NSDocument fileURL only, never a temporary write candidate.
    /// Updates package assets/cache metadata without moving the working database.
    pub fn set_document_package_location(&self, path: Option<String>) -> Result<(), EngineError> {
        self.with(|session| session.set_native_package_location(path.map(std::path::PathBuf::from)))
    }

    pub fn project_json(&self) -> Result<String, EngineError> {
        self.with(|s| s.project_json())
    }

    pub fn manifest_json(&self) -> Result<String, EngineError> {
        self.with(|s| s.manifest_json())
    }

    pub fn load_project_json(&self, json: String) -> Result<(), EngineError> {
        self.with(|s| s.load_project_json(&json))
    }

    pub fn attach_database(&self, path: String) -> Result<(), EngineError> {
        self.with(|s| s.attach_database(Path::new(&path)))
    }

    pub fn list_layers(&self) -> Vec<LayerSummary> {
        self.session
            .lock()
            .map(|s| s.list_layers().into_iter().map(Into::into).collect())
            .unwrap_or_default()
    }

    pub fn import_vector(
        &self,
        path: String,
        name: Option<String>,
    ) -> Result<LayerSummary, EngineError> {
        self.with(|s| {
            s.import_vector(Path::new(&path), name.as_deref())
                .map(Into::into)
        })
    }

    pub fn set_layer_visibility(&self, id: String, visible: bool) -> Result<(), EngineError> {
        self.with(|s| s.set_layer_visibility(&id, visible))
    }

    pub fn remove_layer(&self, id: String) -> Result<(), EngineError> {
        self.with(|s| s.remove_layer(&id))
    }

    /// Remove layers from anywhere in the tree as one undo step and return
    /// how many were removed (a layer inside a removed group goes with it
    /// and is not counted); 0, with no undo step, for an empty list. Nothing
    /// is removed when any of them is missing or locked.
    pub fn remove_layers(&self, ids: Vec<String>) -> Result<u32, EngineError> {
        self.with(|s| s.remove_layers(&ids).map(|n| n as u32))
    }

    pub fn view_extent(&self) -> ViewExtent {
        self.session
            .lock()
            .map(|s| s.view_extent().into())
            .unwrap_or(ViewExtent {
                min_x: 0.0,
                min_y: 0.0,
                max_x: 1.0,
                max_y: 1.0,
            })
    }

    /// The scale denominator (the N of 1 : N) of the current view drawn
    /// `width` × `height` points (the canvas size, not pixels): the scale the
    /// renderer checks scale ranges and rules against.
    pub fn view_scale_denominator(&self, width: u32, height: u32) -> f64 {
        self.session
            .lock()
            .map(|s| s.view_scale_denominator(width, height))
            .unwrap_or(f64::NAN)
    }

    /// The layers the current view, drawn `width` × `height` points, leaves
    /// out because they or a group they are in are outside their scale
    /// range, in `list_layers` order.
    pub fn layers_hidden_by_scale(&self, width: u32, height: u32) -> Vec<ScaleHiddenLayer> {
        self.session
            .lock()
            .map(|s| {
                s.layers_hidden_by_scale(width, height)
                    .into_iter()
                    .map(Into::into)
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn set_view_extent(&self, extent: ViewExtent) -> Result<(), EngineError> {
        self.with(|s| s.set_view_extent(extent.into()))
    }

    pub fn zoom_to_all(&self) -> Result<bool, EngineError> {
        self.with(|s| s.zoom_to_all())
    }

    /// The extent that shows every layer, in map CRS units and padded 5 %:
    /// the view `zoom_to_all` sets, and an export's "All layers" extent.
    /// `None` when there is no data.
    pub fn data_extent(&self) -> Result<Option<ViewExtent>, EngineError> {
        self.with(|s| s.data_extent().map(|e| e.map(Into::into)))
    }

    pub fn export_database(&self, path: String) -> Result<bool, EngineError> {
        self.with(|s| s.export_database(Path::new(&path)))
    }

    /// Copy the file at `path` into the document's assets and return its
    /// name there (its file name, made unique: `pin-2.svg`), which an SVG
    /// marker's `asset` refers to. Kept in the engine until the document
    /// writes its package ([`asset_data`](Self::asset_data)). Not undoable.
    pub fn import_asset(&self, path: String) -> Result<String, EngineError> {
        self.with(|s| s.import_asset(Path::new(&path)))
    }

    /// The document's assets, by name.
    pub fn list_assets(&self) -> Vec<AssetInfo> {
        self.session
            .lock()
            .map(|s| s.list_assets().into_iter().map(Into::into).collect())
            .unwrap_or_default()
    }

    /// The contents of the asset `name`, for writing it into the package.
    pub fn asset_data(&self, name: String) -> Result<Vec<u8>, EngineError> {
        self.with(|s| s.asset_data(&name))
    }

    /// Replace the document's assets with `files`, as read from its
    /// package's `assets/`.
    pub fn set_assets(&self, files: Vec<AssetFile>) -> Result<(), EngineError> {
        self.with(|s| s.set_assets(files.into_iter().map(|f| (f.name, f.data)).collect()))
    }

    pub fn undo(&self) -> Result<Option<String>, EngineError> {
        self.with(|s| s.undo())
    }

    pub fn redo(&self) -> Result<Option<String>, EngineError> {
        self.with(|s| s.redo())
    }

    pub fn can_undo(&self) -> bool {
        self.session.lock().map(|s| s.can_undo()).unwrap_or(false)
    }

    pub fn can_redo(&self) -> bool {
        self.session.lock().map(|s| s.can_redo()).unwrap_or(false)
    }

    /// Render the current view to PNG. The Metal path replaces this for the
    /// interactive canvas; this stays for previews, Quick Look and the agent.
    /// The scene is built under the engine's lock and drawn without it, so
    /// the canvas keeps drawing meanwhile.
    pub fn render_png(&self, width: u32, height: u32) -> Result<Vec<u8>, EngineError> {
        let job = self.with(|s| s.prepare_render_png(width, height))?;
        Ok(job.png_bytes()?)
    }

    /// Problems in the last scene drawn by `render_png`, `render_svg`,
    /// `export_svg` or `render_into_texture` that did not stop it, one line
    /// each: e.g. a layer whose style SQL DuckDB rejected (drawn with
    /// defaults instead), or features whose SQL gave no usable colour. Empty
    /// after a clean render.
    pub fn last_render_warnings(&self) -> Vec<String> {
        self.session
            .lock()
            .map(|s| s.last_render_warnings())
            .unwrap_or_default()
    }

    /// The current view (or `options.extent`) as structured SVG on a
    /// `width`×`height` page of scene units (points): one `<g>` per layer, a
    /// `data-id` per feature, real `<text>`. For Copy as SVG; `export_svg`
    /// writes a file. The project and data version are captured under the
    /// engine lock; scene construction, label placement and writing run
    /// without it. A data edit during construction asks the caller to retry.
    pub fn render_svg(
        &self,
        width: u32,
        height: u32,
        options: SvgOptions,
    ) -> Result<SvgDocument, EngineError> {
        let extent = options.extent.map(Into::into);
        let options: carto_session::SvgOptions = options.into();
        let scene = carto_session::SvgExportOptions {
            precision: options.precision,
            extent,
            ..carto_session::SvgExportOptions::default()
        };
        let job = self.svg_export_job_with(
            width,
            height,
            &scene,
            carto_session::SvgSceneSnapshot::prepare,
        )?;
        Ok(job.render(&options)?.into())
    }

    /// Export the current view (or `options.extent`) to an SVG file at
    /// `path`, and with
    /// `link_images` its images next to it as `<stem>-image-<n>.png`.
    /// Returns the paths written. `prepare_svg_export` and
    /// `SvgExportJob.run` in one call: only snapshot capture and warning
    /// publication hold the engine lock.
    pub fn export_svg(
        &self,
        path: String,
        width: u32,
        height: u32,
        options: SvgExportOptions,
    ) -> Result<SvgExport, EngineError> {
        self.prepare_svg_export(width, height, options)?
            .run(path, None)
    }

    /// Build the scene of an SVG export (placing its labels) and return
    /// the job that writes it. The scene and labels are built from a
    /// snapshot without the engine's lock and cannot be cancelled;
    /// `SvgExportJob.run` writes the SVG and can. A zero width or height or
    /// a precision above 6 fails here. Concurrent data edits refuse the job
    /// with a retry message. A valid scene publishes `last_render_warnings`.
    pub fn prepare_svg_export(
        &self,
        width: u32,
        height: u32,
        options: SvgExportOptions,
    ) -> Result<std::sync::Arc<SvgExportJob>, EngineError> {
        let job = self.svg_export_job_with(
            width,
            height,
            &options.into(),
            carto_session::SvgSceneSnapshot::prepare,
        )?;
        Ok(std::sync::Arc::new(SvgExportJob {
            job,
            jobs: self.jobs.clone(),
        }))
    }

    /// Build the scene of a PNG or GeoTIFF export and return the job that
    /// writes it. The scene is built here, under the engine's lock, and
    /// cannot be cancelled; `RasterExportJob.run` renders without the
    /// lock, strip by strip, and can. The scene's warnings are
    /// `last_render_warnings` afterwards.
    pub fn prepare_raster_export(
        &self,
        options: RasterExportOptions,
    ) -> Result<std::sync::Arc<RasterExportJob>, EngineError> {
        let job = self.with(|s| s.prepare_raster_export(&options.into()))?;
        Ok(std::sync::Arc::new(RasterExportJob {
            job,
            jobs: self.jobs.clone(),
        }))
    }

    /// Draw the map at `extent` into a Metal texture, normally the current
    /// drawable of the canvas `MTKView`, with Skia's Metal backend.
    ///
    /// `device`, `queue` and `texture` are `id<MTLDevice>`,
    /// `id<MTLCommandQueue>` and `id<MTLTexture>` pointers
    /// (`Unmanaged.passUnretained(x).toOpaque()`) that stay alive for the
    /// call. The texture comes from that device, is `width`×`height` pixels in
    /// `.bgra8Unorm` and not framebuffer-only. `scale` is pixels per point.
    /// The drawing is submitted to `queue`; present the drawable with a
    /// command buffer from the same queue so it runs after the drawing. Keep
    /// passing the same device and queue: the engine keeps one GPU context
    /// for them. Call from one thread (the main thread in the app).
    ///
    /// `extent` is drawn grown to the texture's aspect (`fit_view_extent`).
    /// Pass `frame: .live` while a gesture or a resize is under way, so the
    /// cached scene is reused, and `.settled` once the view is at rest.
    ///
    /// The call never waits for the database: scenes are built on the
    /// engine's render thread. A frame whose scene is not built yet (a
    /// settled frame of a new extent or size, an edited layer) asks for it
    /// and draws the last scene moved into place meanwhile, or the empty
    /// map before the first; `last_frame_was_stale` then says so. When the
    /// scene is ready the observer of `set_scene_observer` is called; draw
    /// another frame then.
    #[allow(clippy::too_many_arguments)]
    pub fn render_into_texture(
        &self,
        device: u64,
        queue: u64,
        texture: u64,
        width: u32,
        height: u32,
        scale: f64,
        extent: ViewExtent,
        frame: CanvasFrame,
    ) -> Result<(), EngineError> {
        let request = self.begin_native_frame();
        if device == 0 || queue == 0 || texture == 0 {
            return Err(EngineError::Failed("null Metal object".into()));
        }
        let handle = |p: u64| std::ptr::with_exposed_provenance::<std::ffi::c_void>(p as usize);
        let target = MetalTarget {
            device: handle(device),
            queue: handle(queue),
            texture: handle(texture),
            width,
            height,
        };
        // SAFETY: the Swift caller passes live Metal objects as documented
        // above; UniFFI cannot express that contract in the signature.
        self.with(|s| {
            let result =
                unsafe { s.render_into_texture(&target, scale, extent.into(), frame.into()) };
            self.finish_native_frame(request, result.as_ref().err());
            result
        })
    }

    /// Whether the last `render_into_texture` frame drew an older scene (or
    /// the empty map) while the render thread builds the one it asked for.
    pub fn last_frame_was_stale(&self) -> bool {
        self.session
            .lock()
            .map(|s| s.last_frame_was_stale())
            .unwrap_or(false)
    }

    /// Call `observer.scene_ready()`, on the render thread, each time a
    /// canvas scene is built; `None` stops it. The engine keeps a strong
    /// reference, so the observer should not own the engine. Kept when a
    /// new project is opened in this engine.
    pub fn set_scene_observer(&self, observer: Option<std::sync::Arc<dyn SceneObserver>>) {
        let callback = observer.map(|o| -> carto_session::SceneObserver {
            std::sync::Arc::new(move || o.scene_ready())
        });
        if let Ok(mut observers) = self.observer.lock() {
            observers.clone_from(&callback);
        }
        if let Ok(mut s) = self.session.lock() {
            s.set_scene_observer(callback);
        }
    }

    /// The vector layer's style as JSON.
    pub fn get_style(&self, layer_id: String) -> Result<String, EngineError> {
        self.with(|s| s.style_json(&layer_id))
    }

    /// Replace the vector layer's style with validated JSON as one undo
    /// step. Returns `false` when the style is unchanged (no undo step).
    pub fn set_style(&self, layer_id: String, json: String) -> Result<bool, EngineError> {
        self.with(|s| s.set_style_json(&layer_id, &json))
    }

    /// Fill, stroke and stroke width of the layer's first rule, or `None`
    /// when any of them is a SQL expression.
    pub fn simple_style(&self, layer_id: String) -> Result<Option<SimpleStyle>, EngineError> {
        self.with(|s| s.simple_style(&layer_id).map(|o| o.map(Into::into)))
    }

    /// Set the non-`None` fields of `style` on the layer's first rule as one
    /// undo step. Returns `false` when nothing changed (no undo step).
    pub fn set_simple_style(
        &self,
        layer_id: String,
        style: SimpleStyle,
    ) -> Result<bool, EngineError> {
        self.with(|s| s.set_simple_style(&layer_id, &style.into()))
    }

    /// The layer-wide label size, colour and halo width of the layer's first
    /// rule's first label layer; `None` without one or when a value is SQL.
    pub fn simple_label(&self, layer_id: String) -> Result<Option<SimpleLabel>, EngineError> {
        self.with(|s| s.simple_label(&layer_id).map(|o| o.map(Into::into)))
    }

    /// Set the non-`None` fields of `label` on the layer's first label layer
    /// as one undo step. Returns `false` when nothing changed (no undo step).
    pub fn set_simple_label(
        &self,
        layer_id: String,
        label: SimpleLabel,
    ) -> Result<bool, EngineError> {
        self.with(|s| s.set_simple_label(&layer_id, &label.into()))
    }

    /// Change the map CRS (`EPSG:8857`, `ESRI:54030`, a PROJ string, WKT) and
    /// zoom to the data in it, as one undo step. Returns `false` when the
    /// project is already in that CRS (no undo step); invalid input changes
    /// nothing.
    pub fn set_crs(&self, crs: String) -> Result<bool, EngineError> {
        self.with(|s| s.set_crs(&crs))
    }

    /// The map CRS, e.g. `EPSG:3857`.
    pub fn crs(&self) -> String {
        self.session.lock().map(|s| s.crs()).unwrap_or_default()
    }

    /// Map axis units from the local CRS definition. Takes no session lock.
    pub fn horizontal_unit(&self, crs: String) -> Option<String> {
        carto_session::horizontal_unit(&crs)
    }

    /// The projection picker's search (#26): CRSs of the PROJ database
    /// matching `query` (a code such as `2056` or `EPSG:2056`, or words of
    /// a name or area of use), best first, at most `limit`. Takes no lock.
    pub fn search_crs(&self, query: String, limit: u32) -> Vec<CrsEntry> {
        carto_session::search_crs(&query, limit as usize)
            .into_iter()
            .map(Into::into)
            .collect()
    }

    /// Projections for the data's extent, best first, each with a reason;
    /// the world's for a project without data.
    pub fn suggest_crs(&self) -> Result<Vec<CrsSuggestion>, EngineError> {
        self.with(|s| s.suggest_crs())
            .map(|v| v.into_iter().map(Into::into).collect())
    }

    /// A `width` × `height` PNG of the map in `crs`, zoomed to the data,
    /// without changing the project or its history. Invalid input throws
    /// the message `set_crs` would. It holds the engine lock while it
    /// renders: call it off the main thread, for small images (about
    /// 240 × 150), one at a time.
    pub fn preview_in_crs(
        &self,
        crs: String,
        width: u32,
        height: u32,
    ) -> Result<Vec<u8>, EngineError> {
        self.with(|s| s.preview_in_crs(&crs, width, height))
    }

    // Layer tree. Each edit is one undo step; those returning `false` changed
    // nothing and recorded no step. Locked layers (and anything in a locked
    // group) refuse every edit but visibility and unlocking.

    /// Rename a layer. Returns `false` when the name is unchanged.
    pub fn rename_layer(&self, id: String, name: String) -> Result<bool, EngineError> {
        self.with(|s| s.rename_layer(&id, &name))
    }

    /// Move a layer to `index` among the children of the group `parent_id`
    /// (`None`: the top level). `index` is where it ends up, counting its new
    /// siblings without it, and is clamped to the end.
    pub fn move_layer(
        &self,
        id: String,
        parent_id: Option<String>,
        index: u32,
    ) -> Result<bool, EngineError> {
        self.with(|s| s.move_layer(&id, parent_id.as_deref(), index as usize))
    }

    /// Put layers into a new group at the place of the first of them in
    /// drawing order, and return the group.
    pub fn group_layers(
        &self,
        ids: Vec<String>,
        name: String,
    ) -> Result<LayerSummary, EngineError> {
        self.with(|s| s.group_layers(&ids, &name).map(Into::into))
    }

    /// Replace a group by its children, in its place.
    pub fn ungroup_layer(&self, id: String) -> Result<(), EngineError> {
        self.with(|s| s.ungroup_layer(&id))
    }

    /// Opacity from 0 (transparent) to 1; for a group, of the group drawn as
    /// a whole.
    pub fn set_layer_opacity(&self, id: String, opacity: f32) -> Result<bool, EngineError> {
        self.with(|s| s.set_layer_opacity(&id, opacity))
    }

    /// Blend mode by name, one of `blend_modes()`.
    pub fn set_layer_blend(&self, id: String, blend: String) -> Result<bool, EngineError> {
        self.with(|s| s.set_layer_blend(&id, &blend))
    }

    /// Scale range as scale denominators; `None` leaves that end open.
    pub fn set_layer_scale_range(
        &self,
        id: String,
        min_scale: Option<f64>,
        max_scale: Option<f64>,
    ) -> Result<bool, EngineError> {
        self.with(|s| s.set_layer_scale_range(&id, min_scale, max_scale))
    }

    /// Lock or unlock a layer; works on locked layers too.
    pub fn set_layer_locked(&self, id: String, locked: bool) -> Result<bool, EngineError> {
        self.with(|s| s.set_layer_locked(&id, locked))
    }

    /// Protect a layer from the assistant, or allow its changes again; works
    /// on locked layers too. The user's own edits are unaffected.
    pub fn set_layer_assistant_protected(
        &self,
        id: String,
        protected: bool,
    ) -> Result<bool, EngineError> {
        self.with(|s| s.set_layer_assistant_protected(&id, protected))
    }
}

// Projection picker (#26) --------------------------------------------------

/// An area in longitude and latitude degrees. `west > east` for an area
/// that crosses the antimeridian.
#[derive(Debug, Clone, Copy, PartialEq, uniffi::Record)]
pub struct LonLatBounds {
    pub west: f64,
    pub south: f64,
    pub east: f64,
    pub north: f64,
}

/// A CRS of the PROJ database, as `Engine.search_crs` lists it.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct CrsEntry {
    /// `AUTHORITY:CODE`, e.g. `EPSG:2056`: what `Engine.set_crs` takes.
    pub crs: String,
    /// E.g. `CH1903+ / LV95`.
    pub name: String,
    /// `geographic` or `projected`.
    pub kind: String,
    pub deprecated: bool,
    /// The area of use, e.g. `Liechtenstein; Switzerland.`.
    pub area: Option<String>,
    pub bounds: Option<LonLatBounds>,
    /// The projection method; `None` for a geographic CRS.
    pub method: Option<String>,
}

impl From<carto_session::CrsEntry> for CrsEntry {
    fn from(e: carto_session::CrsEntry) -> Self {
        CrsEntry {
            crs: e.crs,
            name: e.name,
            kind: e.kind.as_str().to_string(),
            deprecated: e.deprecated,
            area: e.area,
            bounds: e.bounds.map(|b| LonLatBounds {
                west: b.min_x,
                south: b.min_y,
                east: b.max_x,
                north: b.max_y,
            }),
            method: e.method,
        }
    }
}

/// A projection `Engine.suggest_crs` proposes for the data, and why.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CrsSuggestion {
    /// An auth code or a PROJ string, for `Engine.set_crs`.
    pub crs: String,
    pub name: String,
    pub reason: String,
}

impl From<carto_session::CrsSuggestion> for CrsSuggestion {
    fn from(s: carto_session::CrsSuggestion) -> Self {
        CrsSuggestion {
            crs: s.crs,
            name: s.name,
            reason: s.reason,
        }
    }
}

// Style library (#27) ------------------------------------------------------

/// A style preset of the library: a complete style for one kind of
/// geometry, applied with `Engine.apply_style_preset`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct StylePresetSummary {
    pub id: String,
    pub name: String,
    pub description: String,
    /// `polygon`, `line` or `point`.
    pub geometry: String,
}

impl From<carto_session::StylePresetSummary> for StylePresetSummary {
    fn from(p: carto_session::StylePresetSummary) -> Self {
        StylePresetSummary {
            id: p.id,
            name: p.name,
            description: p.description,
            geometry: p.geometry,
        }
    }
}

/// A named colour ramp: its evenly spaced stops, and the name style SQL's
/// `color_ramp(name, t)` takes.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ColorRamp {
    pub name: String,
    /// `sequential`, `diverging` or `qualitative`.
    pub kind: String,
    pub stops: Vec<StyleColor>,
}

impl From<carto_session::ColorRamp> for ColorRamp {
    fn from(r: carto_session::ColorRamp) -> Self {
        ColorRamp {
            name: r.name,
            kind: r.kind.as_str().to_string(),
            stops: r.stops.into_iter().map(Into::into).collect(),
        }
    }
}

/// A named colour of the swatch palette, in a group such as `Water`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Swatch {
    pub group: String,
    pub name: String,
    pub color: StyleColor,
}

impl From<carto_session::Swatch> for Swatch {
    fn from(s: carto_session::Swatch) -> Self {
        Swatch {
            group: s.group,
            name: s.name,
            color: s.color.into(),
        }
    }
}

#[uniffi::export]
impl Engine {
    /// The style library's presets, in the order import matches them.
    pub fn list_style_presets(&self) -> Vec<StylePresetSummary> {
        self.session
            .lock()
            .map(|s| s.list_style_presets().into_iter().map(Into::into).collect())
            .unwrap_or_default()
    }

    /// Give the vector layer the preset's style as one undo step. Returns
    /// `false` when the style is unchanged (no undo step); an unknown preset
    /// or a locked layer is an error.
    pub fn apply_style_preset(
        &self,
        layer_id: String,
        preset_id: String,
    ) -> Result<bool, EngineError> {
        self.with(|s| s.apply_style_preset(&layer_id, &preset_id))
    }

    /// The colour ramps `color_ramp(name, t)` knows.
    pub fn color_ramps(&self) -> Vec<ColorRamp> {
        self.session
            .lock()
            .map(|s| s.color_ramps().into_iter().map(Into::into).collect())
            .unwrap_or_default()
    }

    /// The swatch palette: named colours in groups.
    pub fn swatches(&self) -> Vec<Swatch> {
        self.session
            .lock()
            .map(|s| s.swatches().into_iter().map(Into::into).collect())
            .unwrap_or_default()
    }
}

// Label overrides (#21) ----------------------------------------------------

/// A point in a layer's CRS: longitude and latitude for a geographic layer.
#[derive(Debug, Clone, Copy, PartialEq, uniffi::Record)]
pub struct MapPoint {
    pub x: f64,
    pub y: f64,
}

/// A point on the canvas, in points from its top left.
#[derive(Debug, Clone, Copy, PartialEq, uniffi::Record)]
pub struct CanvasPoint {
    pub x: f32,
    pub y: f32,
}

impl From<[f32; 2]> for CanvasPoint {
    fn from(p: [f32; 2]) -> Self {
        CanvasPoint { x: p[0], y: p[1] }
    }
}

/// A hand edit of one feature's label: every field `None` (or `false`)
/// leaves that aspect automatic.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct LabelOverride {
    /// Where the label's anchor (the centre of its first baseline) goes, in
    /// the layer's CRS; `Engine.label_anchor_from_canvas` gives it for a
    /// canvas point. The label is placed there whatever is in the way.
    pub position: Option<MapPoint>,
    /// Degrees clockwise from horizontal.
    pub rotation_deg: Option<f64>,
    pub hidden: bool,
    /// Replaces the style's text.
    pub text: Option<String>,
}

impl From<carto_session::LabelOverride> for LabelOverride {
    fn from(o: carto_session::LabelOverride) -> Self {
        LabelOverride {
            position: o.position.map(|[x, y]| MapPoint { x, y }),
            rotation_deg: o.rotation_deg,
            hidden: o.hidden,
            text: o.text,
        }
    }
}

impl From<LabelOverride> for carto_session::LabelOverride {
    fn from(o: LabelOverride) -> Self {
        carto_session::LabelOverride {
            position: o.position.map(|p| [p.x, p.y]),
            rotation_deg: o.rotation_deg,
            hidden: o.hidden,
            text: o.text,
        }
    }
}

/// One feature's label override: `Engine.label_overrides` lists them.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FeatureLabelOverride {
    pub feature_id: i64,
    pub label_override: LabelOverride,
}

/// A label the last canvas frame drew, in that frame's canvas points.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PlacedLabel {
    /// Exact zero-based style indices for this rendered copy.
    pub rule: Option<u64>,
    pub symbol: Option<u64>,
    pub follows_path: bool,
    pub layer_id: String,
    pub feature_id: i64,
    pub text: String,
    /// The box around the glyphs, turned with the text: top left, top
    /// right, bottom right, bottom left.
    pub quad: Vec<CanvasPoint>,
    /// The centre of the first baseline.
    pub anchor: CanvasPoint,
    pub rotation_deg: f32,
    pub overridden: bool,
}

impl From<carto_session::PlacedLabel> for PlacedLabel {
    fn from(l: carto_session::PlacedLabel) -> Self {
        PlacedLabel {
            rule: l.source.map(|s| s.class[0] as u64),
            symbol: l.source.map(|s| s.class[1] as u64),
            follows_path: l.source.is_some_and(|s| s.follows_path),
            layer_id: l.layer_id,
            feature_id: l.feature_id,
            text: l.text,
            quad: l.quad.into_iter().map(Into::into).collect(),
            anchor: l.anchor.into(),
            rotation_deg: l.rotation_deg,
            overridden: l.overridden,
        }
    }
}

#[uniffi::export]
impl Engine {
    /// Set the label override of feature `feature_id` of a vector layer as
    /// one undo step. Returns `false` when it is unchanged (no undo step);
    /// an override with every field unset removes the feature's.
    pub fn set_label_override(
        &self,
        layer_id: String,
        feature_id: i64,
        label_override: LabelOverride,
    ) -> Result<bool, EngineError> {
        self.with(|s| s.set_label_override(&layer_id, feature_id, label_override.into()))
    }

    /// Put one feature's label back to automatic placement, as one undo
    /// step. Returns `false` when it had no override.
    pub fn clear_label_override(
        &self,
        layer_id: String,
        feature_id: i64,
    ) -> Result<bool, EngineError> {
        self.with(|s| s.clear_label_override(&layer_id, feature_id))
    }

    /// Put every label of a layer back to automatic placement, as one undo
    /// step. Returns `false` when it had no override.
    pub fn clear_label_overrides(&self, layer_id: String) -> Result<bool, EngineError> {
        self.with(|s| s.clear_label_overrides(&layer_id))
    }

    /// A vector layer's label overrides, in feature-id order.
    pub fn label_overrides(
        &self,
        layer_id: String,
    ) -> Result<Vec<FeatureLabelOverride>, EngineError> {
        self.with(|s| {
            Ok(s.label_overrides(&layer_id)?
                .into_iter()
                .map(|(feature_id, o)| FeatureLabelOverride {
                    feature_id,
                    label_override: o.into(),
                })
                .collect())
        })
    }

    /// The labels the last canvas frame drew, in its canvas points; empty
    /// before the first frame.
    pub fn placed_labels(&self) -> Vec<PlacedLabel> {
        self.session
            .lock()
            .map(|s| s.placed_labels().into_iter().map(Into::into).collect())
            .unwrap_or_default()
    }

    /// A bounded report for the last settled scene. No database or render work.
    pub fn canvas_label_diagnostics(&self) -> Result<String, EngineError> {
        self.with(|s| {
            serde_json::to_string(&s.canvas_label_diagnostics()?)
                .map_err(|e| SessionError::Other(e.to_string()))
        })
    }

    /// The canvas point (`x_pt`, `y_pt`) of the last frame in the layer's
    /// CRS: the position a label override takes to put its anchor there.
    pub fn label_anchor_from_canvas(
        &self,
        layer_id: String,
        x_pt: f64,
        y_pt: f64,
    ) -> Result<MapPoint, EngineError> {
        self.with(|s| {
            let [x, y] = s.label_anchor_from_canvas(&layer_id, x_pt, y_pt)?;
            Ok(MapPoint { x, y })
        })
    }
}

/// Who made a change; see `Engine.set_change_origin`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ChangeOrigin {
    Manual,
    Agent,
    Cli,
}

impl From<ChangeOrigin> for carto_session::ChangeOrigin {
    fn from(o: ChangeOrigin) -> Self {
        match o {
            ChangeOrigin::Manual => carto_session::ChangeOrigin::Manual,
            ChangeOrigin::Agent => carto_session::ChangeOrigin::Agent,
            ChangeOrigin::Cli => carto_session::ChangeOrigin::Cli,
        }
    }
}

impl From<carto_session::ChangeOrigin> for ChangeOrigin {
    fn from(o: carto_session::ChangeOrigin) -> Self {
        match o {
            carto_session::ChangeOrigin::Manual => ChangeOrigin::Manual,
            carto_session::ChangeOrigin::Agent => ChangeOrigin::Agent,
            carto_session::ChangeOrigin::Cli => ChangeOrigin::Cli,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ChangeKind {
    Apply,
    Undo,
    Redo,
}

impl From<carto_session::ChangeKind> for ChangeKind {
    fn from(k: carto_session::ChangeKind) -> Self {
        match k {
            carto_session::ChangeKind::Apply => ChangeKind::Apply,
            carto_session::ChangeKind::Undo => ChangeKind::Undo,
            carto_session::ChangeKind::Redo => ChangeKind::Redo,
        }
    }
}

/// What part of a layer or the document a commit changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ChangeFacet {
    Tree,
    Style,
    Labels,
    Terrain,
    Data,
    View,
    Document,
    /// A page's existence, setup or artwork (#837).
    Page,
}

impl From<carto_session::ChangeFacet> for ChangeFacet {
    fn from(f: carto_session::ChangeFacet) -> Self {
        use carto_session::ChangeFacet as F;
        match f {
            F::Tree => ChangeFacet::Tree,
            F::Style => ChangeFacet::Style,
            F::Labels => ChangeFacet::Labels,
            F::Terrain => ChangeFacet::Terrain,
            F::Data => ChangeFacet::Data,
            F::View => ChangeFacet::View,
            F::Document => ChangeFacet::Document,
            F::Page => ChangeFacet::Page,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ChangedLayer {
    pub id: String,
    pub revision: u64,
    pub facets: Vec<ChangeFacet>,
}

/// One committed change (apply, undo or redo); see `ChangeObserver`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ChangeEvent {
    pub revision: u64,
    pub origin: ChangeOrigin,
    pub kind: ChangeKind,
    pub label: String,
    pub document: Vec<ChangeFacet>,
    pub layers: Vec<ChangedLayer>,
}

impl From<carto_session::ChangeEvent> for ChangeEvent {
    fn from(e: carto_session::ChangeEvent) -> Self {
        ChangeEvent {
            revision: e.revision,
            origin: e.origin.into(),
            kind: e.kind.into(),
            label: e.label,
            document: e.document.into_iter().map(Into::into).collect(),
            layers: e
                .layers
                .into_iter()
                .map(|l| ChangedLayer {
                    id: l.id.to_string(),
                    revision: l.revision,
                    facets: l.facets.into_iter().map(Into::into).collect(),
                })
                .collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LayerRevision {
    pub id: String,
    pub revision: u64,
}

/// The document's identity and revisions (`carto describe`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DocumentInfo {
    pub document_id: String,
    pub parent_document_id: Option<String>,
    pub revision: u64,
    pub schema_version: u32,
    /// The older schema the read source was migrated from while its
    /// assigned id is not yet on disk (#521); the document needs a save.
    pub migrated_from_schema: Option<u32>,
    pub name: String,
    pub crs: String,
    pub layers: Vec<LayerRevision>,
}

impl From<carto_session::DocumentInfo> for DocumentInfo {
    fn from(i: carto_session::DocumentInfo) -> Self {
        DocumentInfo {
            document_id: i.document_id.to_string(),
            parent_document_id: i.parent_document_id.map(|id| id.to_string()),
            revision: i.revision,
            schema_version: i.schema_version,
            migrated_from_schema: i.migrated_from_schema,
            name: i.name,
            crs: i.crs,
            layers: i
                .layers
                .into_iter()
                .map(|l| LayerRevision {
                    id: l.id.to_string(),
                    revision: l.revision,
                })
                .collect(),
        }
    }
}

/// Hears about every committed change to the document; see
/// `Engine.set_change_observer`.
#[uniffi::export(with_foreign)]
pub trait ChangeObserver: Send + Sync {
    /// Called once per commit, in commit order (increasing `revision`)
    /// across all threads, with no engine lock held, so it may call back
    /// into the engine. It runs on the thread of a mutating engine call:
    /// the one that committed, unless another call was delivering at the
    /// time, which then delivers this event too, after its own. A commit
    /// made from inside `document_changed` is delivered after it returns
    /// and after the events queued before it, not nested inside it.
    fn document_changed(&self, event: ChangeEvent);
}

#[uniffi::export]
impl Engine {
    /// The document's stable identity (a UUID string).
    pub fn document_id(&self) -> String {
        self.session
            .lock()
            .map(|s| s.document_id().to_string())
            .unwrap_or_default()
    }

    /// The document this one was copied from by Save As, if any.
    pub fn parent_document_id(&self) -> Option<String> {
        self.session
            .lock()
            .ok()
            .and_then(|s| s.parent_document_id().map(|id| id.to_string()))
    }

    /// The project revision: +1 on every committed change, undo and redo.
    pub fn revision(&self) -> u64 {
        self.session.lock().map(|s| s.revision()).unwrap_or(0)
    }

    /// The revision of the last commit that touched the layer.
    pub fn layer_revision(&self, layer_id: String) -> Result<u64, EngineError> {
        self.with(|s| s.layer_revision(&layer_id))
    }

    pub fn document_info(&self) -> DocumentInfo {
        self.with_infallible(|s| s.document_info().into())
    }

    /// Declare who makes the changes from now on (`Manual` for a new or
    /// opened document). The agent sets `Agent` around its commits.
    pub fn set_change_origin(&self, origin: ChangeOrigin) {
        if let Ok(mut s) = self.session.lock() {
            s.set_change_origin(origin.into());
        }
    }

    pub fn change_origin(&self) -> ChangeOrigin {
        self.session
            .lock()
            .map(|s| s.change_origin().into())
            .unwrap_or(ChangeOrigin::Manual)
    }

    /// Call `observer.document_changed` once per commit; `None` stops it.
    /// Kept when a new project is opened in this engine. Opening another
    /// document or a new project is no event: read `document_id` and
    /// `revision` after it. Reopening the same document (Revert) is one
    /// event, label "Replace document", every document facet and no
    /// layers: anything may have changed, so re-read the document.
    pub fn set_change_observer(&self, observer: Option<std::sync::Arc<dyn ChangeObserver>>) {
        if let Ok(mut current) = self.change_observer.lock() {
            *current = observer;
        }
    }

    /// Give the document a new identity, the old one becoming its parent
    /// (a duplicate). Bumps the revision; not undoable. Returns the new id.
    /// Save As does not call this before writing: it writes
    /// `PreparedPackageContents.with_new_document_identity` and adopts that
    /// identity once the save succeeded (`adopt_document_identity`).
    pub fn fork_document_identity(&self) -> String {
        self.with_infallible(|s| s.fork_document_identity().to_string())
    }

    /// Take on the identity of a copy written with
    /// `PreparedPackageContents.with_new_document_identity`, once its Save
    /// As succeeded: the same commit as `fork_document_identity`, with the
    /// copy's id. Returns `false`, changing nothing, when the contents are
    /// not this document's (another session, or already adopted).
    pub fn adopt_document_identity(
        &self,
        contents: std::sync::Arc<PreparedPackageContents>,
    ) -> bool {
        self.with_infallible(|s| s.adopt_document_identity(&contents.contents))
    }

    /// Fail with "document changed: …" when `expected` is given and the
    /// project is at another revision.
    pub fn check_revision(&self, expected: Option<u64>) -> Result<(), EngineError> {
        self.with(|s| s.check_revision(expected))
    }
}

/// Project JSON without its revision, for tests comparing a document's
/// content across commits (an undo restores the content, not the revision).
#[cfg(test)]
pub(crate) fn content_json(json: &str) -> serde_json::Value {
    let mut value: serde_json::Value = serde_json::from_str(json).expect("project JSON");
    value
        .as_object_mut()
        .expect("a project object")
        .remove("revision");
    value
}

#[cfg(test)]
mod revision_tests {
    use super::*;
    use std::sync::{Arc, Mutex as StdMutex, Weak};

    /// Records each event with the revision it read back from the engine
    /// inside the callback.
    struct Recorder {
        engine: StdMutex<Weak<Engine>>,
        seen: StdMutex<Vec<(ChangeEvent, u64)>>,
    }

    impl ChangeObserver for Recorder {
        fn document_changed(&self, event: ChangeEvent) {
            let engine = self.engine.lock().unwrap().upgrade().unwrap();
            // Re-entrant: would deadlock if delivered under the lock.
            let now = engine.revision();
            assert!(engine.check_revision(Some(now)).is_ok());
            self.seen.lock().unwrap().push((event, now));
        }
    }

    #[test]
    fn change_events_reach_the_observer_outside_the_lock() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("square.geojson");
        std::fs::write(
            &path,
            r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},
            "geometry":{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,1],[0,0]]]}}]}"#,
        )
        .unwrap();
        let engine = Engine::new();
        let recorder = Arc::new(Recorder {
            engine: StdMutex::new(Arc::downgrade(&engine)),
            seen: StdMutex::new(Vec::new()),
        });
        engine.set_change_observer(Some(recorder.clone()));
        assert_eq!(engine.revision(), 0);
        let layer = engine
            .import_vector(path.to_string_lossy().into(), None)
            .unwrap();
        engine.set_change_origin(ChangeOrigin::Agent);
        engine
            .set_layer_visibility(layer.id.clone(), false)
            .unwrap();
        engine.undo().unwrap();
        engine.set_change_origin(ChangeOrigin::Manual);
        assert!(engine.check_revision(Some(0)).is_err());
        assert_eq!(engine.layer_revision(layer.id.clone()).unwrap(), 3);

        let seen = recorder.seen.lock().unwrap().clone();
        assert_eq!(
            seen.iter()
                .map(|(e, now)| (e.revision, *now, e.origin, e.kind))
                .collect::<Vec<_>>(),
            [
                (1, 1, ChangeOrigin::Manual, ChangeKind::Apply),
                (2, 2, ChangeOrigin::Agent, ChangeKind::Apply),
                (3, 3, ChangeOrigin::Agent, ChangeKind::Undo),
            ]
        );
        assert_eq!(
            seen[1].0.layers,
            [ChangedLayer {
                id: layer.id.clone(),
                revision: 2,
                facets: vec![ChangeFacet::Tree]
            }]
        );

        // The observer survives a new project; the origin starts as Manual.
        let first = engine.document_id();
        engine.set_change_origin(ChangeOrigin::Agent);
        engine.new_project("Next".into()).unwrap();
        assert_eq!(engine.change_origin(), ChangeOrigin::Manual);
        assert_ne!(engine.document_id(), first);
        assert_eq!(engine.revision(), 0);
        let forked = engine.fork_document_identity();
        assert_eq!(engine.document_id(), forked);
        assert!(engine.parent_document_id().is_some());
        let info = engine.document_info();
        assert_eq!((info.revision, info.schema_version), (1, 6));
        let last = recorder.seen.lock().unwrap().last().unwrap().0.clone();
        assert_eq!(last.document, [ChangeFacet::Document]);
        assert_eq!(last.origin, ChangeOrigin::Manual);
        assert!(engine.session.try_lock().is_ok(), "no lock left held");
    }

    /// No history transaction is observable open across a call, a failed
    /// one included, and reopening the same document (Revert) moves the
    /// revision on rather than back.
    #[test]
    fn calls_leave_no_transaction_open_and_revert_continues_the_revision() {
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("Map.bcarto");
        let engine = Engine::new();
        let open = || engine.session.lock().unwrap().history_is_open();
        assert!(
            engine
                .import_vector("/nonexistent.geojson".into(), None)
                .is_err()
        );
        assert!(!open());
        assert!(engine.set_crs("EPSG:4326".into()).unwrap());
        engine
            .save_package(package.to_string_lossy().into())
            .unwrap();
        assert!(!open());
        engine.undo().unwrap();
        assert_eq!(engine.revision(), 2);
        let id = engine.document_id();
        engine
            .open_package(package.to_string_lossy().into())
            .unwrap();
        assert_eq!(engine.document_id(), id);
        assert_eq!(engine.revision(), 3, "saved at 1, last seen at 2");
        assert!(!open());
    }

    /// Records event revisions; on `trigger` commits once more from inside
    /// the callback.
    struct Nested {
        engine: StdMutex<Weak<Engine>>,
        layer: String,
        trigger: u64,
        seen: StdMutex<Vec<u64>>,
    }

    impl ChangeObserver for Nested {
        fn document_changed(&self, event: ChangeEvent) {
            self.seen.lock().unwrap().push(event.revision);
            if event.revision == self.trigger {
                let engine = self.engine.lock().unwrap().upgrade().unwrap();
                engine.set_layer_opacity(self.layer.clone(), 0.25).unwrap();
                // Delivered after this callback returns, not inside it.
                assert_eq!(*self.seen.lock().unwrap().last().unwrap(), event.revision);
            }
        }
    }

    fn square(dir: &tempfile::TempDir) -> String {
        let path = dir.path().join("square.geojson");
        std::fs::write(
            &path,
            r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},
            "geometry":{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,1],[0,0]]]}}]}"#,
        )
        .unwrap();
        path.to_string_lossy().into()
    }

    /// A commit the observer makes while a call's events are being
    /// delivered comes after the rest of them: commit order holds.
    #[test]
    fn a_commit_from_inside_the_observer_is_delivered_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::new();
        let layer = engine.import_vector(square(&dir), None).unwrap();
        let observer = Arc::new(Nested {
            engine: StdMutex::new(Arc::downgrade(&engine)),
            layer: layer.id.clone(),
            trigger: 2,
            seen: StdMutex::new(Vec::new()),
        });
        engine.set_change_observer(Some(observer.clone()));
        // One call, two commits (2 and 3); the observer commits 4 on 2.
        let id = layer.id.clone();
        engine
            .with(|s| {
                s.set_layer_visibility(&id, false)?;
                s.set_layer_visibility(&id, true)
            })
            .unwrap();
        assert_eq!(*observer.seen.lock().unwrap(), [2, 3, 4]);
        assert_eq!(engine.revision(), 4);
    }

    /// Commits on several threads reach the observer once each, in
    /// revision order.
    #[test]
    fn concurrent_commits_are_delivered_in_revision_order() {
        struct Order(StdMutex<Vec<u64>>);
        impl ChangeObserver for Order {
            fn document_changed(&self, event: ChangeEvent) {
                std::thread::yield_now();
                self.0.lock().unwrap().push(event.revision);
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::new();
        let layers: Vec<String> = (0..4)
            .map(|_| engine.import_vector(square(&dir), None).unwrap().id)
            .collect();
        let order = Arc::new(Order(StdMutex::new(Vec::new())));
        engine.set_change_observer(Some(order.clone()));
        std::thread::scope(|scope| {
            for layer in &layers {
                let engine = &engine;
                scope.spawn(move || {
                    for i in 0..25 {
                        engine
                            .set_layer_visibility(layer.clone(), i % 2 == 0)
                            .unwrap();
                    }
                });
            }
        });
        let seen = order.0.lock().unwrap().clone();
        assert_eq!(seen, (5..=104).collect::<Vec<u64>>());
    }

    /// Revert (reopening the same document) is one whole-document event;
    /// opening another document is none.
    #[test]
    fn reopening_the_same_document_is_one_event() {
        struct Count(StdMutex<Vec<ChangeEvent>>);
        impl ChangeObserver for Count {
            fn document_changed(&self, event: ChangeEvent) {
                self.0.lock().unwrap().push(event);
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let package: String = dir.path().join("Map.bcarto").to_string_lossy().into();
        let engine = Engine::new();
        engine.save_package(package.clone()).unwrap();
        let events = Arc::new(Count(StdMutex::new(Vec::new())));
        engine.set_change_observer(Some(events.clone()));
        engine.open_package(package.clone()).unwrap();
        let seen = events.0.lock().unwrap().clone();
        assert_eq!(seen.len(), 1);
        assert_eq!(
            (seen[0].revision, seen[0].label.as_str()),
            (1, "Replace document")
        );
        assert_eq!(seen[0].document.len(), 8, "every facet");
        let other = Engine::new();
        other.set_change_observer(Some(events.clone()));
        other.open_package(package).unwrap();
        assert_eq!(
            events.0.lock().unwrap().len(),
            1,
            "another engine's document"
        );
    }

    /// Save As writes a copy with a new identity and the engine takes it
    /// on only through `adopt_document_identity`.
    #[test]
    fn save_as_contents_carry_a_new_identity_until_adopted() {
        let engine = Engine::new();
        let original = engine.document_id();
        let contents = engine.prepare_package_write().unwrap();
        assert_eq!(contents.document_id(), original);
        let copy = contents.with_new_document_identity().unwrap();
        assert_ne!(copy.document_id(), original);
        assert_eq!(copy.parent_document_id(), Some(original.clone()));
        assert_eq!(engine.document_id(), original, "writing changes nothing");
        assert!(engine.adopt_document_identity(copy.clone()));
        assert_eq!(engine.document_id(), copy.document_id());
        assert_eq!(engine.parent_document_id(), Some(original));
        assert!(!engine.adopt_document_identity(copy));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAYER: &str = "6a1f0f0e-8d3b-4c55-9a51-2b7f1e0c9d41";

    #[test]
    fn document_info_reports_migration_through_the_ffi() {
        let directory = tempfile::tempdir().unwrap();
        let package = crate::package::legacy_package(directory.path());
        let engine = Engine::new();
        assert_eq!(engine.document_info().migrated_from_schema, None);
        engine
            .open_package(package.to_string_lossy().into())
            .unwrap();
        let info = engine.document_info();
        assert_eq!(
            (info.schema_version, info.migrated_from_schema),
            (6, Some(4))
        );
    }

    /// Assets through the engine: imported under a unique name, listed,
    /// read back, and replaced as a document read does.
    #[test]
    fn assets_import_list_and_read_back() {
        let tmp = tempfile::tempdir().unwrap();
        let pin = tmp.path().join("pin.svg");
        std::fs::write(&pin, b"<svg xmlns='http://www.w3.org/2000/svg'/>").unwrap();
        let engine = Engine::new();
        let path = pin.to_string_lossy().to_string();
        assert_eq!(engine.import_asset(path.clone()).unwrap(), "pin.svg");
        assert_eq!(engine.import_asset(path).unwrap(), "pin-2.svg");
        let listed = engine.list_assets();
        assert_eq!(listed.len(), 2);
        assert_eq!(
            listed[0],
            AssetInfo {
                name: "pin-2.svg".into(),
                bytes: 41,
                kind: "svg".into()
            }
        );
        assert_eq!(
            engine.asset_data("pin.svg".into()).unwrap(),
            std::fs::read(&pin).unwrap()
        );
        assert!(engine.asset_data("nope.svg".into()).is_err());
        assert!(
            engine
                .import_asset(tmp.path().join("missing.svg").to_string_lossy().into())
                .is_err()
        );

        engine
            .set_assets(vec![AssetFile {
                name: "star.svg".into(),
                data: b"<svg/>".to_vec(),
            }])
            .unwrap();
        let names: Vec<String> = engine.list_assets().into_iter().map(|a| a.name).collect();
        assert_eq!(names, ["star.svg"]);
        assert!(
            engine
                .set_assets(vec![AssetFile {
                    name: "../x.svg".into(),
                    data: Vec::new(),
                }])
                .is_err()
        );
        assert_eq!(engine.list_assets().len(), 1, "unchanged on an error");
    }

    #[test]
    fn native_save_as_routes_later_assets_to_published_copy_without_replacing_database() {
        use std::{collections::BTreeMap, path::PathBuf};

        fn files(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
            fn visit(root: &Path, path: &Path, found: &mut BTreeMap<PathBuf, Vec<u8>>) {
                for entry in std::fs::read_dir(path).unwrap() {
                    let path = entry.unwrap().path();
                    if path.is_dir() {
                        visit(root, &path, found);
                    } else {
                        found.insert(
                            path.strip_prefix(root).unwrap().to_owned(),
                            std::fs::read(path).unwrap(),
                        );
                    }
                }
            }
            let mut found = BTreeMap::new();
            visit(root, root, &mut found);
            found
        }

        let directory = tempfile::tempdir().unwrap();
        let old = directory.path().join("old.bcarto");
        let copy = directory.path().join("copy.bcarto");
        let source = directory.path().join("points.geojson");
        std::fs::write(
            &source,
            r#"{"type":"FeatureCollection","features":[{"type":"Feature","geometry":{"type":"Point","coordinates":[0,0]},"properties":{}}]}"#,
        )
        .unwrap();
        let initial = Engine::new();
        initial
            .import_vector(source.to_str().unwrap().into(), None)
            .unwrap();
        initial.save_package(old.to_str().unwrap().into()).unwrap();
        drop(initial);
        let old_files = files(&old);
        let engine = Engine::new();
        engine.open_package(old.to_str().unwrap().into()).unwrap();
        // Package reads canonicalize their source; macOS temporary paths may
        // spell the same directory through /var or /private/var.
        let old = old.canonicalize().unwrap();
        let database_id = engine
            .with(|session| Ok(session.database().unwrap().id()))
            .unwrap();
        let project = engine.project_json().unwrap();
        let prepared = engine.prepare_package_write().unwrap();
        prepared
            .write_contents(
                copy.to_str().unwrap().into(),
                Some(old.to_str().unwrap().into()),
            )
            .unwrap();
        let copy = copy.canonicalize().unwrap();
        assert!(
            engine
                .with(|s| Ok(s.package_dir() == Some(old.as_path())))
                .unwrap()
        );
        engine
            .set_document_package_location(Some(copy.to_str().unwrap().into()))
            .unwrap();
        assert!(
            engine
                .set_document_package_location(Some("relative.bcarto".into()))
                .is_err()
        );
        let pin = directory.path().join("pin.svg");
        let bytes = b"<svg xmlns='http://www.w3.org/2000/svg'/>";
        std::fs::write(&pin, bytes).unwrap();
        assert_eq!(
            engine.import_asset(pin.to_str().unwrap().into()).unwrap(),
            "pin.svg"
        );
        assert_eq!(std::fs::read(copy.join("assets/pin.svg")).unwrap(), bytes);
        assert_eq!(
            files(&old),
            old_files,
            "Save As must leave the old package untouched"
        );
        engine
            .with(|session| {
                assert_eq!(session.package_dir(), Some(copy.as_path()));
                assert_eq!(session.database().unwrap().id(), database_id);
                assert_eq!(session.database().unwrap().row_count("points")?, 1);
                assert!(!session.can_undo() && !session.can_redo());
                Ok(())
            })
            .unwrap();
        assert_eq!(engine.project_json().unwrap(), project);
        engine.set_document_package_location(None).unwrap();
        assert_eq!(
            engine.import_asset(pin.to_str().unwrap().into()).unwrap(),
            "pin-2.svg"
        );
        assert!(!copy.join("assets/pin-2.svg").exists());
        assert_eq!(files(&old), old_files);
        assert_eq!(
            engine.with(|s| Ok(s.database().unwrap().id())).unwrap(),
            database_id
        );
    }

    /// The style library through the engine: presets applied as one undo
    /// step `Engine.undo` reverts, ramps and swatches as records.
    #[test]
    fn style_presets_apply_and_undo() {
        let engine = Engine::new();
        assert!(engine.list_style_presets().len() >= 8);
        let viridis = engine
            .color_ramps()
            .into_iter()
            .find(|r| r.name == "viridis")
            .unwrap();
        assert_eq!(viridis.stops.len(), 9);
        assert_eq!(viridis.kind, "sequential");
        assert!(engine.swatches().iter().any(|s| s.group == "Water"));

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("countries.geojson");
        std::fs::write(
            &path,
            r#"{"type": "FeatureCollection", "features": [{"type": "Feature", "properties": {},
            "geometry": {"type": "Polygon", "coordinates": [[[0, 0], [9, 0], [9, 9], [0, 0]]]}}]}"#,
        )
        .unwrap();
        let Ok(layer) = engine.import_vector(path.to_string_lossy().into_owned(), None) else {
            eprintln!("skipped style_presets_apply_and_undo: spatial extension unavailable");
            return;
        };
        let imported = engine.get_style(layer.id.clone()).unwrap();
        assert!(
            engine
                .apply_style_preset(layer.id.clone(), "water".into())
                .unwrap()
        );
        assert_ne!(engine.get_style(layer.id.clone()).unwrap(), imported);
        engine.undo().unwrap();
        assert_eq!(engine.get_style(layer.id.clone()).unwrap(), imported);
        assert!(
            engine
                .apply_style_preset(layer.id.clone(), "nope".into())
                .is_err()
        );
    }

    /// Label overrides through the engine: the record round-trips, an edit
    /// is one undo step, an unchanged one `false`; nothing is placed before
    /// a canvas frame.
    #[test]
    fn label_overrides_round_trip_through_the_engine() {
        let o = LabelOverride {
            position: Some(MapPoint { x: -5.0, y: 45.5 }),
            rotation_deg: Some(12.5),
            hidden: false,
            text: Some("Gaul".into()),
        };
        let core: carto_session::LabelOverride = o.clone().into();
        assert_eq!(core.position, Some([-5.0, 45.5]));
        assert_eq!(LabelOverride::from(core), o);

        let engine = Engine::new();
        assert!(engine.placed_labels().is_empty());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("square.geojson");
        std::fs::write(
            &path,
            r#"{"type": "FeatureCollection", "features": [{"type": "Feature", "properties": {},
            "geometry": {"type": "Polygon", "coordinates": [[[0, 0], [9, 0], [9, 9], [0, 0]]]}}]}"#,
        )
        .unwrap();
        let Ok(layer) = engine.import_vector(path.to_string_lossy().into_owned(), None) else {
            eprintln!(
                "skipped label_overrides_round_trip_through_the_engine: no spatial extension"
            );
            return;
        };
        let id = layer.id;
        assert!(engine.set_label_override(id.clone(), 0, o.clone()).unwrap());
        assert!(!engine.set_label_override(id.clone(), 0, o.clone()).unwrap());
        assert_eq!(
            engine.label_overrides(id.clone()).unwrap(),
            [FeatureLabelOverride {
                feature_id: 0,
                label_override: o
            }]
        );
        engine.undo().unwrap();
        assert!(engine.label_overrides(id.clone()).unwrap().is_empty());
        engine.redo().unwrap();
        assert!(engine.clear_label_override(id.clone(), 0).unwrap());
        assert!(!engine.clear_label_overrides(id.clone()).unwrap());
        assert!(
            engine.label_anchor_from_canvas(id, 1.0, 1.0).is_err(),
            "no frame yet"
        );
    }

    /// The canvas measures gestures against this extent.
    #[test]
    fn fit_view_extent_grows_the_extent_to_the_canvas_aspect() {
        let square = ViewExtent {
            min_x: 0.0,
            min_y: 0.0,
            max_x: 10.0,
            max_y: 10.0,
        };
        let f = fit_view_extent(square, 300.0, 150.0);
        assert_eq!(
            (f.min_x, f.min_y, f.max_x, f.max_y),
            (-5.0, 0.0, 15.0, 10.0)
        );
        let f = fit_view_extent(square, 0.0, 150.0);
        assert_eq!((f.min_x, f.max_x), (0.0, 10.0), "an empty canvas");
    }

    /// The canvas's path: a settled frame of a new view is drawn stale at
    /// once, the observer hears when its scene is built (also after a new
    /// project replaced the session), and the next frame draws it.
    #[test]
    fn the_scene_observer_hears_when_the_canvas_scene_is_ready() {
        use carto_render::metal::offscreen::Offscreen;
        use std::sync::atomic::{AtomicU32, Ordering};
        let Some(gpu) =
            Offscreen::for_test("the_scene_observer_hears_when_the_canvas_scene_is_ready")
        else {
            return;
        };
        struct Count(AtomicU32);
        impl SceneObserver for Count {
            fn scene_ready(&self) {
                self.0.fetch_add(1, Ordering::Relaxed);
            }
        }
        let engine = Engine::new();
        let count = std::sync::Arc::new(Count(AtomicU32::new(0)));
        engine.set_scene_observer(Some(count.clone()));
        engine.new_project("observed".into()).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("square.geojson");
        std::fs::write(
            &path,
            r#"{"type": "FeatureCollection", "features": [{"type": "Feature", "properties": {},
            "geometry": {"type": "Polygon", "coordinates": [[[0, 0], [9, 0], [9, 9], [0, 0]]]}}]}"#,
        )
        .unwrap();
        engine
            .import_vector(path.to_string_lossy().into_owned(), None)
            .unwrap();

        let tex = gpu.texture(64, 32);
        let t = gpu.target(&tex);
        let handle = |p: *const std::ffi::c_void| p.expose_provenance() as u64;
        let frame = || {
            engine
                .render_into_texture(
                    handle(t.device),
                    handle(t.queue),
                    handle(t.texture),
                    64,
                    32,
                    1.0,
                    engine.view_extent(),
                    CanvasFrame::Settled,
                )
                .unwrap();
            engine.last_frame_was_stale()
        };
        assert!(frame(), "the first frame has no scene yet");
        engine.session.lock().unwrap().wait_for_scene();
        assert_eq!(count.0.load(Ordering::Relaxed), 1);
        assert!(!frame(), "the next frame draws it");
    }

    /// The app's path: select a polygon layer, change its fill, undo.
    #[test]
    fn simple_label_edit_and_undo_through_the_engine() {
        let engine = Engine::new();
        let project = format!(
            r##"{{"schema_version": 1, "name": "t", "crs": {{"kind": "epsg", "code": 3857}},
            "view": {{"extent": {{"min_x": 0, "min_y": 0, "max_x": 1, "max_y": 1}}, "rotation_deg": 0}},
            "layers": [{{"id": "{LAYER}", "name": "Towns", "type": "vector",
                "source": {{"kind": "table", "table": "towns", "geometry_column": "geom",
                    "crs": {{"kind": "epsg", "code": 4326}}}},
                "style": {{"rules": [{{"name": "default", "symbol": {{"layers": [
                    {{"type": "marker", "shape": "circle", "size": 4, "fill": "#333333"}},
                    {{"type": "label", "text": {{"sql": "name"}}, "size": 9}}]}}}}]}}}}]}}"##
        );
        engine.load_project_json(project).unwrap();
        let before = engine.simple_label(LAYER.into()).unwrap().unwrap();
        assert_eq!(before.size, Some(9.0));
        assert_eq!(before.halo_width, None);
        let edit = SimpleLabel {
            size: Some(12.0),
            color: None,
            halo_width: None,
        };
        assert!(engine.set_simple_label(LAYER.into(), edit).unwrap());
        assert!(!engine.set_simple_label(LAYER.into(), edit).unwrap());
        assert_eq!(
            engine.simple_label(LAYER.into()).unwrap().unwrap().size,
            Some(12.0)
        );
        assert_eq!(engine.undo().unwrap().as_deref(), Some("Change style"));
        assert_eq!(engine.simple_label(LAYER.into()).unwrap(), Some(before));
    }

    #[test]
    fn simple_style_edit_and_undo_through_the_engine() {
        let engine = Engine::new();
        let project = format!(
            r##"{{"schema_version": 1, "name": "t", "crs": {{"kind": "epsg", "code": 3857}},
            "view": {{"extent": {{"min_x": 0, "min_y": 0, "max_x": 1, "max_y": 1}}, "rotation_deg": 0}},
            "layers": [{{"id": "{LAYER}", "name": "Countries", "type": "vector",
                "source": {{"kind": "table", "table": "countries", "geometry_column": "geom",
                    "crs": {{"kind": "epsg", "code": 4326}}}},
                "style": {{"rules": [{{"name": "default", "symbol": {{"layers": [
                    {{"type": "fill", "color": "#cfd8dc"}},
                    {{"type": "stroke", "color": "#455a64", "width": 0.6}}]}}}}]}}}}]}}"##
        );
        engine.load_project_json(project).unwrap();
        let before = engine.simple_style(LAYER.into()).unwrap().unwrap();
        assert_eq!(
            before.fill,
            Some(StyleColor {
                r: 0xcf,
                g: 0xd8,
                b: 0xdc,
                a: 255
            })
        );
        assert_eq!(before.stroke_width, Some(0.6));

        let red = StyleColor {
            r: 255,
            g: 0,
            b: 0,
            a: 128,
        };
        let edit = SimpleStyle {
            fill: Some(red),
            ..before
        };
        assert!(engine.set_simple_style(LAYER.into(), edit).unwrap());
        assert!(!engine.set_simple_style(LAYER.into(), edit).unwrap());
        assert!(
            engine
                .get_style(LAYER.into())
                .unwrap()
                .contains("\"#ff000080\"")
        );

        assert_eq!(engine.undo().unwrap().as_deref(), Some("Change style"));
        assert_eq!(engine.simple_style(LAYER.into()).unwrap(), Some(before));
        engine.redo().unwrap();
        assert_eq!(engine.simple_style(LAYER.into()).unwrap(), Some(edit));

        let err = engine
            .set_style(LAYER.into(), "{\"rules\": 1}".into())
            .unwrap_err();
        assert!(err.to_string().contains("array"), "{err}");
    }

    /// The app's sidebar path: group two layers, drag one out of the group,
    /// set the group's blend mode, lock it, and undo.
    #[test]
    fn layer_tree_edits_through_the_engine() {
        let engine = Engine::new();
        let layer = |id: &str, name: &str| {
            format!(
                r#"{{"id": "{id}", "name": "{name}", "type": "vector",
                "source": {{"kind": "table", "table": "t", "geometry_column": "geom",
                    "crs": {{"kind": "epsg", "code": 4326}}}},
                "style": {{"rules": []}}}}"#
            )
        };
        const OTHER: &str = "0b0f3a52-1c7e-4d0b-8f43-63c1a8f2e9d7";
        let project = format!(
            r#"{{"schema_version": 1, "name": "t", "crs": {{"kind": "epsg", "code": 3857}},
            "view": {{"extent": {{"min_x": 0, "min_y": 0, "max_x": 1, "max_y": 1}}, "rotation_deg": 0}},
            "layers": [{}, {}]}}"#,
            layer(LAYER, "Countries"),
            layer(OTHER, "Rivers")
        );
        engine.load_project_json(project).unwrap();
        let rows = engine.list_layers();
        assert_eq!(rows[0].blend, "normal");
        assert_eq!((rows[0].opacity, rows[0].locked), (1.0, false));
        assert_eq!(rows[0].parent_id, None);
        assert_eq!(blend_modes()[..2], ["normal", "multiply"]);

        let group = engine
            .group_layers(vec![OTHER.into(), LAYER.into()], "Base".into())
            .unwrap();
        let rows = engine.list_layers();
        let names: Vec<_> = rows.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names, ["Base", "Countries", "Rivers"]);
        assert_eq!(rows[1].parent_id.as_deref(), Some(group.id.as_str()));
        assert_eq!(rows[1].depth, 1);

        assert!(engine.move_layer(OTHER.into(), None, 0).unwrap());
        assert!(!engine.move_layer(OTHER.into(), None, 0).unwrap());
        assert!(
            engine
                .set_layer_blend(group.id.clone(), "multiply".into())
                .unwrap()
        );
        assert!(engine.set_layer_locked(group.id.clone(), true).unwrap());
        assert!(
            engine
                .set_layer_assistant_protected(group.id.clone(), true)
                .unwrap()
        );
        assert!(
            !engine
                .set_layer_assistant_protected(group.id.clone(), true)
                .unwrap()
        );
        let err = engine
            .rename_layer(LAYER.into(), "Land".into())
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "layer “Countries” is in locked group “Base”"
        );
        let rows = engine.list_layers();
        let names: Vec<_> = rows.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names, ["Rivers", "Base", "Countries"]);
        assert_eq!((rows[1].blend.as_str(), rows[1].locked), ("multiply", true));
        assert!(rows[1].assistant_protected);
        assert!(!rows[2].assistant_protected, "the flag is the group's own");

        for label in [
            "Protect layer from assistant",
            "Lock layer",
            "Change blend mode",
            "Move layer",
            "Group layers",
        ] {
            assert_eq!(engine.undo().unwrap().as_deref(), Some(label));
        }
        let names: Vec<_> = engine.list_layers().into_iter().map(|l| l.name).collect();
        assert_eq!(names, ["Countries", "Rivers"]);
    }

    /// The projection picker's path (#26): search, suggestions, and a
    /// preview that leaves the project alone; an invalid CRS throws the
    /// message `set_crs` would.
    #[test]
    fn map_axis_unit_matches_the_crs_without_changing_the_project() {
        let engine = Engine::new();
        let before = engine.revision();
        for (code, unit) in [
            ("EPSG:4326", "degree"),
            ("EPSG:3857", "metre"),
            ("EPSG:2263", "US survey foot"),
            ("EPSG:4807", "grad"),
        ] {
            assert_eq!(engine.horizontal_unit(code.into()).as_deref(), Some(unit));
        }
        assert_eq!(engine.horizontal_unit("invalid".into()), None);
        assert_eq!(engine.revision(), before);
    }

    #[test]
    fn crs_search_suggest_and_preview_through_the_engine() {
        let engine = Engine::new();
        let hits = engine.search_crs("lv95".into(), 5);
        assert_eq!(hits[0].crs, "EPSG:2056");
        assert_eq!(hits[0].name, "CH1903+ / LV95");
        assert_eq!(hits[0].kind, "projected");
        assert!(hits[0].area.as_deref().unwrap().contains("Switzerland"));
        let b = hits[0].bounds.unwrap();
        assert!(b.west < 7.44 && 7.44 < b.east && b.south < 46.95 && 46.95 < b.north);
        assert!(engine.search_crs("lv95".into(), 0).is_empty());
        assert_eq!(engine.search_crs("4326".into(), 1)[0].kind, "geographic");

        let world: Vec<_> = engine
            .suggest_crs()
            .unwrap()
            .into_iter()
            .map(|s| s.crs)
            .collect();
        assert_eq!(world, ["EPSG:8857", "ESRI:54030", "ESRI:54042"]);

        let dir = tempfile::tempdir().unwrap();
        let geojson = dir.path().join("ch.geojson");
        std::fs::write(
            &geojson,
            r#"{"type": "FeatureCollection", "features": [{"type": "Feature",
            "properties": {}, "geometry": {"type": "Polygon", "coordinates":
            [[[6, 46], [10.4, 46], [10.4, 47.7], [6, 47.7], [6, 46]]]}}]}"#,
        )
        .unwrap();
        engine
            .import_vector(geojson.to_string_lossy().into_owned(), None)
            .unwrap();
        let suggestions = engine.suggest_crs().unwrap();
        assert_eq!(suggestions[0].crs, "EPSG:2056");
        assert!(suggestions[0].reason.contains("Switzerland"));

        let before = engine.project_json().unwrap();
        let png = engine.preview_in_crs("EPSG:2056".into(), 240, 150).unwrap();
        assert_eq!(&png[1..4], b"PNG");
        assert_eq!(engine.project_json().unwrap(), before);
        assert_eq!(engine.crs(), "EPSG:3857");
        let err = engine
            .preview_in_crs("EPSG:999999".into(), 240, 150)
            .unwrap_err();
        let set_err = engine.set_crs("EPSG:999999".into()).unwrap_err();
        assert_eq!(err.to_string(), set_err.to_string());
        assert!(
            err.to_string().contains("not a usable map projection"),
            "{err}"
        );
    }

    /// The export sheet's path (#24): the SVG in memory for Copy as SVG, and
    /// written to a file.
    #[test]
    fn svg_render_and_export_through_the_engine() {
        let dir = tempfile::tempdir().unwrap();
        let geojson = dir.path().join("square.geojson");
        std::fs::write(
            &geojson,
            r#"{"type": "FeatureCollection", "features": [{"type": "Feature",
            "properties": {}, "geometry": {"type": "Polygon",
            "coordinates": [[[-10, -10], [10, -10], [10, 10], [-10, 10], [-10, -10]]]}}]}"#,
        )
        .unwrap();
        let engine = Engine::new();
        let layer = engine
            .import_vector(geojson.to_string_lossy().into_owned(), None)
            .unwrap();

        let options = SvgOptions {
            precision: 1,
            unit: SvgUnit::Mm,
            illustrator: false,
            link_prefix: Some("map-image-".into()),
            outline_text: false,
            extent: None,
        };
        let doc = engine.render_svg(160, 100, options.clone()).unwrap();
        assert!(
            doc.svg.contains(&format!(
                "<g id=\"layer-{}\" data-layer=\"square\">",
                layer.id
            )),
            "{}",
            doc.svg
        );
        assert!(doc.svg.contains("width=\"56.444mm\""), "{}", doc.svg);
        assert!(doc.linked_images.is_empty(), "the scene has no images");

        let path = dir.path().join("map.svg");
        let export = SvgExportOptions {
            precision: 2,
            unit: SvgUnit::Px,
            illustrator: true,
            link_images: true,
            outline_text: false,
            extent: None,
        };
        let written = engine
            .export_svg(path.to_string_lossy().into_owned(), 160, 100, export)
            .unwrap();
        assert_eq!(written.svg, path.to_string_lossy());
        assert!(written.images.is_empty());
        let svg = std::fs::read_to_string(&path).unwrap();
        assert!(
            svg.contains("<g id=\"square\" data-layer=\"square\">"),
            "{svg}"
        );
        assert!(engine.last_render_warnings().is_empty());

        // Another extent (#165): "All layers" from a view zoomed in, with
        // the view and the undo history left as they were.
        let all = engine.data_extent().unwrap().expect("the square has data");
        let zoomed_in = ViewExtent {
            min_x: 0.0,
            min_y: 0.0,
            max_x: 100_000.0,
            max_y: 100_000.0,
        };
        engine.set_view_extent(zoomed_in).unwrap();
        let undo_steps = |engine: &Engine| {
            let mut n = 0;
            while engine.can_undo() {
                engine.undo().unwrap();
                n += 1;
            }
            for _ in 0..n {
                engine.redo().unwrap();
            }
            n
        };
        let steps = undo_steps(&engine);
        let view = engine.render_svg(160, 100, options.clone()).unwrap().svg;
        let world = SvgOptions {
            extent: Some(all),
            ..options.clone()
        };
        let world = engine.render_svg(160, 100, world).unwrap().svg;
        assert_ne!(world, view);
        let world_file = dir.path().join("world.svg");
        engine
            .export_svg(
                world_file.to_string_lossy().into_owned(),
                160,
                100,
                SvgExportOptions {
                    extent: Some(all),
                    ..export
                },
            )
            .unwrap();
        assert!(
            std::fs::read_to_string(&world_file)
                .unwrap()
                .contains("<path")
        );
        let after = engine.view_extent();
        assert_eq!(
            [after.min_x, after.min_y, after.max_x, after.max_y],
            [0.0, 0.0, 100_000.0, 100_000.0]
        );
        assert_eq!(undo_steps(&engine), steps);
        assert!(!engine.can_redo());
        assert_eq!(Engine::new().data_extent().unwrap().map(|_| ()), None);

        // Text as `<text>`, or outlined: no `<text>`, the label a group of
        // glyph paths that carries its string.
        let labelled = r##"{"rules": [{"name": "all", "symbol": {"layers": [
            {"type": "fill", "color": "#cfd8dc"},
            {"type": "label", "text": "Square", "size": 12}]}}]}"##;
        assert!(engine.set_style(layer.id.clone(), labelled.into()).unwrap());
        let svg_of = |outline_text| {
            let export = SvgExportOptions {
                outline_text,
                ..export
            };
            engine
                .export_svg(path.to_string_lossy().into_owned(), 160, 100, export)
                .unwrap();
            std::fs::read_to_string(&path).unwrap()
        };
        let text = svg_of(false);
        assert!(text.contains(">Square</text>"), "{text}");
        assert!(!text.contains("data-text"), "{text}");
        let outlined = svg_of(true);
        assert!(!outlined.contains("<text"), "{outlined}");
        assert!(
            outlined.contains("<g id=\"Square\" data-id=\"0\" data-text=\"Square\">\n<path d=\""),
            "{outlined}"
        );
        let rendered = engine
            .render_svg(
                160,
                100,
                SvgOptions {
                    outline_text: true,
                    ..options.clone()
                },
            )
            .unwrap();
        assert!(!rendered.svg.contains("<text"), "{}", rendered.svg);
        assert!(rendered.svg.contains(" data-text=\"Square\""));

        // The export sheet can show the scene's warnings, as after a PNG.
        for sql in [
            "nope(",
            "CAST(CASE WHEN rowid = 0 THEN 'oops' ELSE '1' END AS DOUBLE)",
        ] {
            let bad = format!(
                r#"{{"rules":[{{"name":"bad","symbol":{{"layers":[
                {{"type":"fill","color":{{"sql":"{sql}"}}}}]}}}}]}}"#
            );
            assert!(engine.set_style(layer.id.clone(), bad).unwrap());
            engine
                .export_svg(path.to_string_lossy().into_owned(), 160, 100, export)
                .unwrap();
            let warnings = engine.last_render_warnings();
            assert_eq!(warnings.len(), 1, "{warnings:?}");
            assert!(warnings[0].contains("“bad”"), "{warnings:?}");
            if sql.starts_with("CAST") {
                assert!(warnings[0].contains("Conversion Error"), "{warnings:?}");
            }
        }

        let embed = SvgOptions {
            link_prefix: None,
            ..options
        };
        let err = Engine::new().render_svg(160, 100, embed).unwrap_err();
        assert_eq!(err.to_string(), "the project has no database yet");
    }

    /// The export sheet's raster path (#23): prepare under the lock, run
    /// without it, with a listener that counts strips and one that cancels.
    #[test]
    fn raster_export_through_the_engine() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicU32, Ordering};
        struct Listener {
            calls: AtomicU32,
            cancel_after: u32,
        }
        impl ExportListener for Listener {
            fn progress(&self, done: u32, total: u32) -> bool {
                assert!(done <= total);
                self.calls.fetch_add(1, Ordering::Relaxed);
                done < self.cancel_after
            }
            fn cancel_requested(&self) -> bool {
                false
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let geojson = dir.path().join("square.geojson");
        std::fs::write(
            &geojson,
            r#"{"type": "FeatureCollection", "features": [{"type": "Feature",
            "properties": {}, "geometry": {"type": "Polygon",
            "coordinates": [[[-10, -10], [10, -10], [10, 10], [-10, 10], [-10, -10]]]}}]}"#,
        )
        .unwrap();
        let engine = Engine::new();
        engine
            .import_vector(geojson.to_string_lossy().into_owned(), None)
            .unwrap();
        let options = RasterExportOptions {
            format: RasterFormat::Tiff {
                compression: TiffCompression::Deflate,
            },
            size: ExportSize::Page {
                width_mm: 210.0,
                height_mm: 297.0,
                dpi: 300.0,
            },
            bits: 8,
            background: None,
            world_file: true,
            extent: None,
        };
        let job = engine.prepare_raster_export(options).unwrap();
        assert_eq!((job.width(), job.height()), (2480, 3508));
        // The engine is free while the job runs.
        assert!(engine.session.try_lock().is_ok());

        let path = dir.path().join("a4.tif");
        let path_text = path.to_string_lossy().into_owned();
        let counting = Arc::new(Listener {
            calls: AtomicU32::new(0),
            cancel_after: u32::MAX,
        });
        let written = job.run(path_text.clone(), Some(counting.clone())).unwrap();
        assert_eq!(written.files.len(), 3, "{:?}", written.files);
        assert_eq!(written.files[0], path_text);
        assert_eq!(
            counting.calls.load(Ordering::Relaxed),
            2,
            "2 strips of 2048 rows"
        );
        std::fs::remove_file(&path).unwrap();

        let cancelling = Arc::new(Listener {
            calls: AtomicU32::new(0),
            cancel_after: 1,
        });
        let err = job.run(path_text.clone(), Some(cancelling)).unwrap_err();
        assert_eq!(err.to_string(), "the export was cancelled");
        assert!(!path.exists());

        let png = dir.path().join("map.png").to_string_lossy().into_owned();
        let small = RasterExportOptions {
            format: RasterFormat::Png,
            size: ExportSize::Pixels {
                width: 160,
                height: 100,
                dpi: 72.0,
            },
            bits: 8,
            background: Some(StyleColor {
                r: 255,
                g: 255,
                b: 255,
                a: 255,
            }),
            world_file: false,
            extent: None,
        };
        let job = engine.prepare_raster_export(small).unwrap();
        job.run(png.clone(), None).unwrap();
        assert_eq!(
            std::fs::read(&png).unwrap(),
            engine.render_png(160, 100).unwrap()
        );
    }

    /// The style inspector's path for SQL DuckDB rejects: the warning the app
    /// shows carries DuckDB's own message (#95; this library links Skia,
    /// which used to turn every DuckDB error into "Unhandled exception in
    /// ExecuteTaskInternal" and some into "prepare is null").
    #[test]
    fn style_sql_warnings_carry_duckdbs_message_through_the_engine() {
        let dir = tempfile::tempdir().unwrap();
        let geojson = dir.path().join("named.geojson");
        std::fs::write(
            &geojson,
            r#"{"type": "FeatureCollection", "features": [{"type": "Feature",
            "properties": {"name": "A"}, "geometry": {"type": "Polygon",
            "coordinates": [[[-10, -10], [10, -10], [10, 10], [-10, 10], [-10, -10]]]}}]}"#,
        )
        .unwrap();
        let engine = Engine::new();
        let layer = engine
            .import_vector(geojson.to_string_lossy().into_owned(), None)
            .unwrap();
        for (sql, expected) in [
            (
                "CAST(name AS INTEGER)",
                "Conversion Error: Could not convert string 'A' to INT32",
            ),
            (
                "no_such_column",
                "Binder Error: Referenced column \"no_such_column\" not found",
            ),
        ] {
            let style = format!(
                r##"{{"rules": [{{"name": "bad", "symbol": {{"layers": [
                {{"type": "stroke", "color": "#000000", "width": {{"sql": "{sql}"}}}}]}}}}]}}"##
            );
            engine.set_style(layer.id.clone(), style).unwrap();
            engine.render_png(160, 100).unwrap();
            let warnings = engine.last_render_warnings();
            assert_eq!(warnings.len(), 1, "{sql}: {warnings:?}");
            assert!(warnings[0].contains(expected), "{sql}: {}", warnings[0]);
        }
    }

    /// The app's Map › Projection path: choosing the current CRS, however it
    /// is spelled, is not an undo step, and an invalid CRS is an error whose
    /// message the app shows as is.
    #[test]
    fn set_crs_reports_unchanged_and_invalid() {
        let engine = Engine::new();
        assert_eq!(engine.crs(), "EPSG:3857");
        for same in ["EPSG:3857", "3857", "epsg:3857"] {
            assert!(!engine.set_crs(same.into()).unwrap(), "{same}");
        }
        assert!(!engine.can_undo());
        let err = engine.set_crs("EPSG:999999".into()).unwrap_err();
        assert!(
            err.to_string().contains("not a usable map projection"),
            "{err}"
        );
        assert!(err.to_string().contains("crs not found"), "{err}");
        assert_eq!(engine.crs(), "EPSG:3857");
        assert!(!engine.can_undo());
    }

    /// #262: hold preparation, then finish a public engine read and edits
    /// before releasing it. Model edits preserve the captured SVG; data
    /// edits refuse it before a job can be exposed or a file written.
    #[test]
    fn svg_scene_preparation_releases_the_engine_and_checks_data_changes() {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
            mpsc,
        };
        use std::time::Duration;

        // A hang guard only: the probe must finish before this hold expires.
        const HOLD: Duration = Duration::from_secs(60);

        for change_data in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("named.geojson");
            std::fs::write(
                &path,
                r#"{"type":"FeatureCollection","features":[
                {"type":"Feature","properties":{"name":"Original"},"geometry":
                {"type":"Polygon","coordinates":[[[-10,-10],[10,-10],[10,10],[-10,10],[-10,-10]]]}}
            ]}"#,
            )
            .unwrap();
            let engine = Engine::new();
            let layer = engine
                .import_vector(path.to_string_lossy().into_owned(), None)
                .unwrap();
            let style = r##"{"generalize":true,"rules":[{"name":"all","symbol":{"layers":[
                {"type":"fill","color":"#cfd8dc"},
                {"type":"label","text":{"sql":"name"},"size":12}]}}]}"##;
            engine.set_style(layer.id.clone(), style.into()).unwrap();
            let (reached_tx, reached_rx) = mpsc::channel();
            let (resume_tx, resume_rx) = mpsc::channel();
            let timed_out = Arc::new(AtomicBool::new(false));
            let worker = {
                let engine = engine.clone();
                let gave_up = timed_out.clone();
                std::thread::spawn(move || {
                    let job = engine.svg_export_job_with(
                        160,
                        100,
                        &carto_session::SvgExportOptions::default(),
                        |snapshot| {
                            reached_tx.send(()).unwrap();
                            let elapsed = resume_rx.recv_timeout(HOLD).is_err();
                            gave_up.store(elapsed, Ordering::SeqCst);
                            snapshot.prepare()
                        },
                    )?;
                    job.render(&carto_session::SvgOptions::default())
                        .map_err(EngineError::from)
                })
            };
            let reached = reached_rx.recv_timeout(HOLD);
            let (read_tx, read_rx) = mpsc::channel();
            let reader = {
                let engine = engine.clone();
                std::thread::spawn(move || {
                    let _ = engine.view_extent();
                    if change_data {
                        engine
                            .with(|s| s.set_column(&layer.id, "name", "'Changed'"))
                            .unwrap();
                    }
                    engine
                        .set_style(
                            layer.id,
                            style.replace("\"sql\":\"name\"", "\"sql\":\"'ChangedStyle'\""),
                        )
                        .unwrap();
                    engine
                        .set_view_extent(ViewExtent {
                            min_x: 20_000_000.0,
                            min_y: 20_000_000.0,
                            max_x: 21_000_000.0,
                            max_y: 21_000_000.0,
                        })
                        .unwrap();
                    read_tx.send(()).unwrap();
                })
            };
            let responsive = read_rx.recv_timeout(HOLD + Duration::from_secs(5));
            // Release and join both threads even if a ceiling elapsed or one
            // thread panicked, before reporting the ordering failure.
            let _ = resume_tx.send(());
            let result = worker.join();
            let reader_result = reader.join();
            reached.expect("scene preparation reached its hold");
            // A retained lock lets the reader answer only after the hold gives
            // up, so a response alone cannot prove the engine was released.
            assert!(
                responsive.is_ok() && !timed_out.load(Ordering::SeqCst),
                "the engine waited for scene preparation"
            );
            reader_result.unwrap();
            let result = result.unwrap();
            if change_data {
                assert_eq!(
                    result.unwrap_err().to_string(),
                    "Map data changed during export; try again"
                );
            } else {
                let svg = result.unwrap().svg;
                assert!(svg.contains(">Original</text>"), "{svg}");
                assert!(!svg.contains(">ChangedStyle</text>"), "{svg}");
            }
            assert!(engine.last_render_warnings().is_empty());
        }
    }

    /// #172: while an SVG export of the Natural Earth countries (1:10 m
    /// when fetched with `testdata/fetch.sh --10m`, else 1:110 m) is being
    /// written on one thread, the canvas's `render_into_texture` (or,
    /// without a GPU, any call that takes the engine's lock) returns at
    /// once on another: neither scene preparation nor writing holds the
    /// engine lock. The export is held mid-write by its listener until the
    /// canvas has drawn, so with the lock still held the frame would wait
    /// out the listener's ceiling (60 s or 100 warm frames) and the test
    /// fails on the hold's timeout (#567). Skipped without the fixtures
    /// (`make fixtures`).
    #[test]
    fn the_canvas_draws_while_an_svg_export_is_written() {
        use carto_render::metal::offscreen::Offscreen;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::{Arc, Mutex as StdMutex, mpsc};
        use std::time::{Duration, Instant};

        let fixtures =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../testdata/natural-earth");
        let Some(countries) = ["ne_10m_admin_0_countries", "ne_110m_admin_0_countries"]
            .iter()
            .map(|name| fixtures.join(format!("{name}.geojson")))
            .find(|p| p.exists())
        else {
            eprintln!(
                "skipped the_canvas_draws_while_an_svg_export_is_written: run `make fixtures`"
            );
            return;
        };
        let engine = Engine::new();
        let Ok(layer) = engine.import_vector(countries.to_string_lossy().into_owned(), None) else {
            eprintln!(
                "skipped the_canvas_draws_while_an_svg_export_is_written: spatial extension unavailable"
            );
            return;
        };
        let labelled = r##"{"rules": [{"name": "all", "symbol": {"layers": [
            {"type": "fill", "color": "#cfd8dc"},
            {"type": "stroke", "color": "#455a64", "width": 0.5},
            {"type": "label", "text": {"sql": "NAME"}, "size": 9}]}}]}"##;
        engine.set_style(layer.id, labelled.into()).unwrap();

        // The canvas draws once before the export starts: the first draw
        // builds the scene, the second is the warm frame the canvas repeats
        // while the export runs, and its time is the tick the ceiling scales.
        let gpu = Offscreen::for_test("the_canvas_draws_while_an_svg_export_is_written");
        let target = gpu.as_ref().map(|gpu| (gpu, gpu.texture(64, 32)));
        let draw = || match &target {
            Some((gpu, tex)) => {
                let t = gpu.target(tex);
                let handle = |p: *const std::ffi::c_void| p.expose_provenance() as u64;
                engine
                    .render_into_texture(
                        handle(t.device),
                        handle(t.queue),
                        handle(t.texture),
                        64,
                        32,
                        1.0,
                        engine.view_extent(),
                        CanvasFrame::Settled,
                    )
                    .unwrap();
            }
            None => drop(engine.view_extent()),
        };
        draw();
        let started = Instant::now();
        draw();
        let tick = started.elapsed();
        // A hang guard, not the property under test: with the engine lock
        // held by the export, the canvas cannot draw until the hold below
        // gives up after `ceiling`, and the test fails on `timed_out`.
        let ceiling = (tick * 100).max(Duration::from_secs(60));

        /// Tells the test the export is mid-write, then holds it there
        /// until the canvas has drawn, recording whether it gave up first.
        struct Hold {
            reached: StdMutex<Option<mpsc::Sender<()>>>,
            resume: StdMutex<mpsc::Receiver<()>>,
            ceiling: Duration,
            timed_out: AtomicBool,
        }
        impl ExportListener for Hold {
            fn progress(&self, done: u32, _total: u32) -> bool {
                if done == 1
                    && let Some(reached) = self.reached.lock().unwrap().take()
                {
                    let _ = reached.send(());
                    // A disconnect (the test thread panicked) also releases
                    // the export; only an elapsed ceiling is a timeout.
                    let waited = self.resume.lock().unwrap().recv_timeout(self.ceiling);
                    if let Err(mpsc::RecvTimeoutError::Timeout) = waited {
                        self.timed_out.store(true, Ordering::SeqCst);
                    }
                }
                true
            }
            fn cancel_requested(&self) -> bool {
                false
            }
        }
        let (reached_tx, reached_rx) = mpsc::channel();
        let (resume_tx, resume_rx) = mpsc::channel();
        let hold = Arc::new(Hold {
            reached: StdMutex::new(Some(reached_tx)),
            resume: StdMutex::new(resume_rx),
            ceiling,
            timed_out: AtomicBool::new(false),
        });

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("world.svg");
        let options = SvgExportOptions {
            precision: 2,
            unit: SvgUnit::Px,
            illustrator: false,
            link_images: false,
            outline_text: false,
            extent: None,
        };
        let export = {
            let (engine, path) = (engine.clone(), path.to_string_lossy().into_owned());
            let hold = hold.clone();
            std::thread::spawn(move || {
                let started = Instant::now();
                let job = engine.prepare_svg_export(1600, 1000, options)?;
                let locked = started.elapsed();
                job.run(path, Some(hold)).map(|e| (e, locked))
            })
        };
        reached_rx
            .recv_timeout(Duration::from_secs(300))
            .expect("the export reaches its first step");

        // The export is parked mid-write in `progress` until `resume_tx`
        // sends: a frame that completes now drew while the export ran.
        let started = Instant::now();
        draw();
        let frame = started.elapsed();
        resume_tx.send(()).unwrap();
        let (written, locked) = export.join().unwrap().unwrap();
        eprintln!(
            "{}: scene preparation took {locked:?}; the canvas frame took {frame:?} \
             (warm tick {tick:?}, ceiling {ceiling:?})",
            countries.display()
        );
        assert!(
            !hold.timed_out.load(Ordering::SeqCst),
            "the canvas waited {frame:?} for the export: the export's hold timed out \
             ({ceiling:?}) before the canvas drew"
        );
        let svg = std::fs::read_to_string(&written.svg).unwrap();
        assert!(svg.contains("</text>"), "the labels were placed");
    }
}

// The capability registry and `invoke` (#43).
mod capability;

// The data catalog: search, describe and plan, as JSON text (#51).
mod catalog;

mod proposal;
pub use proposal::{ProofRegion, ProofSheet};

#[cfg(test)]
mod label_visual_tests;

// A catalog layer's source record, as JSON text (#57).
mod layer_source;

// Prepare a catalog layer for offline use: readiness and the job (#359).
mod offline;

// Refresh a catalog layer with a preview, as JSON text (#360).
mod refresh;

// Suggested basemap: recipe list, plan and run, as JSON text (#361).
mod recipe;

// Terrain source replace, relink, conflicts and offline, as JSON text (#318).
mod terrain_source;

// Find USGS 3DEP products in The National Map, as JSON text (#354).
mod usgs;

// Compare up to three catalog datasets for one area, as JSON text (#779).
mod catalog_compare;
mod catalog_natural_earth;

// The assistant's catalog plan proposal, as JSON text (#362).
mod catalog_proposal;

// Pages and their artwork, as JSON text (#837).
mod art;
mod preflight;
// Map frames on pages, as JSON text (#844).
mod art_frame;
// Area and path text (#851).
mod art_text_frame;
// Frame overrides and the locator frame, as JSON text (#859).
mod art_frame_override;
// Placed images on pages, as JSON text (#874).
mod art_image;
mod page_export;
mod print_delivery;

// The Layout canvas draws a page through the Metal renderer (#843).
mod page_canvas;

// Hit-test, transform, align and order page artwork, as JSON text (#846).
mod art_select;

// Document swatches: tagged sRGB, CMYK and spot colours, as JSON text (#854).
mod color;

// A node's appearance stack, as JSON text (#866).
mod art_appearance;
// Drop shadows and blurs (#885).
mod art_effect;
// Editable artwork clipboard (#908).
mod art_clipboard;
mod art_library;
pub use art_clipboard::ArtworkPasteboardItem;
// Group, ungroup and move page artwork into and out of groups (#855).
mod art_group;

// Clipping groups of page artwork, as JSON text (#879).
mod art_clip;
// Fonts: the report, replacing a family and outlining text, as JSON text (#862).
mod fonts;

// Compound paths and path booleans, as JSON text (#873).
mod art_boolean;
mod art_path_action;
// Node editing of page paths (#861).
mod art_path_edit;
// Offset path and outline stroke, as JSON text (#889).
mod art_offset;
// The document's colour profiles: inspect, assign and convert, as JSON text (#860).
mod color_profile;
// Per-feature fill, stroke, hidden and offset overrides, as JSON text (#876).
mod feature_override;
// Feature overrides a source refresh held back: list and resolve, as JSON text (#883).
mod feature_override_conflict;

// Attribution blocks on pages, as JSON text (#884).
mod page_attribution;

// Frame-linked scale bars on pages, as JSON text (#853).
mod page_scale_bar;

// Opacity and luminance masks of page artwork, as JSON text (#882).
mod art_mask;
// Editable SVG import with a compatibility report, as JSON text (#907).
mod art_svg;
// Prepare and insert a layer as editable page artwork (#906).
mod art_freeze;
pub use art_freeze::FreezeOperation;
mod coverage;
mod delivery;
mod derived;
mod editable;
mod gpx;
mod intake;
mod profile;
mod publish;
mod raster_prepare;
pub use derived::DerivedResultJob;
pub use raster_prepare::RasterPreparationJob;
// A map frame's grids, as JSON text (#872).
mod art_frame_grid;
mod visibility;
// Paragraph and character styles, as JSON text (#867).
mod art_text_style;

// Frame-linked north arrows on pages, as JSON text (#865).
mod page_north_arrow;

// Dynamic legends on pages, as JSON text (#856).
mod measurement;
mod page_legend;
mod thematic;

mod image_links;
