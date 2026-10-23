//! Replace or relink a terrain layer's DEM and prepare remote terrain
//! offline through the FFI (#318). Capture and commit take the engine lock;
//! preparation (`TerrainSourceOperation.prepare`) and the offline download
//! run without it. Conflicts and outcomes cross as JSON text that Swift
//! decodes with Codable mirrors; it composes no reason itself.

use std::sync::{Arc, Mutex};

use carto_session::{
    JobRequest, SessionError, Started, TerrainConflictCode, TerrainLinkMode, TerrainOfflineOptions,
    TerrainReplacementSpec, TerrainSourceOwnership, terrain::TerrainSourceRequest,
};

use crate::terrain::{TerrainOperationControl, TerrainSourceSpec, TerrainSummarySpec};
use crate::{Engine, EngineError};

fn failed(error: impl std::fmt::Display) -> EngineError {
    EngineError::Failed(error.to_string())
}

fn json_error(error: serde_json::Error) -> EngineError {
    EngineError::from(SessionError::from(error))
}

/// What `begin_terrain_source_replacement` replaces a DEM with.
#[derive(Debug, Clone, uniffi::Record)]
pub struct TerrainReplacementOptions {
    /// New local sources; empty with `from_layer_id`.
    pub sources: Vec<TerrainSourceSpec>,
    /// Another terrain layer whose sources (and source record) to take.
    pub from_layer_id: Option<String>,
    /// Copy linked sources into the map.
    pub copy_into_map: bool,
    /// Blocking conflict codes accepted (`crs_differs`, …).
    pub accept: Vec<String>,
}

/// What `begin_terrain_relink` makes of a source.
#[derive(Debug, Clone, uniffi::Enum)]
pub enum TerrainLinkModeSpec {
    Linked { path: String },
    Managed,
}

/// A registered replacement or relink: prepare it off the main thread.
#[derive(uniffi::Object)]
pub struct TerrainSourceOperation {
    snapshot: Mutex<Option<carto_session::TerrainSourceSnapshot>>,
    job_id: String,
}

#[uniffi::export]
impl TerrainSourceOperation {
    /// The job in `Engine.job_list`: queued until `prepare`.
    pub fn job_id(&self) -> String {
        self.job_id.clone()
    }

    /// Single-use preparation; never holds the engine lock.
    pub fn prepare(&self) -> Result<Arc<PreparedTerrainSource>, EngineError> {
        let snapshot = self
            .snapshot
            .lock()
            .map_err(failed)?
            .take()
            .ok_or_else(|| failed("Terrain source preparation was already started"))?;
        let prepared = snapshot.prepare()?;
        let summary =
            TerrainSummarySpec::from_document(prepared.document(), prepared.warnings().to_vec());
        let conflicts = serde_json::to_string(prepared.conflicts()).map_err(json_error)?;
        Ok(Arc::new(PreparedTerrainSource {
            prepared: Mutex::new(Some(prepared)),
            summary,
            conflicts,
        }))
    }
}

/// The prepared new sources, not yet in the document.
#[derive(uniffi::Object)]
pub struct PreparedTerrainSource {
    prepared: Mutex<Option<carto_session::PreparedTerrainSource>>,
    summary: TerrainSummarySpec,
    conflicts: String,
}

#[uniffi::export]
impl PreparedTerrainSource {
    /// The prepared sources on the layer's grid.
    pub fn summary(&self) -> TerrainSummarySpec {
        self.summary.clone()
    }
    /// `TerrainSourceConflicts` JSON, as listed when the change began.
    pub fn conflicts_json(&self) -> String {
        self.conflicts.clone()
    }
}

fn operation(
    started: Started<carto_session::TerrainSourceSnapshot>,
) -> Result<Arc<TerrainSourceOperation>, EngineError> {
    match started {
        Started::New(snapshot) => Ok(Arc::new(TerrainSourceOperation {
            job_id: snapshot
                .job_id()
                .map(ToString::to_string)
                .unwrap_or_default(),
            snapshot: Mutex::new(Some(snapshot)),
        })),
        Started::Existing(record) => Err(failed(format!(
            "job {} is already {}",
            record.id,
            record.state.as_str()
        ))),
    }
}

