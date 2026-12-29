//! Suggested basemap through the FFI (#361): the recipe list and a recipe's
//! plan as JSON text (offline inspections; nothing is sent or committed),
//! and the recipe run as one cancellable network job off the engine lock,
//! as `catalog_acquisition_run` runs. Swift decodes the replies with
//! Codable mirrors of `schemas/catalog.schema.json` and composes no reason.

use std::sync::Arc;

use carto_session::{
    AcquisitionOptions, AreaKind, JobRequest, RecipePlan, RecipePlanRequest, SessionError, Started,
};

use crate::{Engine, EngineError};

fn invalid(what: &str, e: serde_json::Error) -> EngineError {
    // serde may include an unknown field or tag verbatim. Never echo a
    // pasted URL, file path or credential in a host error.
    EngineError::Failed(format!(
        "Invalid {what} at line {}, column {}.",
        e.line(),
        e.column()
    ))
}

fn encoded(result: serde_json::Result<String>) -> Result<String, EngineError> {
    result.map_err(|e| EngineError::from(SessionError::from(e)))
}

#[uniffi::export]
impl Engine {
    /// The bundled basemap recipes as `RecipeSummary[]` JSON, each with
    /// whether the area fits it; `area_json` is an `AreaKind`
    /// (`{"kind": "map_extent"}`).
    pub fn catalog_recipe_list(&self, area_json: String) -> Result<String, EngineError> {
        let area: AreaKind =
            serde_json::from_str(&area_json).map_err(|e| invalid("recipe area", e))?;
        let recipes = self.with(|s| s.catalog_recipes(area))?;
        encoded(serde_json::to_string(&recipes))
    }

    /// A `RecipePlan` for `request_json`, a `RecipePlanRequest`
    /// (`{"recipe_id": "tetons", "area": {"kind": "map_extent"},
    /// "keep_completed": false}`); the area is frozen now.
    pub fn catalog_recipe_plan(&self, request_json: String) -> Result<String, EngineError> {
        let request: RecipePlanRequest =
            serde_json::from_str(&request_json).map_err(|e| invalid("recipe plan request", e))?;
        let plan = self.with(|s| s.catalog_recipe_plan(request))?;
        encoded(serde_json::to_string(&plan))
    }

