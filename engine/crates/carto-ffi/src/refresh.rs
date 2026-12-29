//! Refresh a catalog layer with a preview through the FFI (#360): the
//! preview runs as a job off the engine lock, like Add to Map, and its
//! result is the engine's `RefreshPreview` JSON; applying it is one engine
//! call returning the `RefreshOutcome` JSON. Swift decodes both with
//! Codable mirrors and composes no text of its own.

use std::sync::Arc;

use carto_session::{AcquisitionOptions, JobRequest, RefreshApplyRequest, SessionError, Started};

use crate::{Engine, EngineError};

fn encoded(result: serde_json::Result<String>) -> Result<String, EngineError> {
    result.map_err(|e| EngineError::from(SessionError::from(e)))
}

#[uniffi::export]
impl Engine {
    /// The saved source and any current staged summary. Never sends a request.
    pub fn catalog_refresh_review(&self, layer_id: String) -> Result<String, EngineError> {
        let review = self.with(|s| s.refresh_review(&layer_id))?;
        encoded(serde_json::to_string(&review))
    }

    /// The last published comparison and choices, retained in this package.
    pub fn catalog_refresh_history(&self, layer_id: String) -> Result<Option<String>, EngineError> {
        let history = self.with(|s| s.refresh_history(&layer_id))?;
        history
            .as_ref()
            .map(|h| encoded(serde_json::to_string(h)))
            .transpose()
    }

    /// Preview refreshing layer `layer_id`: the reply is the job id. A
    /// layer that cannot be refreshed (no catalog source, no feature key, a
    /// terrain or raster layer) fails at once and starts nothing.
    /// Otherwise the job is registered `queued` before this returns and
    /// runs on an engine-owned thread: the download, the working copy and
    /// the comparison are made without the engine lock, which is taken
    /// only to stage the preview. Progress comes through `set_job_observer`
    /// and `job_record`, Cancel through `cancel_job(job_id)`, the preview
    /// in `JobRecord.result_json`. A retried `idempotency_key` returns the
    /// recorded job's id.
    pub fn catalog_refresh_preview(
        self: Arc<Self>,
        layer_id: String,
        idempotency_key: Option<String>,
    ) -> Result<String, EngineError> {
        let request = JobRequest {
            idempotency_key,
            label: None,
        };
        let snapshot = match self
            .with(|s| s.begin_refresh_preview(&layer_id, request, AcquisitionOptions::default()))?
        {
            Started::New(snapshot) => snapshot,
            Started::Existing(record) => return Ok(record.id.to_string()),
        };
        let id = snapshot.job_id().to_string();
        // Held weakly, as an acquisition's thread holds it: a closed
        // document is not kept alive by its preview, and closing cancels it.
        let engine = Arc::downgrade(&self);
        let spawned = std::thread::Builder::new()
            .name("carto-refresh".into())
            .spawn(move || {
                if let Ok(prepared) = snapshot.prepare()
                    && let Some(engine) = engine.upgrade()
                {
                    let _ = engine.with(|s| s.stage_refresh(prepared));
                }
            });
        if let Err(e) = spawned {
            return Err(EngineError::Failed(format!(
                "starting the refresh thread: {e}"
            )));
        }
        Ok(id)
    }

    /// The staged `RefreshPreview` JSON, if any.
    pub fn catalog_refresh_preview_staged(&self) -> Result<Option<String>, EngineError> {
        let staged = self.with(|s| Ok(s.staged_refresh_preview().cloned()))?;
        staged
            .as_ref()
            .map(|p| encoded(serde_json::to_string(p)))
            .transpose()
    }

    /// Drop the staged preview `refresh_id` (any staged preview when
    /// `None`) and the copy of the layer's data it keeps on disk: the
    /// refresh sheet's Cancel after a preview. Returns whether one was
    /// dropped; nothing in the document changes.
    pub fn catalog_refresh_discard(&self, refresh_id: Option<String>) -> Result<bool, EngineError> {
        self.with(|s| Ok(s.discard_staged_refresh(refresh_id.as_deref())))
    }

