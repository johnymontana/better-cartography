//! Rendering: builds a display list from a project + database and draws it
//! with Skia. M0 has the CPU raster backend (PNG) and the Metal backend that
//! draws the interactive canvas; M1 adds the structured SVG writer, and the
//! PDF writer follows.

pub mod art_text;
// Styled text: style runs, leading and paragraph spacing (#867).
mod art_text_runs;
pub mod cache;
// Drop shadows and blurs of page artwork (#885).
pub mod effects;
pub mod feature_pick;
pub mod geometry;
mod hatch;
mod image_resource;
mod labels;
mod markers;
pub mod metal;
pub mod page;
mod pattern;
pub mod pdf;
pub mod picture;
pub mod proof_png;
pub mod raster;
pub mod raster_layer;
mod raster_loader;
pub mod scene;
pub mod scene_mesh;
pub mod separations;
pub mod svg;
pub mod svg_symbol;
pub mod terrain_scene;
mod text;
mod tile_loader;

pub use cache::{Frame, FrameKind, SceneCache, SceneObserver};
pub use pattern::{artwork_slot_has_ink, validate_pattern_tile};
pub use picture::PictureKeys;
pub use raster::{
    DEFAULT_TILE, JPEG_MAX_SIDE, JpegError, PngWriter, SampleDepth, Strip, StripRenderer,
    has_alpha, render_png, render_rgba, render_tiled, write_jpeg,
};
pub use scene::{
    SceneOptions, SceneTurn, TURNED_MAP_GROUP, VERTEX_BUDGET, ViewTransform, Viewport, build_scene,
    build_scene_with, map_scale_denominator, query_rect,
};
pub use svg::{LinkedImage, SvgDocument, SvgImages, SvgOptions, SvgUnit, write_svg};
pub use svg_symbol::{SvgSymbol, SvgSymbolError};
pub use text::text_quads;
pub use tile_loader::TileView;
pub use tile_loader::{
    TILE_RETRY_BACKOFF, TILE_WORKERS, TILE_WORKERS_PER_SOURCE, TileCoverage, TileFailure,
    TileFetchMonitor,
};

#[derive(Debug, thiserror::Error)]
pub enum RenderError {
    #[error("could not allocate a {0}×{1} surface")]
    Surface(u32, u32),
    #[error("PNG encoding failed")]
    Encode,
    #[error(transparent)]
    Data(#[from] carto_data::DataError),
    #[error("bad geometry: {0}")]
    Geometry(String),
    #[error("GPU: {0}")]
    Gpu(String),
    /// Preserve host recovery identity through the renderer; opaque scopes
    /// never appear in user-facing diagnostics.
    #[error(
        "native resources unavailable: {reason}; free resources or retry when capacity recovers"
    )]
    NativeResourceRefused {
        reason: String,
        scope_id: u64,
        capacity_epoch: u64,
    },
    /// A canvas scene the render thread could not build (`cache`): its
    /// error, as text.
    #[error("{0}")]
    Build(String),
    /// More SVG decimal places than [`SvgOptions::MAX_PRECISION`].
    #[error("SVG precision must be 0 to {max}, got {0}", max = SvgOptions::MAX_PRECISION)]
    SvgPrecision(usize),
    /// The PDF writer refused the page (`pdf`, #848).
    #[error(transparent)]
    Pdf(#[from] pdf::PdfError),
}

#[cfg(test)]
mod terrain_picture_tests;

pub mod export_admission;
// Which fonts text is set in, and text as outlines (#862).
pub mod font_report;
pub mod text_outline;

// ICC colour management with Little CMS: CMYK display and conversion (#860).
pub mod color_profile;