#[uniffi::export]
impl Engine {
    /// `TerrainSourceConflicts` JSON for terrain layer `layer_id` and an
    /// optional candidate (`sources_json`: a `TerrainSourceRequest` array).
    /// Reads local files only; changes nothing.
    pub fn terrain_source_conflicts(
        &self,
        layer_id: String,
        sources_json: Option<String>,
    ) -> Result<String, EngineError> {
        let candidate: Option<Vec<TerrainSourceRequest>> = sources_json
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(json_error)?;
        let control = TerrainOperationControl::new()?;
        let report = self.with(|s| {
            s.terrain_source_conflicts(&layer_id, candidate.as_deref(), &control.control)
        })?;
        serde_json::to_string(&report).map_err(json_error)
    }

    /// [`terrain_source_conflicts`](Self::terrain_source_conflicts) for the
    /// sources the Replace DEM sheet describes, converted as
    /// `begin_terrain_source_replacement` converts them, so the sheet lists
    /// exactly the conflicts its Prepare will check.
    pub fn terrain_source_conflicts_for_specs(
        &self,
        layer_id: String,
        sources: Vec<TerrainSourceSpec>,
    ) -> Result<String, EngineError> {
        let candidate: Vec<TerrainSourceRequest> = sources
            .into_iter()
            .map(TerrainSourceSpec::into_request)
            .collect();
        let control = TerrainOperationControl::new()?;
        let report = self
            .with(|s| s.terrain_source_conflicts(&layer_id, Some(&candidate), &control.control))?;
        serde_json::to_string(&report).map_err(json_error)
    }