    /// Apply the staged preview: `request_json` is a `RefreshApplyRequest`
    /// (`{"refresh_id", "edits": "keep_mine"|"take_theirs", "mapping":
    /// [{"from","to"}]|null}`), the reply the `RefreshOutcome` JSON. One
    /// Undo step, “Refresh “<name>””; refused, changing nothing, when the
    /// document changed since the preview or a column the style uses would
    /// go missing.
    pub fn catalog_refresh_apply(&self, request_json: String) -> Result<String, EngineError> {
        let request: RefreshApplyRequest = serde_json::from_str(&request_json)
            .map_err(|e| EngineError::Failed(format!("refresh request: {e}")))?;
        let outcome = self.with(|s| s.apply_refresh(request))?;
        encoded(serde_json::to_string(&outcome))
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

    #[test]
    fn catalog_ffi_refresh_previews_off_lock_and_applies() {
        use carto_testkit::catalog::server::{Fault, FaultServer, Gate, Resource};
        let server = FaultServer::start();
        let route = carto_catalog::FIXTURE_ASSET_PATH;
        let v1 = carto_testkit::catalog::fixtures::read("vector/places-v1.geojson");
        server.set_resource(
            route,
            Resource::new(v1.clone(), "\"v1\"", "application/geo+json"),
        );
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
        let local = engine
            .import_vector(local.to_string_lossy().into_owned(), None)
            .unwrap()
            .id;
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
        let id = engine.clone().catalog_acquisition_run(plan, None).unwrap();
        let added: Value =
            serde_json::from_str(wait_for(&engine, &id).result_json.as_deref().unwrap()).unwrap();
        let layer = added["layer_id"].as_str().unwrap().to_string();
        // The pinned pack serves the same bytes again: an unchanged
        // refresh, held mid-body to show the lock is free.
        let gate = Gate::new();
        let resource = Resource::new(v1, "\"v1\"", "application/geo+json");
        server.script(
            route,
            vec![
                Fault::Ok(resource.clone()),
                Fault::PauseBody {
                    resource: resource.clone(),
                    after_bytes: 600,
                    gate: gate.clone(),
                },
                Fault::Ok(resource),
            ],
        );
        assert!(
            engine
                .clone()
                .catalog_refresh_preview(local, None)
                .unwrap_err()
                .to_string()
                .contains("was not added from the catalog")
        );
        let id = engine
            .clone()
            .catalog_refresh_preview(layer.clone(), Some("r1".into()))
            .unwrap();
        assert!(server.wait_for_sent(route, 600, std::time::Duration::from_secs(20)));
        let (tx, rx) = std::sync::mpsc::channel();
        let probe = engine.clone();
        std::thread::spawn(move || tx.send(probe.list_layers().len()).unwrap());
        assert_eq!(
            rx.recv_timeout(std::time::Duration::from_secs(20)),
            Ok(2),
            "the engine lock was held during the download"
        );
        let running = engine.job_record(id.clone()).unwrap();
        assert_eq!(
            running.operation_id.as_deref(),
            Some("catalog.refresh.preview")
        );
        assert_eq!(running.label, "Refreshing Fixture Places");
        gate.release();
        let done = wait_for(&engine, &id);
        assert_eq!(done.state, crate::jobs::JobState::Completed, "{done:?}");
        let preview: Value = serde_json::from_str(done.result_json.as_deref().unwrap()).unwrap();
        assert_eq!(preview["counts"]["changed"], 0);
        assert_eq!(preview["counts"]["unchanged"], 4);
        assert_eq!(preview["edits"]["detection"], "three_way");
        let report: Value =
            serde_json::from_str(&engine.catalog_refresh_review(layer.clone()).unwrap()).unwrap();
        assert_eq!(
            report["staged"]["review_id"],
            preview["analysis"]["review_id"]
        );
        assert_eq!(report["staged"]["requires_review"], true);
        assert!(
            engine
                .catalog_refresh_apply(json!({"refresh_id":preview["refresh_id"]}).to_string())
                .is_err()
        );
        let staged: Value =
            serde_json::from_str(&engine.catalog_refresh_preview_staged().unwrap().unwrap())
                .unwrap();
        assert_eq!(staged, preview);
        // The key replays the job.
        assert_eq!(
            engine
                .clone()
                .catalog_refresh_preview(layer.clone(), Some("r1".into()))
                .unwrap(),
            id
        );
        let outcome: Value = serde_json::from_str(
            &engine
                .catalog_refresh_apply(
                    json!({"refresh_id": preview["refresh_id"], "edits": "keep_mine","review":{"review_id":preview["analysis"]["review_id"],"decisions":[]}}).to_string(),
                )
                .unwrap(),
        )
        .unwrap();
        let history: Value = serde_json::from_str(
            &engine
                .catalog_refresh_history(layer.clone())
                .unwrap()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(history["review_id"], preview["analysis"]["review_id"]);
        assert_eq!(outcome["layer_id"], layer.as_str());
        assert_eq!(outcome["previous_release"]["id"], "v1");
        assert_eq!(
            engine
                .with(|s| Ok(s.undo_label().map(str::to_owned)))
                .unwrap()
                .as_deref(),
            Some("Refresh “Fixture Places”")
        );
        assert_eq!(engine.catalog_refresh_preview_staged().unwrap(), None);
        assert!(
            engine
                .catalog_refresh_apply(json!({"refresh_id": preview["refresh_id"]}).to_string())
                .is_err()
        );
        assert!(engine.catalog_refresh_apply("{".into()).is_err());
    }
}
