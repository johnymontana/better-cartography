//! The capability registry through the FFI (#43, ADR 0012): the manifest,
//! one row's argument schema, and the one typed entry `invoke`. Outcomes
//! and schemas cross as JSON text; Swift decodes them (#502), so no UniFFI
//! record mirrors them.

use carto_session::capabilities::{self, registry};
use carto_session::{InvokeRequest, Outcome};

use crate::{Engine, EngineError};

#[uniffi::export]
impl Engine {
    /// `schemas/capabilities.json`: every operation with its availability,
    /// effect, arguments and bindings.
    pub fn capabilities_json(&self) -> String {
        capabilities::to_json().to_string()
    }

    /// One row and its arguments' JSON Schema, as
    /// `{"capability": …, "argument_schema": …}`; fails for an unknown id.
    pub fn describe_capability(&self, id: String) -> Result<String, EngineError> {
        registry::describe(&id)
            .map(|d| d.to_string())
            .ok_or_else(|| EngineError::Failed(format!("no operation has the id {id:?}")))
    }

    /// Run operation `operation_id` with `arguments_json` (a JSON object)
    /// and return its outcome as JSON (`{"outcome": "success", …}`). Bad
    /// arguments, even text that is not JSON, are a `validation_error`
    /// outcome, never an error: this fails only when the engine lock is
    /// poisoned. Change events of what it commits reach the change observer
    /// after the lock is released, as every commit's do.
    pub fn invoke(
        &self,
        operation_id: String,
        arguments_json: String,
        expected_revision: Option<u64>,
    ) -> Result<String, EngineError> {
        let outcome =
            match InvokeRequest::from_json(&operation_id, &arguments_json, expected_revision) {
                Ok(request) => self.with(|s| Ok(s.invoke(request)))?,
                Err(invalid) => invalid,
            };
        Ok(Outcome::to_json(&outcome))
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

    #[test]
    fn invoke_returns_outcome_json_and_delivers_events_to_the_observer() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("square.geojson");
        std::fs::write(
            &path,
            r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},
            "geometry":{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,1],[0,0]]]}}]}"#,
        )
        .unwrap();
        let engine = Engine::new();
        let events = Arc::new(Events::default());
        engine.set_change_observer(Some(events.clone()));
        let layer = engine
            .import_vector(path.to_string_lossy().into(), None)
            .unwrap();
        assert_eq!(events.0.lock().unwrap().len(), 1);

        let listed = outcome(
            &engine
                .invoke("layer.tree.list".into(), "{}".into(), Some(1))
                .unwrap(),
        );
        assert_eq!(listed["outcome"], "success");
        assert_eq!(listed["revision"], 1);
        assert_eq!(listed["result"][0]["id"], layer.id.as_str());
        let info = outcome(
            &engine
                .invoke("document.info.describe".into(), "{}".into(), None)
                .unwrap(),
        );
        assert_eq!(info["result"]["document_id"], engine.document_id());
        // Inspections commit nothing.
        assert_eq!(events.0.lock().unwrap().len(), 1);

        // A commit made outside invoke is seen by the next call's revision
        // check, and an inner run through capability.registry.run too.
        engine
            .set_layer_visibility(layer.id.clone(), false)
            .unwrap();
        assert_eq!(events.0.lock().unwrap().len(), 2);
        let stale = outcome(
            &engine
                .invoke("document.revision.get".into(), "{}".into(), Some(1))
                .unwrap(),
        );
        assert_eq!(
            stale,
            json!({"outcome": "stale_revision", "expected": 1, "actual": 2})
        );
        let run = outcome(
            &engine
                .invoke(
                    "capability.registry.run".into(),
                    json!({"id": "document.revision.get", "arguments": {"layer_id": layer.id}})
                        .to_string(),
                    None,
                )
                .unwrap(),
        );
        assert_eq!(run["result"], 2);
        assert_eq!(events.0.lock().unwrap().len(), 2, "events are not repeated");
        // The observer heard each commit once, with its revision.
        let revisions: Vec<u64> = events
            .0
            .lock()
            .unwrap()
            .iter()
            .map(|e| e.revision)
            .collect();
        assert_eq!(revisions, [1, 2]);

        // Pending rows are not callable yet.
        let pending = outcome(
            &engine
                .invoke(
                    "layer.opacity.set".into(),
                    json!({"layer_id": layer.id, "opacity": 0.5}).to_string(),
                    None,
                )
                .unwrap(),
        );
        assert_eq!(pending["outcome"], "unavailable");
        assert_eq!(pending["state"], "pending-adapter");

        // Discovery.
        let manifest = outcome(&engine.capabilities_json());
        assert!(manifest["operations"].as_array().unwrap().len() > 100);
        let described = outcome(
            &engine
                .describe_capability("layer.opacity.set".into())
                .unwrap(),
        );
        assert_eq!(described["capability"]["id"], "layer.opacity.set");
        assert_eq!(
            described["argument_schema"]["properties"]["opacity"]["x-unit"],
            "fraction"
        );
        assert!(
            engine
                .describe_capability("layer.opacity.sett".into())
                .is_err()
        );
    }

    #[test]
    fn invalid_argument_json_is_a_validation_error_not_an_engine_error() {
        let engine = Engine::new();
        for text in ["{", "NaN", r#"{"layer_id": 1e400}"#] {
            let o = outcome(
                &engine
                    .invoke("document.revision.get".into(), text.into(), None)
                    .unwrap(),
            );
            assert_eq!(o["outcome"], "validation_error", "{text}");
            assert_eq!(o["errors"][0]["code"], "invalid_json", "{text}");
            assert_eq!(o["errors"][0]["path"], "", "{text}");
        }
        let o = outcome(
            &engine
                .invoke(
                    "document.revision.get".into(),
                    r#"{"bogus": true}"#.into(),
                    None,
                )
                .unwrap(),
        );
        assert_eq!(
            o,
            json!({"outcome": "validation_error", "errors": [
                {"path": "/bogus", "code": "unknown_field", "message": "unknown field \"bogus\""}
            ]})
        );
        let o = outcome(
            &engine
                .invoke("no.such.get".into(), "{}".into(), None)
                .unwrap(),
        );
        assert_eq!(o["errors"][0]["code"], "unknown_operation");
    }
}
