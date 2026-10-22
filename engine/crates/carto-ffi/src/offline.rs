//! Prepare a catalog layer for offline use through the FFI (#359): the
//! readiness report as JSON text, and the preparation as a cancellable
//! network job off the engine lock, as `catalog_acquisition_run` runs.
//! Swift decodes the replies with Codable mirrors and composes no reason.

use std::sync::Arc;

use carto_session::{AcquisitionOptions, JobRequest, SessionError, Started};

use crate::{Engine, EngineError};

#[uniffi::export]
impl Engine {
    /// `OfflineReadinessReport` JSON for layer `layer_id` (a group: its
    /// layers), or every layer when `None`. Sends nothing, commits nothing.
    pub fn catalog_offline_readiness(
        &self,
        layer_id: Option<String>,
    ) -> Result<String, EngineError> {
        let report = self.with(|s| s.offline_readiness(layer_id.as_deref()))?;
        serde_json::to_string(&report).map_err(|e| EngineError::from(SessionError::from(e)))
    }

    /// Prepare Offline: pin catalog layer `layer_id`'s source files into
    /// the package as one import job; the reply is its job id. A layer
    /// without a catalog source, or an unconnected profile, fails at once
    /// and starts nothing. Otherwise the job is registered `queued` before
    /// this returns and runs on an engine-owned thread: the files are
    /// downloaded and verified without the engine lock, which is taken only
    /// to publish (one Undo step, none when nothing new was pinned).
    /// Progress through `set_job_observer`/`job_record`, Cancel through
    /// `cancel_job`, the result (`OfflineOutcome`) in `result_json`. A
    /// retried `idempotency_key` returns the recorded job's id.
    pub fn catalog_offline_run(
        self: Arc<Self>,
        layer_id: String,
        idempotency_key: Option<String>,
    ) -> Result<String, EngineError> {
        let request = JobRequest {
            idempotency_key,
            label: None,
        };
        let snapshot = match self.with(|s| {
            s.begin_offline_preparation(&layer_id, request, AcquisitionOptions::default())
        })? {
            Started::New(snapshot) => snapshot,
            Started::Existing(record) => return Ok(record.id.to_string()),
        };
        let id = snapshot.job_id().to_string();
        // Held weakly: a closed document's engine is not kept alive by its
        // download; closing cancels the job and a prepared copy whose
        // engine is gone is dropped, publishing nothing.
        let engine = Arc::downgrade(&self);
        let spawned = std::thread::Builder::new()
            .name("carto-offline".into())
            .spawn(move || {
                if let Ok(prepared) = snapshot.prepare()
                    && let Some(engine) = engine.upgrade()
                {
                    let _ = engine.with(|s| s.commit_offline_preparation(prepared));
                }
            });
        if let Err(e) = spawned {
            return Err(EngineError::Failed(format!(
                "starting the offline preparation thread: {e}"
            )));
        }
        Ok(id)
    }