    /// Add a suggested basemap: run `plan_json`, the `RecipePlan` JSON
    /// `catalog_recipe_plan` returned, as one import job; the reply is its
    /// job id. A stale, mismatched or unacquirable plan fails at once and
    /// starts nothing. Otherwise the job is registered `queued` before this
    /// returns and runs on an engine-owned thread ("carto-recipe"): every
    /// role is downloaded and prepared without the engine lock, which is
    /// taken only to publish the group (one Undo step). Progress
    /// (`<role>/<stage>`, then `add_group`) through `set_job_observer` and
    /// `job_record`, Cancel through `cancel_job`, the result
    /// (`{group_id, group_name, partial, roles}`) in `result_json`. A
    /// retried `idempotency_key` (the app passes the plan's
    /// `recipe_plan_id`) returns the recorded job's id unless that job was
    /// cancelled or failed (`Session::recipe_retry_request`).
    pub fn catalog_recipe_run(
        self: Arc<Self>,
        plan_json: String,
        idempotency_key: Option<String>,
    ) -> Result<String, EngineError> {
        let plan: RecipePlan =
            serde_json::from_str(&plan_json).map_err(|e| invalid("recipe plan", e))?;
        let request = JobRequest {
            idempotency_key,
            label: None,
        };
        let snapshot = match self.with(|s| {
            let request = s.recipe_retry_request(request);
            s.begin_recipe(plan, request, AcquisitionOptions::default())
        })? {
            Started::New(snapshot) => snapshot,
            Started::Existing(record) => return Ok(record.id.to_string()),
        };
        let id = snapshot.job_id().to_string();
        // Held weakly: a closed document's engine is not kept alive by its
        // downloads; closing cancels the job and a prepared recipe whose
        // engine is gone is dropped, publishing nothing.
        let engine = Arc::downgrade(&self);
        let spawned = std::thread::Builder::new()
            .name("carto-recipe".into())
            .spawn(move || {
                if let Ok(prepared) = snapshot.prepare()
                    && let Some(engine) = engine.upgrade()
                {
                    let _ = engine.with(|s| s.commit_recipe(prepared));
                }
            });
        if let Err(e) = spawned {
            return Err(EngineError::Failed(format!(
                "starting the recipe thread: {e}"
            )));
        }
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use crate::Engine;

    #[test]
    fn catalog_ffi_recipe_presets() {
        use carto_testkit::catalog::recipe::{EXTENT, check_presets};
        let engine = Engine::new();
        engine.set_crs("EPSG:4326".into()).unwrap();
        let [min_x, min_y, max_x, max_y] = EXTENT;
        engine
            .set_view_extent(crate::ViewExtent {
                min_x,
                min_y,
                max_x,
                max_y,
            })
            .unwrap();
        let bad = json!({"recipe_id":"hiking","area":{"kind":"map_extent"},
                         "choices":{"paths":{"kind":"secret-pasted-token"}}});
        let error = engine.catalog_recipe_plan(bad.to_string()).unwrap_err();
        assert!(!error.to_string().contains("secret-pasted-token"));
        check_presets(|request| {
            serde_json::from_str(&engine.catalog_recipe_plan(request.to_string()).unwrap()).unwrap()
        });
    }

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

    /// The fixture recipe through the FFI: listed and planned offline, run
    /// off the engine lock (another engine call completes while the first
    /// role's download is held), one group added as one Undo step; the
    /// recipe plan id as key replays the job; a stale plan fails at once.
    #[test]
    fn catalog_ffi_runs_a_fixture_recipe_off_lock() {
        use carto_testkit::catalog::server::{Fault, FaultServer, Gate, Resource};
        let server = FaultServer::start();
        let bytes = carto_testkit::catalog::fixtures::read("vector/places-v1.geojson");
        let resource = Resource::new(bytes, "\"v1\"", "application/geo+json");
        let gate = Gate::new();
        let route = carto_catalog::FIXTURE_ASSET_PATH;
        server.script(
            route,
            vec![
                Fault::PauseBody {
                    resource: resource.clone(),
                    after_bytes: 600,
                    gate: gate.clone(),
                },
                Fault::Ok(resource),
            ],
        );
        let engine = Engine::new();
        engine.set_crs("EPSG:4326".into()).unwrap();
        engine
            .set_catalog_fixture_base_url(Some(server.base_url()))
            .unwrap();
        engine
            .set_view_extent(crate::ViewExtent {
                min_x: 10.0,
                min_y: 50.0,
                max_x: 10.1,
                max_y: 50.08,
            })
            .unwrap();
        let listed: Value = serde_json::from_str(
            &engine
                .catalog_recipe_list(json!({"kind": "map_extent"}).to_string())
                .unwrap(),
        )
        .unwrap();
        let fixture = listed
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["recipe_id"] == carto_catalog::FIXTURE_RECIPE_ID)
            .unwrap();
        assert_eq!(fixture["fits"], true);
        let plan = engine
            .catalog_recipe_plan(
                json!({"recipe_id": carto_catalog::FIXTURE_RECIPE_ID,
                       "area": {"kind": "map_extent"}})
                .to_string(),
            )
            .unwrap();
        let parsed: Value = serde_json::from_str(&plan).unwrap();
        let key = parsed["recipe_plan_id"].as_str().unwrap().to_string();
        assert!(
            server.requests().is_empty(),
            "listing and planning send nothing"
        );
        let layers = engine.list_layers().len();
        let id = engine
            .clone()
            .catalog_recipe_run(plan.clone(), Some(key.clone()))
            .unwrap();
        assert!(server.wait_for_sent(route, 600, std::time::Duration::from_secs(20)));
        let (tx, rx) = std::sync::mpsc::channel();
        let probe = engine.clone();
        std::thread::spawn(move || tx.send(probe.list_layers().len()).unwrap());
        assert_eq!(
            rx.recv_timeout(std::time::Duration::from_secs(20)),
            Ok(layers),
            "the engine lock was held during the download"
        );
        let running = engine.job_record(id.clone()).unwrap();
        assert_eq!(running.operation_id.as_deref(), Some("catalog.recipe.run"));
        assert_eq!(running.label, "Adding Fixture basemap");
        assert_eq!(running.progress.unwrap().stage, "places/download");
        // A second click while it runs: the same job.
        assert_eq!(
            engine
                .clone()
                .catalog_recipe_run(plan.clone(), Some(key.clone()))
                .unwrap(),
            id
        );
        gate.release();
        let done = wait_for(&engine, &id);
        assert_eq!(done.state, crate::jobs::JobState::Completed, "{done:?}");
        let result: Value = serde_json::from_str(done.result_json.as_deref().unwrap()).unwrap();
        assert_eq!(result["group_name"], "Fixture basemap");
        assert_eq!(result["roles"].as_array().unwrap().len(), 2);
        let all = engine.list_layers();
        assert_eq!(all.len(), layers + 3, "the group and its two children");
        assert_eq!(
            engine
                .with(|s| Ok(s.undo_label().map(str::to_owned)))
                .unwrap()
                .as_deref(),
            Some("Add “Fixture basemap”")
        );
        // The key replays the completed job; a stale plan fails at once.
        assert_eq!(
            engine
                .clone()
                .catalog_recipe_run(plan.clone(), Some(key))
                .unwrap(),
            id
        );
        let error = engine
            .clone()
            .catalog_recipe_run(plan, None)
            .unwrap_err()
            .to_string();
        assert!(error.contains("stale plan: document changed"), "{error}");
        assert!(engine.clone().catalog_recipe_run("{".into(), None).is_err());
        assert!(engine.catalog_recipe_list("{}".into()).is_err());
    }
}
