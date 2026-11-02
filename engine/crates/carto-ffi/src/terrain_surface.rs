//! Native staged composite recipe. Only Add to Map takes the publication path.
use crate::{Engine, EngineError, LayerSummary, TerrainOperationControl};
use carto_core::TerrainSurfaceRecipe;
use carto_session::derived_terrain as core;
use std::sync::{Arc, Mutex};

fn failed(e: impl std::fmt::Display) -> EngineError {
    EngineError::Failed(e.to_string())
}

#[derive(Clone, Debug, uniffi::Record)]
pub struct TerrainSurfaceOptions {
    pub source_layer_id: String,
    pub azimuth_deg: f64,
    pub altitude_deg: f64,
    pub z_factor: f64,
    pub fill_small_voids: bool,
    pub contour_interval_m: f64,
}
impl From<&TerrainSurfaceRecipe> for TerrainSurfaceOptions {
    fn from(r: &TerrainSurfaceRecipe) -> Self {
        Self {
            source_layer_id: r.source_layer.to_string(),
            azimuth_deg: r.azimuth_deg,
            altitude_deg: r.altitude_deg,
            z_factor: r.z_factor,
            fill_small_voids: r.fill_small_voids,
            contour_interval_m: r.contour_interval_m,
        }
    }
}
#[derive(uniffi::Object)]
pub struct TerrainSurfaceOperation {
    snapshot: Mutex<Option<core::TerrainSurfaceSnapshot>>,
    job_id: String,
}
#[derive(uniffi::Object)]
pub struct PreparedTerrainSurface {
    prepared: Mutex<Option<core::PreparedTerrainSurface>>,
}
#[derive(Debug, Clone, uniffi::Record)]
pub struct TerrainSurfacePreview {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub contour_count: u64,
}

#[uniffi::export]
impl TerrainSurfaceOperation {
    pub fn job_id(&self) -> String {
        self.job_id.clone()
    }
    pub fn prepare(&self) -> Result<Arc<PreparedTerrainSurface>, EngineError> {
        let snapshot = self
            .snapshot
            .lock()
            .map_err(failed)?
            .take()
            .ok_or_else(|| failed("Surface preparation already started"))?;
        Ok(Arc::new(PreparedTerrainSurface {
            prepared: Mutex::new(Some(snapshot.prepare()?)),
        }))
    }
}
impl PreparedTerrainSurface {
    fn take(&self) -> Result<core::PreparedTerrainSurface, EngineError> {
        self.prepared
            .lock()
            .map_err(failed)?
            .take()
            .ok_or_else(|| failed("Surface result already used"))
    }
}
#[uniffi::export]
impl PreparedTerrainSurface {
    pub fn preview(&self) -> Result<TerrainSurfacePreview, EngineError> {
        let prepared = self.prepared.lock().map_err(failed)?;
        let p = prepared
            .as_ref()
            .ok_or_else(|| failed("Surface result already used"))?;
        Ok(TerrainSurfacePreview {
            width: p.preview_width,
            height: p.preview_height,
            rgba: p.preview_rgba.clone(),
            contour_count: p.contour_count(),
        })
    }
}
#[uniffi::export]
impl Engine {
    pub fn terrain_surface_recipe(
        &self,
        layer_id: String,
    ) -> Result<Option<TerrainSurfaceOptions>, EngineError> {
        self.with(|s| Ok(s.terrain_surface_recipe(&layer_id)?.map(Into::into)))
    }
    pub fn begin_terrain_surface(
        &self,
        options: TerrainSurfaceOptions,
        control: Arc<TerrainOperationControl>,
    ) -> Result<Arc<TerrainSurfaceOperation>, EngineError> {
        let recipe = TerrainSurfaceRecipe {
            source_layer: options.source_layer_id.parse().map_err(failed)?,
            azimuth_deg: options.azimuth_deg,
            altitude_deg: options.altitude_deg,
            z_factor: options.z_factor,
            fill_small_voids: options.fill_small_voids,
            contour_interval_m: options.contour_interval_m,
        };
        let snapshot =
            self.with(|s| s.snapshot_terrain_surface(recipe, control.control.clone()))?;
        let job_id = snapshot.job_id().as_str().to_owned();
        Ok(Arc::new(TerrainSurfaceOperation {
            snapshot: Mutex::new(Some(snapshot)),
            job_id,
        }))
    }
    pub fn commit_prepared_terrain_surface(
        &self,
        prepared: Arc<PreparedTerrainSurface>,
        name: String,
    ) -> Result<LayerSummary, EngineError> {
        let prepared = prepared.take()?.verify_for_publication()?;
        self.with(|session| {
            session
                .commit_terrain_surface(prepared, &name)
                .map(Into::into)
        })
    }
    pub fn commit_prepared_terrain_surface_native(
        &self,
        admission: Arc<crate::NativeEditAdmission>,
        prepared: Arc<PreparedTerrainSurface>,
        name: String,
    ) -> Result<LayerSummary, EngineError> {
        let prepared = prepared.take()?.verify_for_publication()?;
        self.with_native_edit(&admission, |session| {
            session
                .commit_terrain_surface(prepared, &name)
                .map(Into::into)
        })
    }
}
