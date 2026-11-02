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
    /// Inspect a semantic hit or a previously selected stable key in canvas coordinates.
    pub fn feature_anchor_inspect(&self, request_json: String) -> Result<String, EngineError> {
        let request = serde_json::from_str(&request_json).map_err(failed)?;
        self.with(|s| Ok(serde_json::to_string(&s.feature_anchor_inspect(request)?)?))
    }
    /// Commit one completed drag or reset under the document's native History gate.
    pub fn feature_anchor_edit(
        &self,
        admission: std::sync::Arc<crate::NativeEditAdmission>,
        request_json: String,
    ) -> Result<bool, EngineError> {
        let request = serde_json::from_str(&request_json).map_err(failed)?;
        self.with_native_edit(&admission, |s| Ok(s.feature_anchor_edit(request)?.changed))
    }

    pub fn feature_geometry_inspect_row(
        &self,
        layer_id: String,
        rowid: i64,
        frame_id: Option<String>,
    ) -> Result<String, EngineError> {
        self.with(|s| {
            Ok(serde_json::to_string(&s.feature_geometry_inspect_row(
                &layer_id,
                rowid,
                frame_id.as_deref(),
            )?)?)
        })
    }

    pub fn feature_geometry_get(
        &self,
        layer_id: String,
        key: String,
        frame_id: Option<String>,
    ) -> Result<String, EngineError> {
        self.with(|s| {
            Ok(serde_json::to_string(&s.feature_geometry_get(
                &layer_id,
                &key,
                frame_id.as_deref(),
            )?)?)
        })
    }

    pub fn feature_geometry_edit(
        &self,
        admission: std::sync::Arc<crate::NativeEditAdmission>,
        layer_id: String,
        key: String,
        frame_id: Option<String>,
        edit_json: String,
    ) -> Result<bool, EngineError> {
        let edit = serde_json::from_str(&edit_json).map_err(failed)?;
        self.with_native_edit(&admission, |s| {
            Ok(
                s.feature_geometry_edit(&layer_id, &key, frame_id.as_deref(), edit)?
                    .changed,
            )
        })
    }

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
    fn native_anchor_transport_refuses_retired_admission_without_an_edit() {
        if carto_data::Database::open_in_memory().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let road = dir.path().join("road.geojson");
        std::fs::write(&road, r#"{"type":"Feature","properties":{},"geometry":{"type":"LineString","coordinates":[[1,1],[2,1]]}}"#).unwrap();
        let engine = Engine::new();
        let layer = engine
            .import_vector(road.display().to_string(), None)
            .unwrap()
            .id;
        let surface = json!({"type":"map","width":200,"height":150});
        let q = json!({"surface":surface,"selector":{"type":"feature","layer_id":layer,"key":"0"}})
            .to_string();
        let inspect = || {
            serde_json::from_str::<Value>(&engine.feature_anchor_inspect(q.clone()).unwrap())
                .unwrap()
        };
        let selected = inspect();
        let [x, y] =
            serde_json::from_value::<[f64; 2]>(selected["drawn_display"]["coordinates"][0].clone())
                .unwrap();
        let g = &selected["geometry"];
        let edit = json!({
            "surface":surface, "layer_id":layer, "key":"0",
            "document_id":g["document_id"], "revision":g["revision"], "base_hash":g["base_hash"],
            "action":{"type":"move", "vertex":0, "point":[x,y-5.], "snap_radius":0}
        })
        .to_string();
        let history = engine.document_lifecycle_control();
        let retired = history.begin_native_edit().unwrap();
        retired.finish();
        assert!(engine.feature_anchor_edit(retired, edit.clone()).is_err());
        assert_eq!(selected, inspect());
        let admit = history.begin_native_edit().unwrap();
        assert!(
            engine
                .feature_anchor_edit(admit.clone(), edit.clone())
                .unwrap()
        );
        assert!(engine.feature_anchor_edit(admit.clone(), edit).is_err());
        admit.finish();
        let saved = inspect();
        assert_eq!(saved["geometry"]["source_path"], g["source_path"]);
        assert_ne!(saved["drawn_display"], selected["drawn_display"]);
    }

    #[test]
    fn native_geometry_transport_refuses_retired_admission_and_reopens_source_nodes() {
        if let Err(e) = carto_data::Database::open_in_memory() {
            eprintln!("skipped: spatial unavailable ({e})");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("road.geojson");
        std::fs::write(&source,r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},"geometry":{"type":"LineString","coordinates":[[0,1],[2,1]]}}]}"#).unwrap();
        let engine = Engine::new();
        let layer = engine
            .import_vector(source.display().to_string(), None)
            .unwrap()
            .id;
        let inspect: Value = serde_json::from_str(
            &engine
                .feature_geometry_inspect_row(layer.clone(), 0, None)
                .unwrap(),
        )
        .unwrap();
        let edit=json!({"document_id":inspect["document_id"],"revision":inspect["revision"],"base_hash":inspect["base_hash"],"path":{"type":"LineString","coordinates":[[0.,1.],[1.,3.],[2.,1.]]}}).to_string();
        let history = engine.document_lifecycle_control();
        let mut incomplete: Value = serde_json::from_str(&edit).unwrap();
        incomplete.as_object_mut().unwrap().remove("path");
        let missing = history.begin_native_edit().unwrap();
        assert!(
            engine
                .feature_geometry_edit(
                    missing.clone(),
                    layer.clone(),
                    "0".into(),
                    None,
                    incomplete.to_string()
                )
                .is_err()
        );
        missing.finish();
        let retired = history.begin_native_edit().unwrap();
        retired.finish();
        assert!(
            engine
                .feature_geometry_edit(retired, layer.clone(), "0".into(), None, edit.clone())
                .is_err()
        );
        let admit = history.begin_native_edit().unwrap();
        assert!(
            engine
                .feature_geometry_edit(admit.clone(), layer.clone(), "0".into(), None, edit)
                .unwrap()
        );
        admit.finish();
        let after: Value = serde_json::from_str(
            &engine
                .feature_geometry_get(layer.clone(), "0".into(), None)
                .unwrap(),
        )
        .unwrap();
        assert_eq!(after["source_path"], inspect["source_path"]);
        assert_eq!(
            after["representation"]["path"]["coordinates"][1],
            json!([1., 3.])
        );
        let package = dir.path().join("nodes.bcarto").display().to_string();
        engine.save_package(package.clone()).unwrap();
        let reopened = Engine::new();
        reopened.open_package(package).unwrap();
        let saved: Value = serde_json::from_str(
            &reopened
                .feature_geometry_get(layer.clone(), "0".into(), None)
                .unwrap(),
        )
        .unwrap();
        assert_eq!(saved, after);
        engine.undo().unwrap();
        let undo: Value = serde_json::from_str(
            &engine
                .feature_geometry_get(layer, "0".into(), None)
                .unwrap(),
        )
        .unwrap();
        assert!(undo["representation"].is_null());
    }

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
