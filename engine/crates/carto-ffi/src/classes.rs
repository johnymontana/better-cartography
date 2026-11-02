//! Typed native class-polygon adapter; all generation stays outside Engine's lock.
use crate::{Engine, EngineError, TerrainOperationControl};
use carto_session::derived_terrain as core;
use std::sync::{Arc, Mutex};
fn failed(error: impl std::fmt::Display) -> EngineError {
    EngineError::Failed(error.to_string())
}

#[derive(Debug, Clone, Copy, uniffi::Enum)]
pub enum TerrainClassKind {
    Slope,
    Aspect,
}
impl From<TerrainClassKind> for core::ClassKind {
    fn from(value: TerrainClassKind) -> Self {
        match value {
            TerrainClassKind::Slope => Self::Slope,
            TerrainClassKind::Aspect => Self::Aspect,
        }
    }
}
#[derive(Debug, Clone, uniffi::Record)]
pub struct ClassAoi {
    pub column: i64,
    pub row: i64,
    pub width: u32,
    pub height: u32,
}
#[derive(Debug, Clone, uniffi::Record)]
pub struct ClassOptions {
    pub source_layer_id: String,
    pub kind: TerrainClassKind,
    pub boundaries_deg: Vec<f64>,
    pub aoi: Option<ClassAoi>,
    pub replace_layer_id: Option<String>,
    pub parent_id: Option<String>,
}
#[derive(Debug, Clone, uniffi::Record)]
pub struct ClassSourceInfo {
    pub width: u64,
    pub height: u64,
    pub generated: bool,
    pub kind: TerrainClassKind,
    pub boundaries_deg: Vec<f64>,
    pub aoi: Option<ClassAoi>,
}
#[derive(uniffi::Object)]
pub struct ClassOperation {
    job_id: String,
    snapshot: Mutex<Option<core::ClassSnapshot>>,
}
#[derive(uniffi::Object)]
pub struct PreparedClasses {
    prepared: Mutex<Option<core::PreparedClasses>>,
    feature_count: u64,
}
impl PreparedClasses {
    fn take(&self) -> Result<core::PreparedClasses, EngineError> {
        self.prepared
            .lock()
            .map_err(failed)?
            .take()
            .ok_or_else(|| failed("Class preparation already used"))
    }
}
#[uniffi::export]
impl PreparedClasses {
    pub fn feature_count(&self) -> u64 {
        self.feature_count
    }
}
#[uniffi::export]
impl ClassOperation {
    /// Identifies the registered job through preparation, review and commit.
    pub fn job_id(&self) -> String {
        self.job_id.clone()
    }
    pub fn prepare(&self) -> Result<Arc<PreparedClasses>, EngineError> {
        let snapshot = self
            .snapshot
            .lock()
            .map_err(failed)?
            .take()
            .ok_or_else(|| failed("Class generation already started"))?;
        let prepared = snapshot.prepare()?;
        let feature_count = prepared.descriptor().feature_count;
        Ok(Arc::new(PreparedClasses {
            prepared: Mutex::new(Some(prepared)),
            feature_count,
        }))
    }
}
#[uniffi::export]
impl Engine {
    pub fn class_source_info(&self, layer_id: String) -> Result<ClassSourceInfo, EngineError> {
        self.with(|session| {
            let info = session.class_source_info(&layer_id)?;
            Ok(ClassSourceInfo {
                width: info.width,
                height: info.height,
                generated: info.generated,
                kind: match info.settings.kind {
                    core::ClassKind::Slope => TerrainClassKind::Slope,
                    core::ClassKind::Aspect => TerrainClassKind::Aspect,
                },
                boundaries_deg: info.settings.boundaries_deg,
                aoi: info.aoi.map(|a| ClassAoi {
                    column: a.x,
                    row: a.y,
                    width: a.width,
                    height: a.height,
                }),
            })
        })
    }
    pub fn begin_classes(
        &self,
        options: ClassOptions,
        control: Arc<TerrainOperationControl>,
    ) -> Result<Arc<ClassOperation>, EngineError> {
        let spec = core::ClassSpec {
            source: options.source_layer_id.parse().map_err(failed)?,
            settings: core::ClassSettings {
                kind: options.kind.into(),
                boundaries_deg: options.boundaries_deg,
                simplification: core::ClassSimplification::None,
            },
            aoi: options.aoi.map(|a| core::GridWindow {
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
                .snapshot_classes_job(
                    spec,
                    control.control.clone(),
                    carto_session::JobRequest::default(),
                )?
                .into_new()
        })?;
        Ok(Arc::new(ClassOperation {
            job_id: snapshot
                .job_id()
                .map(ToString::to_string)
                .unwrap_or_default(),
            snapshot: Mutex::new(Some(snapshot)),
        }))
    }
    pub fn commit_prepared_classes(
        &self,
        prepared: Arc<PreparedClasses>,
        name: String,
    ) -> Result<crate::LayerSummary, EngineError> {
        let prepared = prepared.take()?;
        self.with(|session| session.commit_classes(prepared, &name).map(Into::into))
    }
    pub fn commit_prepared_classes_native(
        &self,
        admission: Arc<crate::NativeEditAdmission>,
        prepared: Arc<PreparedClasses>,
        name: String,
    ) -> Result<crate::LayerSummary, EngineError> {
        let prepared = prepared.take()?;
        self.with_native_edit(&admission, |session| {
            session.commit_classes(prepared, &name).map(Into::into)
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
    fn native_classes_match_shared_descriptor_and_reject_duplicate_or_canceled_publication() {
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
        let settings = ClassOptions {
            source_layer_id: terrain.id.clone(),
            kind: TerrainClassKind::Aspect,
            boundaries_deg: vec![0., 90., 180., 270.],
            aoi: None,
            replace_layer_id: None,
            parent_id: None,
        };
        let mut cli = carto_session::Session::open_package(&package).unwrap();
        let shared = cli
            .snapshot_classes(
                core::ClassSpec {
                    source: terrain.id.parse().unwrap(),
                    aoi: None,
                    settings: core::ClassSettings {
                        kind: core::ClassKind::Aspect,
                        boundaries_deg: vec![0., 90., 180., 270.],
                        simplification: core::ClassSimplification::None,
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
        cli.commit_classes(shared, "Aspect classes").unwrap();
        let operation = engine
            .begin_classes(settings.clone(), TerrainOperationControl::new().unwrap())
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
            .commit_prepared_classes(result.clone(), "Aspect classes".into())
            .unwrap();
        assert!(
            engine
                .commit_prepared_classes(result, "Duplicate".into())
                .is_err()
        );
        let c = TerrainOperationControl::new().unwrap();
        let pending = engine
            .begin_classes(settings, c.clone())
            .unwrap()
            .prepare()
            .unwrap();
        let before = engine.project_json().unwrap();
        c.cancel();
        assert!(
            engine
                .commit_prepared_classes(pending, "Late".into())
                .is_err()
        );
        assert_eq!(before, engine.project_json().unwrap());
    }
}
