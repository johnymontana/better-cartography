//! Agent change-sets through the FFI (#44): prepare, commit, revert and
//! cancel by operation id, and read the records. Each action goes through
//! `Session::invoke` with its `agent.changeset.*` row, so validation and
//! policy are the registry's and the call returns the outcome as JSON
//! text, as `Engine.invoke` does. Change events of a commit reach the
//! change observer after the lock is released, as every commit's do; they
//! carry no operation id across the FFI yet (#504), so correlate by
//! revision.

use carto_session::{InvokeRequest, Outcome};

use crate::{Engine, EngineError};

impl Engine {
    fn invoke_change_set(
        &self,
        operation: &str,
        arguments_json: &str,
    ) -> Result<String, EngineError> {
        let outcome = match InvokeRequest::from_json(operation, arguments_json, None) {
            Ok(request) => self.with(|s| Ok(s.invoke(request)))?,
            Err(invalid) => invalid,
        };
        Ok(Outcome::to_json(&outcome))
    }

    fn invoke_on(&self, operation: &str, operation_id: String) -> Result<String, EngineError> {
        let arguments = serde_json::json!({ "operation_id": operation_id }).to_string();
        self.invoke_change_set(operation, &arguments)
    }
}

#[uniffi::export]
impl Engine {
    /// Prepare a change-set from a `ChangeSetSpec`
    /// (`schemas/changeset.schema.json`): `{"operation_id", "label",
    /// "expected_revision"?, "reads"?, "steps": [{"operation",
    /// "arguments"}]}`. Returns the `agent.changeset.begin` outcome: a
    /// `success` whose result is the `ChangeSetRecord`. Nothing is applied.
    pub fn begin_change_set(&self, spec_json: String) -> Result<String, EngineError> {
        self.invoke_change_set("agent.changeset.begin", &spec_json)
    }

    /// Commit a prepared change-set as one undo step; the outcome JSON
    /// (`success`, `unchanged`, `stale_revision` for a conflict, …).
    pub fn commit_change_set(&self, operation_id: String) -> Result<String, EngineError> {
        self.invoke_on("agent.changeset.commit", operation_id)
    }

    /// Revert a committed change-set by a compensating commit; the outcome
    /// JSON (`stale_revision` when a value was changed since).
    pub fn revert_change_set(&self, operation_id: String) -> Result<String, EngineError> {
        self.invoke_on("agent.changeset.revert", operation_id)
    }

    /// Cancel a change-set; the outcome JSON (`cancelled`, or `success`
    /// reporting an earlier commit).
    pub fn cancel_change_set(&self, operation_id: String) -> Result<String, EngineError> {
        self.invoke_on("agent.changeset.cancel", operation_id)
    }

    /// One change-set's `ChangeSetRecord` as JSON, or `None`.
    pub fn change_set_json(&self, operation_id: String) -> Option<String> {
        self.with_infallible(|s| {
            s.change_set(&operation_id)
                .and_then(|r| serde_json::to_string(r).ok())
        })
    }

