//! Native parametric shape edits (#871). The originating gesture or inspector
//! owns both the native lifecycle admission and the expected document revision.
use crate::{Engine, EngineError, NativeEditAdmission};
use carto_session::{SessionError, ShapeGeometry, ShapeSpec};
use std::sync::Arc;

#[uniffi::export]
impl Engine {
    pub fn art_shape_add_native(
        &self,
        admission: Arc<NativeEditAdmission>,
        page_id: String,
        expected_revision: u64,
        spec_json: String,
    ) -> Result<String, EngineError> {
        let spec: ShapeSpec = serde_json::from_str(&spec_json).map_err(SessionError::from)?;
        self.with_native_edit(&admission, |s| {
            s.check_revision(Some(expected_revision))?;
            Ok(serde_json::to_string(&s.add_shape(&page_id, spec)?)?)
        })
    }

    pub fn art_shape_set_native(
        &self,
        admission: Arc<NativeEditAdmission>,
        art_id: String,
        expected_revision: u64,
        geometry_json: String,
    ) -> Result<bool, EngineError> {
        let geometry: ShapeGeometry =
            serde_json::from_str(&geometry_json).map_err(SessionError::from)?;
        self.with_native_edit(&admission, |s| {
            s.check_revision(Some(expected_revision))?;
            s.set_shape(&art_id, geometry)
        })
    }

    pub fn art_shape_expand_native(
        &self,
        admission: Arc<NativeEditAdmission>,
        art_id: String,
        expected_revision: u64,
    ) -> Result<bool, EngineError> {
        self.with_native_edit(&admission, |s| {
            s.check_revision(Some(expected_revision))?;
            s.expand_shape(&art_id)
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::Engine;
    use serde_json::{Value, json};
    #[test]
    fn native_parametric_shape_actions_refuse_retired_authority_and_stale_geometry() {
        let engine = Engine::new();
        let page: Value =
            serde_json::from_str(&engine.page_add(r#"{"size_pt":[200,150]}"#.into()).unwrap())
                .unwrap();
        let page = page["id"].as_str().unwrap().to_owned();
        let lifecycle = engine.document_lifecycle_control();
        let spec=json!({"at_pt":[10,10],"geometry":{"type":"star","w":40,"h":48,"points":5,"inner":0.4}}).to_string();
        let before = engine.revision();
        let retired = lifecycle.begin_native_edit().unwrap();
        retired.finish();
        assert!(
            engine
                .art_shape_add_native(retired, page.clone(), before, spec.clone())
                .is_err()
        );
        let live = lifecycle.begin_native_edit().unwrap();
        let record: Value = serde_json::from_str(
            &engine
                .art_shape_add_native(live.clone(), page.clone(), before, spec.clone())
                .unwrap(),
        )
        .unwrap();
        live.finish();
        let id = record["node"]["id"].as_str().unwrap().to_owned();
        let geometry = json!({"type":"star","w":50,"h":50,"points":7,"inner":0.3}).to_string();
        let revision = engine.revision();
        let live = lifecycle.begin_native_edit().unwrap();
        let original = engine.project_json().unwrap();
        let receipts = lifecycle.take_history_receipts();
        engine.set_terrain_writable(false).unwrap();
        assert!(
            engine
                .art_shape_add_native(live.clone(), page, revision, spec)
                .is_err()
        );
        assert!(
            engine
                .art_shape_set_native(live.clone(), id.clone(), revision, geometry.clone())
                .is_err()
        );
        assert!(
            engine
                .art_shape_expand_native(live.clone(), id.clone(), revision)
                .is_err()
        );
        assert_eq!(engine.project_json().unwrap(), original);
        assert_eq!(engine.revision(), revision);
        assert_eq!(lifecycle.take_history_receipts(), receipts);
        engine.set_terrain_writable(true).unwrap();
        assert!(
            engine
                .art_shape_set_native(live.clone(), id.clone(), before, geometry.clone())
                .is_err()
        );
        assert!(
            engine
                .art_shape_set_native(live.clone(), id.clone(), revision, geometry)
                .unwrap()
        );
        live.finish();
        let live = lifecycle.begin_native_edit().unwrap();
        assert!(
            engine
                .art_shape_expand_native(live.clone(), id.clone(), revision)
                .is_err()
        );
        assert!(
            engine
                .art_shape_expand_native(live.clone(), id.clone(), engine.revision())
                .unwrap()
        );
        live.finish();
        engine.undo().unwrap().unwrap();
        let art: Value = serde_json::from_str(&engine.art_get(id).unwrap()).unwrap();
        assert_eq!(art["node"]["kind"]["type"], "star");
        assert_eq!(art["node"]["kind"]["points"], 7);
    }
}
