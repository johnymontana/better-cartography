//! Rendering: builds a display list from a project + database and draws it
//! with Skia. M0 has the CPU raster backend (PNG) and the Metal backend that
//! draws the interactive canvas; M1 adds the structured SVG writer, and the
//! PDF writer follows.

pub mod cache;
mod labels;
pub mod metal;
pub mod raster;
pub mod scene;
pub mod svg;
mod text;

pub use cache::{FrameKind, SceneCache};
pub use raster::{render_png, render_rgba};
pub use scene::{ViewTransform, Viewport, build_scene};
pub use svg::{LinkedImage, SvgDocument, SvgImages, SvgOptions, SvgUnit, write_svg};
pub use text::text_quads;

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
}