    /// Every change-set the session keeps, oldest first, as a JSON array.
    pub fn change_sets_json(&self) -> String {
        self.with_infallible(|s| {
            serde_json::to_string(&s.change_sets()).unwrap_or_else(|_| "[]".into())
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use serde_json::{Value, json};

    use crate::{ChangeEvent, ChangeObserver, Engine};

    #[derive(Default)]
    struct Events(Mutex<Vec<ChangeEvent>>);

    impl ChangeObserver for Events {
        fn document_changed(&self, event: ChangeEvent) {
            self.0.lock().unwrap().push(event);
        }
    }

    fn outcome(text: &str) -> Value {
        serde_json::from_str(text).unwrap_or_else(|e| panic!("{text}: {e}"))
    }

    fn engine_with_layer() -> (Arc<Engine>, tempfile::TempDir, String) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("square.geojson");
        std::fs::write(
            &path,
            r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},
            "geometry":{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,1],[0,0]]]}}]}"#,
        )
        .unwrap();
        let engine = Engine::new();
        let layer = engine
            .import_vector(path.to_string_lossy().into_owned(), Some("Square".into()))
            .unwrap()
            .id;
        (engine, dir, layer)
    }

    /// Prepare and commit through the FFI: one undo step, one change event
    /// delivered to the observer, and the record readable afterwards; a
    /// revert is one more step that restores the value.
    #[test]
    fn change_set_round_trip_through_the_engine() {
        let (engine, _dir, layer) = engine_with_layer();
        let events = Arc::new(Events::default());
        engine.set_change_observer(Some(events.clone()));
        let spec = json!({
            "operation_id": "ffi-1",
            "label": "Fade and rename",
            "steps": [
                {"operation": "layer.opacity.set", "arguments": {"layer_id": layer, "opacity": 0.5}},
                {"operation": "layer.name.set", "arguments": {"layer_id": layer, "name": "Faded"}},
            ],
        });
        let begun = outcome(&engine.begin_change_set(spec.to_string()).unwrap());
        assert_eq!(begun["outcome"], "success", "{begun}");
        assert_eq!(begun["result"]["state"], "prepared");
        assert!(events.0.lock().unwrap().is_empty(), "begin emits nothing");
        let revision = engine.revision();

        let committed = outcome(&engine.commit_change_set("ffi-1".into()).unwrap());
        assert_eq!(committed["outcome"], "success", "{committed}");
        assert_eq!(committed["revision"], revision + 1);
        {
            let seen = events.0.lock().unwrap();
            assert_eq!(seen.len(), 1, "one commit, one event");
            assert_eq!(seen[0].revision, revision + 1);
            assert_eq!(seen[0].label, "Fade and rename");
        }
        let record: Value =
            serde_json::from_str(&engine.change_set_json("ffi-1".into()).unwrap()).unwrap();
        assert_eq!(record["state"], "committed");
        let all: Value = serde_json::from_str(&engine.change_sets_json()).unwrap();
        assert_eq!(all.as_array().unwrap().len(), 1);
        assert!(engine.change_set_json("nope".into()).is_none());

        // Committing again applies nothing.
        let again = outcome(&engine.commit_change_set("ffi-1".into()).unwrap());
        assert_eq!(again["outcome"], "success");
        assert_eq!(engine.revision(), revision + 1);

        let reverted = outcome(&engine.revert_change_set("ffi-1".into()).unwrap());
        assert_eq!(reverted["outcome"], "success", "{reverted}");
        let layer_row = engine
            .list_layers()
            .into_iter()
            .find(|l| l.id == layer)
            .unwrap();
        assert_eq!(layer_row.opacity, 1.0);
        assert_eq!(layer_row.name, "Square");
        // The revert and the commit are one undo step each.
        assert_eq!(
            engine.undo().unwrap().as_deref(),
            Some("Revert Fade and rename")
        );
        assert_eq!(engine.undo().unwrap().as_deref(), Some("Fade and rename"));
    }

    /// Bad specs, unknown ids and cancel are outcomes, never errors.
    #[test]
    fn change_set_refusals_are_outcomes() {
        let (engine, _dir, layer) = engine_with_layer();
        let not_json = outcome(&engine.begin_change_set("{".into()).unwrap());
        assert_eq!(not_json["outcome"], "validation_error");
        let unknown = outcome(&engine.commit_change_set("missing".into()).unwrap());
        assert_eq!(unknown["outcome"], "validation_error");
        assert_eq!(unknown["errors"][0]["code"], "missing_target");
        let spec = json!({
            "operation_id": "ffi-2",
            "label": "Hide",
            "steps": [{"operation": "layer.visibility.set",
                       "arguments": {"layer_id": layer, "visible": false}}],
        });
        engine.begin_change_set(spec.to_string()).unwrap();
        let revision = engine.revision();
        let cancelled = outcome(&engine.cancel_change_set("ffi-2".into()).unwrap());
        assert_eq!(cancelled, json!({"outcome": "cancelled", "job_id": null}));
        let late = outcome(&engine.commit_change_set("ffi-2".into()).unwrap());
        assert_eq!(
            late["outcome"], "cancelled",
            "a cancelled change-set never commits"
        );
        assert_eq!(engine.revision(), revision);
    }

    #[test]
    fn engine_revert_to_saved_preserves_records_and_reports_document_replaced() {
        let (engine, dir, layer) = engine_with_layer();
        let package = dir
            .path()
            .join("saved.bcarto")
            .to_string_lossy()
            .into_owned();
        engine.save_package(package.clone()).unwrap();
        let spec = json!({
            "operation_id":"before-revert-to-saved", "label":"Fade",
            "steps":[{"operation":"layer.opacity.set", "arguments":{"layer_id":layer,"opacity":0.5}}],
        });
        engine.begin_change_set(spec.to_string()).unwrap();
        engine
            .commit_change_set("before-revert-to-saved".into())
            .unwrap();
        let record = engine
            .change_set_json("before-revert-to-saved".into())
            .unwrap();
        let revision = engine.revision();
        // This is the actual Engine path used by native document read/Revert.
        engine.open_package(package).unwrap();
        assert!(engine.revision() > revision);
        assert_eq!(
            engine
                .change_set_json("before-revert-to-saved".into())
                .as_deref(),
            Some(record.as_str())
        );
        let all = outcome(&engine.change_sets_json());
        assert_eq!(all.as_array().unwrap().len(), 1);
        let revision = engine.revision();
        for result in [
            engine
                .revert_change_set("before-revert-to-saved".into())
                .unwrap(),
            engine
                .commit_change_set("before-revert-to-saved".into())
                .unwrap(),
        ] {
            let result = outcome(&result);
            assert_eq!(result["outcome"], "stale_revision", "{result}");
        }
        let record = outcome(
            &engine
                .change_set_json("before-revert-to-saved".into())
                .unwrap(),
        );
        assert_eq!(record["conflicts"][0]["kind"], "document_replaced");
        assert_eq!(record["state"], "committed");
        assert_eq!(engine.revision(), revision);
        assert_eq!(
            engine
                .list_layers()
                .iter()
                .find(|row| row.id == layer)
                .unwrap()
                .opacity,
            1.0
        );
        assert!(engine.undo().unwrap().is_none());
        engine.new_project("Different map".into()).unwrap();
        assert!(
            engine
                .change_set_json("before-revert-to-saved".into())
                .is_none()
        );
        assert_eq!(outcome(&engine.change_sets_json()), json!([]));
    }
}
