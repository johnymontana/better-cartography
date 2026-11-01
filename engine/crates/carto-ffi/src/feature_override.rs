//! Per-feature overrides through the FFI (#876), as JSON text: each string
//! is the `carto_session` type serialized exactly, as `carto feature
//! override ... --json` prints it. `frame_id` `None` is the layer-wide
//! scope.

use carto_session::{FeatureOverridePatch, SessionError};

use crate::{Engine, EngineError};

fn failed(e: serde_json::Error) -> EngineError {
    EngineError::from(SessionError::from(e))
}

#[uniffi::export]
impl Engine {
    /// One feature's `FeatureOverrideReport` as JSON: its effective fill,
    /// stroke, hidden and offset_pt, each with its origin (`frame`,
    /// `layer` or `rule`), its key column, rowid, rule and warnings.
    pub fn feature_override_get(
        &self,
        layer_id: String,
        key: String,
        frame_id: Option<String>,
    ) -> Result<String, EngineError> {
        let report = self.with(|s| s.feature_override_get(&layer_id, &key, frame_id.as_deref()))?;
        serde_json::to_string(&report).map_err(failed)
    }

    /// A layer's stored overrides, a `FeatureOverrideList` as JSON.
    pub fn feature_override_list(&self, layer_id: String) -> Result<String, EngineError> {
        let list = self.with(|s| s.feature_override_list(&layer_id))?;
        serde_json::to_string(&list).map_err(failed)
    }

    /// Set fields of one feature's override from a `FeatureOverridePatch`
    /// JSON object (`fill`, `stroke`, `hidden`, `offset_pt`, `clear`), as
    /// one undo step; its `FeatureOverrideEdit` as JSON (`changed` false
    /// when nothing changed). Refused for a locked layer, a key that names
    /// no feature or several, a tile layer and a bad offset.
    pub fn feature_override_set(
        &self,
        layer_id: String,
        key: String,
        frame_id: Option<String>,
        patch_json: String,
    ) -> Result<String, EngineError> {
        let patch: FeatureOverridePatch = serde_json::from_str(&patch_json).map_err(failed)?;
        let edit =
            self.with(|s| s.feature_override_set(&layer_id, &key, frame_id.as_deref(), patch))?;
        serde_json::to_string(&edit).map_err(failed)
    }

    /// Remove one feature's override in the scope, as one undo step; its
    /// `FeatureOverrideEdit` as JSON.
    pub fn feature_override_remove(
        &self,
        layer_id: String,
        key: String,
        frame_id: Option<String>,
    ) -> Result<String, EngineError> {
        let edit =
            self.with(|s| s.feature_override_remove(&layer_id, &key, frame_id.as_deref()))?;
        serde_json::to_string(&edit).map_err(failed)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use crate::Engine;

    #[test]
    fn overrides_round_trip_engine_json_and_undo_exactly() {
        if let Err(e) = carto_data::Database::open_in_memory() {
            eprintln!("skipped: spatial extension unavailable ({e})");
            return;
        }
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
            .import_vector(path.display().to_string(), None)
            .unwrap()
            .id;
        let edit: Value = serde_json::from_str(
            &engine
                .feature_override_set(
                    layer.clone(),
                    "0".into(),
                    None,
                    json!({"fill": "#c00", "offset_pt": [1.0, 2.0]}).to_string(),
                )
                .unwrap(),
        )
        .unwrap();
        assert_eq!(edit["changed"], true);
        assert_eq!(
            edit["override"],
            json!({"fill": "#cc0000", "offset_pt": [1.0, 2.0]})
        );
        assert!(edit["warnings"][0].as_str().unwrap().contains("rowid"));
        let report: Value = serde_json::from_str(
            &engine
                .feature_override_get(layer.clone(), "0".into(), None)
                .unwrap(),
        )
        .unwrap();
        assert_eq!(
            report["fields"]["fill"],
            json!({"value": "#cc0000", "origin": "layer"})
        );
        let list: Value =
            serde_json::from_str(&engine.feature_override_list(layer.clone()).unwrap()).unwrap();
        assert_eq!(list["overrides"].as_array().unwrap().len(), 1);
        engine.undo().unwrap();
        let list: Value =
            serde_json::from_str(&engine.feature_override_list(layer.clone()).unwrap()).unwrap();
        assert!(list["overrides"].as_array().unwrap().is_empty());
        // Malformed JSON and unknown fields are errors, not panics or changes.
        assert!(
            engine
                .feature_override_set(layer.clone(), "0".into(), None, "{".into())
                .is_err()
        );
        assert!(
            engine
                .feature_override_set(layer.clone(), "0".into(), None, r#"{"x":1}"#.into())
                .is_err()
        );
        let removed: Value = serde_json::from_str(
            &engine
                .feature_override_remove(layer, "0".into(), None)
                .unwrap(),
        )
        .unwrap();
        assert_eq!(removed["changed"], false);
    }
}
