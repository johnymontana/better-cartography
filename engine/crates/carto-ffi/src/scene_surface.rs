//! The worker owns its verified terrain. Only snapshot and publication hold
//! the session lock. A probe never reopens a file or samples a rendered pixel.
use std::sync::Arc;

use crate::{Engine, EngineError, TerrainOperationControl};
use carto_session::scene_surface::{SceneSurface, SceneWindow};

#[derive(uniffi::Object)]
pub struct SceneSurfaceRead {
    pub(crate) grid: SceneSurface,
    _retained: carto_session::terrain::TerrainMemoryReservation,
}

#[derive(Debug, Clone, Copy, uniffi::Record)]
pub struct SceneReadWindow {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct SceneCoverage {
    pub scene_id: String,
    pub revision: u64,
    pub generation: String,
    pub grid_crs: String,
    pub datum: Option<String>,
    pub resolution_m: f64,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub valid_count: u32,
    pub rgba: Vec<u8>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct SceneSample {
    pub column: u32,
    pub row: u32,
    pub easting_m: f64,
    pub northing_m: f64,
    pub elevation_m: Option<f32>,
}

#[uniffi::export]
impl SceneSurfaceRead {
    /// A retained grid must not enter a later edit or a reopened copy of the
    /// project, even when the copy has the same scene ID and revision.
    pub fn matches_document(
        &self,
        owner: Arc<crate::DocumentLifecycleControl>,
        revision: u64,
    ) -> bool {
        !owner.is_closed()
            && self.grid.incarnation_id == owner.control.incarnation_id()
            && self.grid.revision == revision
    }

    pub fn coverage(&self, tint: bool) -> SceneCoverage {
        let s = &self.grid;
        let mut rgba = s.rgba.clone();
        if !tint {
            for (pixel, z) in rgba.chunks_exact_mut(4).zip(&s.heights_m) {
                pixel.copy_from_slice(if z.is_some() {
                    &[117, 117, 117, 255]
                } else {
                    &[0; 4]
                });
            }
        }
        SceneCoverage {
            scene_id: s.scene_id.clone(),
            revision: s.revision,
            generation: s.generation.clone(),
            grid_crs: s.grid_crs.clone(),
            datum: s.datum.clone(),
            resolution_m: s.resolution_m,
            width: s.width,
            height: s.height,
            stride: s.stride,
            valid_count: s.valid_count,
            rgba,
        }
    }

    /// Indices into this bounded result, distinct from absolute grid cells.
    pub fn sample(&self, x: u32, y: u32) -> Option<SceneSample> {
        let s = &self.grid;
        if x >= s.width || y >= s.height {
            return None;
        }
        let step = s.resolution_m * f64::from(s.stride);
        Some(SceneSample {
            column: s.x + x * s.stride,
            row: s.y + y * s.stride,
            easting_m: s.easting_m + f64::from(x) * step,
            northing_m: s.northing_m - f64::from(y) * step,
            elevation_m: s.heights_m[(y * s.width + x) as usize],
        })
    }
}

#[uniffi::export]
impl Engine {
    pub fn read_scene_surface(
        &self,
        scene_id: String,
        window: Option<SceneReadWindow>,
        expected_revision: u64,
        control: Arc<TerrainOperationControl>,
    ) -> Result<Arc<SceneSurfaceRead>, EngineError> {
        let window = window.map(|w| SceneWindow {
            x: w.x,
            y: w.y,
            width: w.width,
            height: w.height,
        });
        let capture = self.with(|session| {
            session.snapshot_scene_surface(
                &scene_id,
                window,
                expected_revision,
                control.control.clone(),
            )
        })?;
        let (prepared, retained) = capture.prepare()?.reserve_cache()?;
        let grid = self.with(|session| session.finish_scene_surface(prepared))?;
        Ok(Arc::new(SceneSurfaceRead {
            grid,
            _retained: retained,
        }))
    }
}
