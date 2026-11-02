//! Typed native contour adapter. Preparation never takes the engine mutex.
use crate::{Engine, EngineError, TerrainOperationControl};
use carto_session::derived_terrain as core;
use std::sync::{Arc, Mutex};
fn failed(error: impl std::fmt::Display) -> EngineError {
    EngineError::Failed(error.to_string())
}

/// Compact native inspection of the existing frozen vector-generation descriptor.
#[derive(Debug, Clone, uniffi::Record)]
pub struct TerrainVectorLineage {
    pub source_layer_id: String,
    pub contour: bool,
    pub crs: String,
    pub resolution_m: f64,
    pub feature_count: u64,
    pub fingerprint: String,
    pub content_revision: String,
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
    job_id: String,
    snapshot: Mutex<Option<core::ContourSnapshot>>,
}
#[derive(uniffi::Object)]
pub struct PreparedContours {
    prepared: Mutex<Option<core::PreparedContours>>,
    feature_count: u64,
}
impl PreparedContours {
    fn take(&self) -> Result<core::PreparedContours, EngineError> {
        self.prepared
            .lock()
            .map_err(failed)?
            .take()
            .ok_or_else(|| failed("Contour preparation already used"))
    }
}
#[uniffi::export]
impl PreparedContours {
    pub fn feature_count(&self) -> u64 {
        self.feature_count
    }
}
#[uniffi::export]
impl ContourOperation {
    /// Identifies the registered job through preparation, review and commit.
    pub fn job_id(&self) -> String {
        self.job_id.clone()
    }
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
    pub fn terrain_vector_lineage(
        &self,
        layer_id: String,
    ) -> Result<Option<TerrainVectorLineage>, EngineError> {
        self.with(|session| {
            Ok(session
                .terrain_vector_lineage(&layer_id)?
                .map(|lineage| TerrainVectorLineage {
                    source_layer_id: lineage.input.source_layer.to_string(),
                    contour: matches!(lineage.product, core::DerivedTerrainProduct::Contours(_)),
                    crs: lineage.input.grid.crs.to_auth_string(),
                    resolution_m: lineage.input.grid.resolution_m,
                    feature_count: lineage.feature_count,
                    fingerprint: lineage.fingerprint.clone(),
                    content_revision: lineage.content_revision.clone(),
                }))
        })
    }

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
        let snapshot = self.with(|session| {
            session
                .snapshot_contours_job(
                    spec,
                    control.control.clone(),
                    carto_session::JobRequest::default(),
                )?
                .into_new()
        })?;
        Ok(Arc::new(ContourOperation {
            job_id: snapshot
                .job_id()
                .map(ToString::to_string)
                .unwrap_or_default(),
            snapshot: Mutex::new(Some(snapshot)),
        }))
    }
    pub fn commit_prepared_contours(
        &self,
        prepared: Arc<PreparedContours>,
        name: String,
    ) -> Result<crate::LayerSummary, EngineError> {
        let prepared = prepared.take()?;
        self.with(|session| session.commit_contours(prepared, &name).map(Into::into))
    }
    pub fn commit_prepared_contours_native(
        &self,
        admission: Arc<crate::NativeEditAdmission>,
        prepared: Arc<PreparedContours>,
        name: String,
    ) -> Result<crate::LayerSummary, EngineError> {
        let prepared = prepared.take()?;
        self.with_native_edit(&admission, |session| {
            session.commit_contours(prepared, &name).map(Into::into)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        TerrainImportOptions, TerrainSourceLocationSpec, TerrainSourceSpec, TerrainUnitSpec,
    };
    #[test]
    fn native_adapter_matches_shared_generation_and_rejects_canceled_late_commit() {
        let directory = tempfile::tempdir().unwrap();
        let dem = directory.path().join("dem.tif");
        carto_data::raster::test_rasters::write_gradient(&dem);
        let engine = Engine::new();
        let import = engine
            .begin_terrain_import(
                TerrainImportOptions {
                    sources: vec![TerrainSourceSpec {
                        location: TerrainSourceLocationSpec::LinkedFile {
                            path: dem.to_str().unwrap().into(),
                        },
                        band: 1,
                        assume_horizontal_crs: None,
                        assume_vertical_unit: Some(TerrainUnitSpec::Metres),
                        attribution: "Synthetic gradient".into(),
                    }],
                    copy_into_map: true,
                    processing_crs: "EPSG:3857".into(),
                    resolution_m: 100_000.,
                    map_scale_denominator: 25_000.,
                    parent_id: None,
                },
                TerrainOperationControl::new().unwrap(),
            )
            .unwrap()
            .prepare()
            .unwrap();
        let terrain = engine
            .commit_prepared_terrain(import, "Elevation".into())
            .unwrap();
        let package = directory.path().join("source.bcarto");
        engine
            .save_package(package.to_str().unwrap().into())
            .unwrap();
        let settings = ContourOptions {
            source_layer_id: terrain.id.clone(),
            interval: 100.,
            base: 25.,
            feet: false,
            index_every: 3,
            index_offset: -1,
            simplify_tolerance_m: None,
            aoi: None,
            replace_layer_id: None,
            parent_id: None,
        };
        let mut cli = carto_session::Session::open_package(&package).unwrap();
        let shared = cli
            .snapshot_contours(
                core::ContourSpec {
                    source: terrain.id.parse().unwrap(),
                    aoi: None,
                    settings: core::ContourSettings {
                        interval: 100.,
                        base: 25.,
                        index_every: 3,
                        index_offset: -1,
                        ..Default::default()
                    },
                    parent: None,
                    replace: None,
                },
                carto_session::terrain::TerrainReadControl::new(128 * 1024 * 1024).unwrap(),
            )
            .unwrap()
            .prepare()
            .unwrap();
        let expected = shared.descriptor().clone();
        cli.commit_contours(shared, "Contours").unwrap();
        let operation = engine
            .begin_contours(settings.clone(), TerrainOperationControl::new().unwrap())
            .unwrap();
        let before = engine.project_json().unwrap();
        let result = operation.prepare().unwrap();
        assert!(operation.prepare().is_err());
        assert_eq!(before, engine.project_json().unwrap());
        assert_eq!(
            result
                .prepared
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .descriptor(),
            &expected
        );
        assert!(result.feature_count() > 0);
        engine
            .commit_prepared_contours(result.clone(), "Contours".into())
            .unwrap();
        assert!(
            engine
                .commit_prepared_contours(result, "Duplicate".into())
                .is_err()
        );
        let c = TerrainOperationControl::new().unwrap();
        let pending = engine
            .begin_contours(settings, c.clone())
            .unwrap()
            .prepare()
            .unwrap();
        let before = engine.project_json().unwrap();
        c.cancel();
        assert!(
            engine
                .commit_prepared_contours(pending, "Late".into())
                .is_err()
        );
        assert_eq!(before, engine.project_json().unwrap());
    }
}