    /// Check the layer and register the replacement of its DEM; an
    /// unaccepted blocking conflict fails here and starts nothing.
    pub fn begin_terrain_source_replacement(
        &self,
        layer_id: String,
        options: TerrainReplacementOptions,
        control: Arc<TerrainOperationControl>,
    ) -> Result<Arc<TerrainSourceOperation>, EngineError> {
        let accept = options
            .accept
            .iter()
            .map(|code| {
                TerrainConflictCode::parse(code)
                    .ok_or_else(|| failed(format!("unknown conflict code {code:?}")))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let spec = TerrainReplacementSpec {
            sources: options
                .sources
                .into_iter()
                .map(TerrainSourceSpec::into_request)
                .collect(),
            from_layer_id: options.from_layer_id,
            ownership: if options.copy_into_map {
                TerrainSourceOwnership::ManagedCopy
            } else {
                TerrainSourceOwnership::Linked
            },
            accept,
        };
        let started = self.with(|s| {
            s.begin_terrain_source_replacement(
                &layer_id,
                spec,
                control.control.clone(),
                JobRequest::default(),
            )
        })?;
        operation(started)
    }

    /// Check the layer and register relinking (or copying into the map)
    /// its source `source_index`.
    pub fn begin_terrain_relink(
        &self,
        layer_id: String,
        mode: TerrainLinkModeSpec,
        source_index: u32,
        control: Arc<TerrainOperationControl>,
    ) -> Result<Arc<TerrainSourceOperation>, EngineError> {
        let mode = match mode {
            TerrainLinkModeSpec::Linked { path } => TerrainLinkMode::Linked { path },
            TerrainLinkModeSpec::Managed => TerrainLinkMode::Managed,
        };
        let started = self.with(|s| {
            s.begin_terrain_relink(
                &layer_id,
                mode,
                source_index as usize,
                control.control.clone(),
                JobRequest::default(),
            )
        })?;
        operation(started)
    }

    /// Publish a prepared replacement or relink as one Undo step.
    pub fn commit_prepared_terrain_source(
        &self,
        prepared: Arc<PreparedTerrainSource>,
    ) -> Result<crate::LayerSummary, EngineError> {
        let prepared = prepared
            .prepared
            .lock()
            .map_err(failed)?
            .take()
            .ok_or_else(|| failed("Terrain source preparation was already used"))?;
        self.with(|s| {
            s.commit_terrain_source_replacement(prepared)
                .map(|outcome| outcome.layer.into())
        })
    }

    /// Prepare remote terrain layer `layer_id` offline; the reply is its
    /// job id. A layer without a remote source fails at once and starts
    /// nothing. Otherwise the job is registered `queued` and runs on an
    /// engine-owned thread: the DEM is downloaded and copied without the
    /// engine lock, which is taken only to publish (one Undo step).
    /// Progress through `set_job_observer`/`job_record`, Cancel through
    /// `cancel_job`, the result (`TerrainOfflineOutcome`) in `result_json`;
    /// `job_layer_id` resolves its layer. A retried `idempotency_key`
    /// returns the recorded job's id.
    pub fn terrain_offline_run(
        self: Arc<Self>,
        layer_id: String,
        idempotency_key: Option<String>,
    ) -> Result<String, EngineError> {
        self.terrain_offline_run_with(layer_id, idempotency_key, TerrainOfflineOptions::default())
    }
}

impl Engine {
    pub(crate) fn terrain_offline_run_with(
        self: Arc<Self>,
        layer_id: String,
        idempotency_key: Option<String>,
        options: TerrainOfflineOptions,
    ) -> Result<String, EngineError> {
        let request = JobRequest {
            idempotency_key,
            label: None,
        };
        let snapshot = match self.with(|s| s.begin_terrain_offline(&layer_id, request, options))? {
            Started::New(snapshot) => snapshot,
            Started::Existing(record) => return Ok(record.id.to_string()),
        };
        let id = snapshot.job_id().to_string();
        // Held weakly: a closed document's engine is not kept alive by its
        // download; a prepared copy whose engine is gone is dropped.
        let engine = Arc::downgrade(&self);
        let spawned = std::thread::Builder::new()
            .name("carto-terrain-offline".into())
            .spawn(move || {
                if let Ok(prepared) = snapshot.prepare()
                    && let Some(engine) = engine.upgrade()
                {
                    let _ = engine.with(|s| s.commit_terrain_offline(prepared));
                }
            });
        if let Err(e) = spawned {
            return Err(failed(format!("starting the terrain offline thread: {e}")));
        }
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use carto_session::terrain::{
        TerrainGridRequest, TerrainImportSpec, TerrainLocation, TerrainReadControl,
        TerrainSourceRequest, TerrainUrlResolver, initial_preprocessing,
    };
    use carto_session::{AcquisitionOptions, TerrainOfflineOptions, TerrainSourceOwnership};
    use carto_testkit::catalog::server::{Fault, FaultServer, Gate, Resource};
    use serde_json::Value;

    use crate::Engine;
    use crate::terrain::TerrainOperationControl;

    fn wait_for(engine: &Engine, id: &str) -> crate::jobs::JobRecord {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            let record = engine.job_record(id.into()).unwrap();
            if matches!(
                record.state,
                crate::jobs::JobState::Completed
                    | crate::jobs::JobState::Failed
                    | crate::jobs::JobState::Cancelled
            ) {
                return record;
            }
            assert!(std::time::Instant::now() < deadline, "{record:?}");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    /// carto-data's 256 × 256 EPSG:4326 gradient, as the FFI terrain tests use.
    fn gradient(path: &std::path::Path) {
        carto_data::raster::test_rasters::write_gradient(path);
    }

    /// The download runs without the engine lock (another call answers
    /// while the body is held); the commit is one Undo step and the
    /// readiness JSON then says offline. The conflicts JSON and a relink
    /// cross the FFI too.
    #[test]
    fn terrain_offline_ffi_runs_off_lock() {
        let server = FaultServer::start();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dem.tif");
        gradient(&path);
        let resource = Resource::new(std::fs::read(&path).unwrap(), "\"dem\"", "image/tiff");
        server.set_resource("/dem.tif", resource.clone());
        let base = server.base_url();
        let resolver: Arc<TerrainUrlResolver> =
            Arc::new(move |url: &str| Ok(url.replace("https://terrain.example.invalid", &base)));
        let engine = Engine::new();
        // A remote layer, imported through the session with the loopback
        // resolver (the FFI's import resolves no test URL), and a linked
        // local one for the relink.
        let spec = |location: TerrainLocation, ownership| {
            let mut source = TerrainSourceRequest::linked(path.to_str().unwrap());
            source.location = location;
            source.vertical_unit = Some(carto_core::terrain::VerticalUnit::Metres);
            TerrainImportSpec {
                sources: vec![source],
                ownership,
                processing: TerrainGridRequest::SourceExtent {
                    crs: carto_core::Crs::Epsg { code: 3857 },
                    resolution_m: 100_000.0,
                },
                preprocessing: initial_preprocessing(),
                map_scale_denominator: 25_000.0,
                pipeline: None,
                parent: None,
                index: None,
            }
        };
        let read = || TerrainReadControl::new(64 << 20).unwrap();
        let (remote, local) = engine
            .with(|s| {
                let prepared = s
                    .snapshot_terrain_import(
                        spec(
                            TerrainLocation::Https {
                                url: "https://terrain.example.invalid/dem.tif".into(),
                            },
                            TerrainSourceOwnership::Linked,
                        ),
                        read(),
                    )?
                    .with_url_resolver(resolver.clone())
                    .prepare()?;
                let remote = s.commit_terrain_import(prepared, "Relief")?.id;
                let prepared = s
                    .snapshot_terrain_import(
                        spec(
                            TerrainLocation::LinkedFile {
                                path: path.to_string_lossy().into_owned(),
                            },
                            TerrainSourceOwnership::Linked,
                        ),
                        read(),
                    )?
                    .prepare()?;
                let local = s.commit_terrain_import(prepared, "Local")?.id;
                Ok((remote, local))
            })
            .unwrap();
        // Conflicts JSON: nothing blocking for the same file.
        let candidate = serde_json::json!([{"location": {"type": "linked_file", "path": path},
            "band": 1, "horizontal_crs": null, "vertical_unit": "metres",
            "expected_revision": null, "tile_selection": null}]);
        let conflicts: Value = serde_json::from_str(
            &engine
                .terrain_source_conflicts(local.clone(), Some(candidate.to_string()))
                .unwrap(),
        )
        .unwrap();
        // The same file is in the same CRS and unit (a grid fitted to whole
        // 100 km cells may reach past the file's edge: coverage).
        let codes: Vec<&str> = conflicts["conflicts"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|c| c["code"].as_str())
            .collect();
        assert!(!codes.contains(&"crs_differs"), "{codes:?}");
        assert!(!codes.contains(&"vertical_unit_differs"), "{codes:?}");
        assert_eq!(conflicts["retouch"], "none in this build (#317)");
        // Copy the local layer into the map, prepared off the lock.
        let control = TerrainOperationControl::new().unwrap();
        let relink = engine
            .begin_terrain_relink(
                local.clone(),
                super::TerrainLinkModeSpec::Managed,
                0,
                control,
            )
            .unwrap();
        let prepared = relink.prepare().unwrap();
        assert_eq!(prepared.summary().source_count, 1);
        let conflicts: Value = serde_json::from_str(&prepared.conflicts_json()).unwrap();
        assert_eq!(conflicts["layer_id"], local.as_str());
        engine.commit_prepared_terrain_source(prepared).unwrap();

        let before: Value = serde_json::from_str(
            &engine
                .catalog_offline_readiness(Some(remote.clone()))
                .unwrap(),
        )
        .unwrap();
        assert_eq!(before["layers"][0]["state"]["state"], "needs_network");
        // Hold the body part way.
        let gate = Gate::new();
        server.script(
            "/dem.tif",
            vec![
                Fault::PauseBody {
                    resource: resource.clone(),
                    after_bytes: 100,
                    gate: gate.clone(),
                },
                Fault::Ok(resource),
            ],
        );
        let gets = || {
            server
                .requests_for("/dem.tif")
                .iter()
                .filter(|r| r.method == "GET")
                .count()
        };
        let held = gets() + 1;
        let id = engine
            .clone()
            .terrain_offline_run_with(
                remote.clone(),
                Some("offline".into()),
                TerrainOfflineOptions {
                    acquisition: AcquisitionOptions::default(),
                    url_resolver: Some(resolver),
                },
            )
            .unwrap();
        assert_eq!(engine.job_layer_id(id.clone()), Some(remote.clone()));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while gets() < held {
            assert!(std::time::Instant::now() < deadline, "no held GET");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        // The engine answers while the body is held.
        let (tx, rx) = std::sync::mpsc::channel();
        let probe = engine.clone();
        std::thread::spawn(move || tx.send(probe.list_layers().len()).unwrap());
        assert_eq!(
            rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap(),
            2
        );
        gate.release();
        let record = wait_for(&engine, &id);
        assert_eq!(record.state, crate::jobs::JobState::Completed, "{record:?}");
        let result: Value = serde_json::from_str(record.result_json.as_deref().unwrap()).unwrap();
        assert_eq!(result["encoding"], "geotiff");
        assert_eq!(result["layer_id"], remote.as_str());
        let after: Value = serde_json::from_str(
            &engine
                .catalog_offline_readiness(Some(remote.clone()))
                .unwrap(),
        )
        .unwrap();
        assert_eq!(
            after["layers"][0]["state"],
            serde_json::json!({"state": "offline"})
        );
        assert!(after["layers"][0]["covered_area"].is_object());
        // A retried key returns the job and starts nothing.
        assert_eq!(
            engine
                .clone()
                .terrain_offline_run(remote, Some("offline".into()))
                .unwrap(),
            id
        );
        // One Undo step.
        assert_eq!(
            engine.undo().unwrap().as_deref(),
            Some("Prepare “Relief” Offline")
        );
    }
}
