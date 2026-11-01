//! Feature overrides a source refresh held back, through the FFI (#883), as
//! JSON text: each string is the `carto_session` type serialized exactly,
//! as `carto feature override conflicts|resolve ... --json` prints it.
//! `frame_id` `None` is the layer-wide scope.

use carto_session::{FeatureOverrideResolution, SessionError};

use crate::{Engine, EngineError};

fn failed(e: serde_json::Error) -> EngineError {
    EngineError::from(SessionError::from(e))
}

#[uniffi::export]
impl Engine {
    /// A layer's held-back feature overrides, a
    /// `FeatureOverrideConflictList` as JSON: each with its scope, frame,
    /// key, reason (`orphaned` or `ambiguous`), release, override and
    /// whether it was kept.
    pub fn feature_override_conflicts(&self, layer_id: String) -> Result<String, EngineError> {
        let list = self.with(|s| s.feature_override_conflicts(&layer_id))?;
        serde_json::to_string(&list).map_err(failed)
    }

    /// Resolve one held-back override from a `FeatureOverrideResolution`
    /// JSON object (`{"action":"keep"}`, `{"action":"relink","to":"K"}` or
    /// `{"action":"reset"}`), as one undo step; its
    /// `FeatureOverrideResolveEdit` as JSON (`changed` false when it was
    /// already kept). Refused when it has no such conflict, for a locked
    /// layer or frame, and for a relink key that names no feature or
    /// several or already has an override in the scope.
    pub fn feature_override_resolve(
        &self,
        layer_id: String,
        key: String,
        frame_id: Option<String>,
        resolution_json: String,
    ) -> Result<String, EngineError> {
        let resolution: FeatureOverrideResolution =
            serde_json::from_str(&resolution_json).map_err(failed)?;
        let edit = self.with(|s| {
            s.feature_override_resolve(&layer_id, &key, frame_id.as_deref(), resolution)
        })?;
        serde_json::to_string(&edit).map_err(failed)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use crate::Engine;

    #[test]
    fn feature_override_conflict_ffi_round_trips_engine_json() {
        if let Err(e) = carto_data::Database::open_in_memory() {
            eprintln!("skipped: spatial extension unavailable ({e})");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("squares.geojson");
        std::fs::write(
            &path,
            r#"{"type":"FeatureCollection","features":[
            {"type":"Feature","properties":{},
             "geometry":{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,1],[0,0]]]}},
            {"type":"Feature","properties":{},
             "geometry":{"type":"Polygon","coordinates":[[[2,0],[3,0],[3,1],[2,1],[2,0]]]}}]}"#,
        )
        .unwrap();
        let engine = Engine::new();
        let layer = engine
            .import_vector(path.display().to_string(), None)
            .unwrap()
            .id;
        // Held-back overrides of rowids 7 and 8, as a refresh leaves them.
        let mut project: Value = serde_json::from_str(&engine.project_json().unwrap()).unwrap();
        let held = |key: &str| {
            json!({"scope": "layer", "key": key, "reason": "orphaned", "from_release": "v1",
                   "override": {"fill": "#cc0000"}})
        };
        project["layers"][0]["feature_overrides"] = json!({"conflicts": [held("7"), held("8")]});
        engine.load_project_json(project.to_string()).unwrap();
        let list: Value =
            serde_json::from_str(&engine.feature_override_conflicts(layer.clone()).unwrap())
                .unwrap();
        assert_eq!(list["conflicts"].as_array().unwrap().len(), 2);
        assert_eq!(list["conflicts"][0]["reason"], "orphaned");
        assert_eq!(list["conflicts"][0]["frame_id"], Value::Null);
        let resolve = |key: &str, json: Value| {
            engine
                .feature_override_resolve(layer.clone(), key.into(), None, json.to_string())
                .map(|out| serde_json::from_str::<Value>(&out).unwrap())
        };
        let kept = resolve("7", json!({"action": "keep"})).unwrap();
        assert_eq!(
            (kept["changed"].clone(), kept["conflict"]["kept"].clone()),
            (json!(true), json!(true))
        );
        let relinked = resolve("8", json!({"action": "relink", "to": "1"})).unwrap();
        assert_eq!(relinked["relinked_to"], "1");
        assert_eq!(relinked["override"], json!({"fill": "#cc0000"}));
        assert_eq!(relinked["conflict"], Value::Null);
        // Malformed JSON, an unknown action, a missing conflict and a
        // relink onto a key with an override are errors, not changes.
        let before = engine.project_json().unwrap();
        assert!(resolve("7", json!({"action": "merge"})).is_err());
        assert!(
            engine
                .feature_override_resolve(layer.clone(), "7".into(), None, "{".into())
                .is_err()
        );
        assert!(resolve("9", json!({"action": "reset"})).is_err());
        assert!(resolve("7", json!({"action": "relink", "to": "1"})).is_err());
        assert_eq!(engine.project_json().unwrap(), before);
        // Each resolve was one undo step.
        engine.undo().unwrap();
        engine.undo().unwrap();
        let list: Value =
            serde_json::from_str(&engine.feature_override_conflicts(layer).unwrap()).unwrap();
        let keys: Vec<(&str, bool)> = list["conflicts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| (c["key"].as_str().unwrap(), c["kept"].as_bool().unwrap()))
            .collect();
        assert_eq!(keys, [("7", false), ("8", false)]);
    }
}
