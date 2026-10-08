//! Rendering: builds a display list from a project + database and draws it
//! with Skia. M0 has the CPU raster backend (PNG); the Metal surface, PDF and
//! SVG writers follow in M0/M1.

pub mod raster;
pub mod scene;

pub use raster::{render_png, render_rgba};
pub use scene::{Viewport, build_scene};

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
}
