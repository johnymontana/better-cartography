//! Typed native contour adapter. Preparation never takes the engine mutex.
use crate::{Engine, EngineError, TerrainOperationControl};
use carto_session::derived_terrain as core;
use std::sync::{Arc, Mutex};
fn failed(error: impl std::fmt::Display) -> EngineError {
    EngineError::Failed(error.to_string())
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct ContourAoi {
    pub column: i64,
    pub row: i64,
    pub width: u32,
    pub height: u32,
}
#[derive(Debug, Clone, uniffi::Record)]
pub struct ContourOptions {
    pub source_layer_id: String,
    pub interval: f64,
    pub base: f64,
    pub feet: bool,
    pub index_every: u32,
    pub index_offset: i64,
    pub simplify_tolerance_m: Option<f64>,
    pub aoi: Option<ContourAoi>,
    pub replace_layer_id: Option<String>,
    pub parent_id: Option<String>,
}
#[derive(Debug, Clone, uniffi::Record)]
pub struct ContourSourceInfo {
    pub width: u64,
    pub height: u64,
    pub generated: bool,
    pub interval: f64,
    pub base: f64,
    pub feet: bool,
    pub index_every: u32,
    pub index_offset: i64,
    pub simplify_tolerance_m: Option<f64>,
    pub aoi: Option<ContourAoi>,
}
#[derive(uniffi::Object)]
pub struct ContourOperation {
    snapshot: Mutex<Option<core::ContourSnapshot>>,
}
#[derive(uniffi::Object)]
pub struct PreparedContours {
    prepared: Mutex<Option<core::PreparedContours>>,
    feature_count: u64,
}
#[uniffi::export]
impl PreparedContours {
    pub fn feature_count(&self) -> u64 {
        self.feature_count
    }
}
#[uniffi::export]
impl ContourOperation {
    pub fn prepare(&self) -> Result<Arc<PreparedContours>, EngineError> {
        let snapshot = self
            .snapshot
            .lock()
            .map_err(failed)?
            .take()
            .ok_or_else(|| failed("Contour generation already started"))?;
        let prepared = snapshot.prepare()?;
        let feature_count = prepared.descriptor().feature_count;
        Ok(Arc::new(PreparedContours {
            prepared: Mutex::new(Some(prepared)),
            feature_count,
        }))
    }
}
#[uniffi::export]
impl Engine {
    pub fn contour_source_info(&self, layer_id: String) -> Result<ContourSourceInfo, EngineError> {
        self.with(|session| {
            let info = session.contour_source_info(&layer_id)?;
            Ok(ContourSourceInfo {
                width: info.width,
                height: info.height,
                generated: info.generated,
                interval: info.settings.interval,
                base: info.settings.base,
                feet: info.settings.unit == core::ContourUnit::InternationalFeet,
                index_every: info.settings.index_every,
                index_offset: info.settings.index_offset,
                simplify_tolerance_m: match info.settings.simplification {
                    core::ContourSimplification::None => None,
                    core::ContourSimplification::DouglasPeuckerV1 { tolerance_m } => {
                        Some(tolerance_m)
                    }
                },
                aoi: info.aoi.map(|a| ContourAoi {
                    column: a.x,
                    row: a.y,
                    width: a.width,
                    height: a.height,
                }),
            })
        })
    }
    pub fn begin_contours(
        &self,
        options: ContourOptions,
        control: Arc<TerrainOperationControl>,
    ) -> Result<Arc<ContourOperation>, EngineError> {
        let spec = core::ContourSpec {
            source: options.source_layer_id.parse().map_err(failed)?,
            settings: core::ContourSettings {
                interval: options.interval,
                base: options.base,
                unit: if options.feet {
                    core::ContourUnit::InternationalFeet
                } else {
                    core::ContourUnit::Metres
                },
                index_every: options.index_every,
                index_offset: options.index_offset,
                simplification: options
                    .simplify_tolerance_m
                    .map(
                        |tolerance_m| core::ContourSimplification::DouglasPeuckerV1 { tolerance_m },
                    )
                    .unwrap_or(core::ContourSimplification::None),
            },
            aoi: options
                .aoi
                .map(|a| carto_session::derived_terrain::GridWindow {
                    x: a.column,
                    y: a.row,
                    width: a.width,
                    height: a.height,
                }),
            parent: options
                .parent_id
                .as_deref()
                .map(str::parse)
                .transpose()
                .map_err(failed)?,
            replace: options
                .replace_layer_id
                .as_deref()
                .map(str::parse)
                .transpose()
                .map_err(failed)?,
        };
        let snapshot =
            self.with(|session| session.snapshot_contours(spec, control.control.clone()))?;
        Ok(Arc::new(ContourOperation {
            snapshot: Mutex::new(Some(snapshot)),
        }))
    }
    pub fn commit_prepared_contours(
        &self,
        prepared: Arc<PreparedContours>,
        name: String,
    ) -> Result<crate::LayerSummary, EngineError> {
        let prepared = prepared
            .prepared
            .lock()
            .map_err(failed)?
            .take()
            .ok_or_else(|| failed("Contour preparation already used"))?;
        self.with(|session| session.commit_contours(prepared, &name).map(Into::into))
    }
}