    /// The id of the layer job `job_id` works on (Prepare Offline, a
    /// terrain render), so a host matches a job started elsewhere (the
    /// assistant, another window's row) to its layer by id rather than by
    /// its label. `None` for a job that names no layer or is no longer
    /// held. Reads the job registry without the engine lock.
    pub fn job_layer_id(&self, job_id: String) -> Option<String> {
        self.job_registry()
            .job_layer(&job_id)
            .map(|layer| layer.to_string())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use crate::Engine;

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

    /// The download runs without the engine lock (another call answers
    /// while the body is held), the job reports its stages, and the commit
    /// is one Undo step; the readiness JSON reflects it.
    #[test]
    fn catalog_offline_ffi_runs_off_lock() {
        use carto_testkit::catalog::server::{Fault, FaultServer, Gate, Resource};
        let server = FaultServer::start();
        let bytes = carto_testkit::catalog::fixtures::read("vector/places-v1.geojson");
        let resource = Resource::new(bytes, "\"v1\"", "application/geo+json");
        let route = carto_catalog::FIXTURE_ASSET_PATH;
        server.set_resource(route, resource.clone());
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::new();
        engine.set_crs("EPSG:4326".into()).unwrap();
        let local = dir.path().join("square.geojson");
        std::fs::write(
            &local,
            r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},
            "geometry":{"type":"Polygon","coordinates":[[[9,49],[11,49],[11,51],[9,51],[9,49]]]}}]}"#,
        )
        .unwrap();
        engine
            .import_vector(local.to_string_lossy().into_owned(), None)
            .unwrap();
        engine
            .set_catalog_fixture_base_url(Some(server.base_url()))
            .unwrap();
        let plan = engine
            .catalog_plan(
                json!({"dataset_id":"fixture.places","area":{"kind":"current_view",
                       "extent":{"min_x":10.0,"min_y":50.0,"max_x":10.1,"max_y":50.08}}})
                .to_string(),
            )
            .unwrap();
        let add = engine.clone().catalog_acquisition_run(plan, None).unwrap();
        let added = wait_for(&engine, &add);
        let result: Value = serde_json::from_str(added.result_json.as_deref().unwrap()).unwrap();
        let layer = result["layer_id"].as_str().unwrap().to_string();

        let before: Value = serde_json::from_str(
            &engine
                .catalog_offline_readiness(Some(layer.clone()))
                .unwrap(),
        )
        .unwrap();
        assert_eq!(before["layers"][0]["source_pinning"]["state"], "not_pinned");
        let all: Value =
            serde_json::from_str(&engine.catalog_offline_readiness(None).unwrap()).unwrap();
        assert_eq!(all["layers"].as_array().unwrap().len(), 2);

        // Hold the body part way.
        let gate = Gate::new();
        server.script(
            route,
            // A HEAD does not use up a step: the GET gets the pause.
            vec![
                Fault::PauseBody {
                    resource: resource.clone(),
                    after_bytes: 600,
                    gate: gate.clone(),
                },
                Fault::Ok(resource),
            ],
        );
        let id = engine
            .clone()
            .catalog_offline_run(layer.clone(), Some("pin".into()))
            .unwrap();
        // The held GET: the job is downloading (the acquisition's earlier
        // GET already sent its bytes, so wait on the job, not the route).
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while engine
            .job_record(id.clone())
            .unwrap()
            .progress
            .is_none_or(|p| p.stage != "download")
        {
            assert!(std::time::Instant::now() < deadline, "never downloading");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let gets = || {
            server
                .requests_for(route)
                .iter()
                .filter(|r| r.method == "GET")
                .count()
        };
        while gets() < 2 {
            assert!(std::time::Instant::now() < deadline, "no held GET");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let probe = engine.clone();
        std::thread::spawn(move || tx.send(probe.list_layers().len()).unwrap());
        assert_eq!(
            rx.recv_timeout(std::time::Duration::from_secs(20)),
            Ok(2),
            "the engine lock was held during the download"
        );
        let running = engine.job_record(id.clone()).unwrap();
        assert_eq!(running.operation_id.as_deref(), Some("catalog.offline.run"));
        assert_eq!(running.label, "Preparing “Fixture Places” offline");
        assert_eq!(running.progress.unwrap().stage, "download");
        // The job names its layer by id (not by label) while it runs and
        // after; a job about no single layer names none.
        assert_eq!(engine.job_layer_id(id.clone()), Some(layer.clone()));
        assert_eq!(engine.job_layer_id(add.clone()), None);
        assert_eq!(engine.job_layer_id("no-such-job".into()), None);
        gate.release();
        let done = wait_for(&engine, &id);
        assert_eq!(done.state, crate::jobs::JobState::Completed, "{done:?}");
        let result: Value = serde_json::from_str(done.result_json.as_deref().unwrap()).unwrap();
        assert_eq!(result["pinned"].as_array().unwrap().len(), 1);
        assert_eq!(engine.job_layer_id(id.clone()), Some(layer.clone()));
        assert_eq!(
            engine
                .with(|s| Ok(s.undo_label().map(str::to_owned)))
                .unwrap()
                .as_deref(),
            Some("Prepare “Fixture Places” Offline")
        );
        let after: Value = serde_json::from_str(
            &engine
                .catalog_offline_readiness(Some(layer.clone()))
                .unwrap(),
        )
        .unwrap();
        assert_eq!(after["layers"][0]["source_pinning"]["state"], "pinned");
        // The key replays the job; a layer without a source fails at once.
        assert_eq!(
            engine
                .clone()
                .catalog_offline_run(layer, Some("pin".into()))
                .unwrap(),
            id
        );
        let local_id = engine.list_layers()[0].id.clone();
        let error = engine
            .clone()
            .catalog_offline_run(local_id, None)
            .unwrap_err()
            .to_string();
        assert!(error.contains("was not added from the catalog"), "{error}");
    }
}
