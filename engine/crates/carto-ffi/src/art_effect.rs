//! Artwork and map-layer effects through the FFI (#885, #891), as JSON text:
//! each string is the `carto_session` type serialized exactly
//! (`schemas/art.schema.json`'s `EffectRecord`, `Effect`, `EffectSpec` and
//! `EffectPatch`), as `carto art effect --json` prints it. Every edit that
//! changes something is one undo step.

use carto_session::{EffectPatch, EffectSpec, SessionError};

use crate::{Engine, EngineError};

fn failed(e: serde_json::Error) -> EngineError {
    EngineError::from(SessionError::from(e))
}

#[uniffi::export]
impl Engine {
    pub fn layer_effect_get(&self, layer_id: String) -> Result<String, EngineError> {
        let record = self.with(|s| s.layer_effect_get(&layer_id))?;
        serde_json::to_string(&record).map_err(failed)
    }

    pub fn layer_effect_set_native(
        &self,
        admission: std::sync::Arc<crate::NativeEditAdmission>,
        layer_id: String,
        expected_revision: u64,
        edit_json: String,
    ) -> Result<bool, EngineError> {
        let edit = serde_json::from_str(&edit_json).map_err(failed)?;
        self.with_native_edit(&admission, |s| {
            s.layer_effect_edit(&layer_id, expected_revision, edit)
        })
    }

    pub fn art_effect_set_native(
        &self,
        admission: std::sync::Arc<crate::NativeEditAdmission>,
        art_id: String,
        expected_revision: u64,
        edit_json: String,
    ) -> Result<bool, EngineError> {
        let edit = serde_json::from_str(&edit_json).map_err(failed)?;
        self.with_native_edit(&admission, |s| {
            s.art_effect_edit(&art_id, expected_revision, edit)
        })
    }

    /// Artwork `art_id`'s effects as an `EffectRecord` JSON object: its
    /// effects in the order they apply, and how far they
    /// reach past the node.
    pub fn art_effect_get(&self, art_id: String) -> Result<String, EngineError> {
        let record = self.with(|s| s.art_effect_get(&art_id))?;
        serde_json::to_string(&record).map_err(failed)
    }

    /// Add an effect from an `EffectSpec` JSON object, as one undo step;
    /// the new `Effect` (with its id) as JSON.
    pub fn art_effect_add(&self, art_id: String, spec_json: String) -> Result<String, EngineError> {
        let spec: EffectSpec = serde_json::from_str(&spec_json).map_err(failed)?;
        let effect = self.with(|s| s.art_effect_add(&art_id, spec))?;
        serde_json::to_string(&effect).map_err(failed)
    }

    /// Edit effect `effect_id` from an `EffectPatch` JSON object, as one
    /// undo step; `false`, and no step, when nothing changes.
    pub fn art_effect_set(
        &self,
        art_id: String,
        effect_id: String,
        patch_json: String,
    ) -> Result<bool, EngineError> {
        let patch: EffectPatch = serde_json::from_str(&patch_json).map_err(failed)?;
        self.with(|s| s.art_effect_set(&art_id, &effect_id, patch))
    }

    /// Remove effect `effect_id`, as one undo step.
    pub fn art_effect_remove(
        &self,
        art_id: String,
        effect_id: String,
    ) -> Result<bool, EngineError> {
        self.with(|s| s.art_effect_remove(&art_id, &effect_id))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use crate::{Engine, EngineError};

    #[test]
    fn effects_round_trip_json_and_undo_exactly() {
        let engine = Engine::new();
        let page: Value = serde_json::from_str(
            &engine
                .page_add(json!({"size_pt": [595.0, 842.0]}).to_string())
                .unwrap(),
        )
        .unwrap();
        let page_id = page["id"].as_str().unwrap().to_string();
        let record: Value = serde_json::from_str(
            &engine
                .art_add_rect(
                    page_id,
                    json!({"at_pt": [10.0, 20.0], "size_pt": [30.0, 40.0], "fill": "#c33"})
                        .to_string(),
                )
                .unwrap(),
        )
        .unwrap();
        let art = record["node"]["id"].as_str().unwrap().to_string();
        let before = engine.art_effect_get(art.clone()).unwrap();
        let shadow: Value = serde_json::from_str(
            &engine
                .art_effect_add(
                    art.clone(),
                    json!({"kind": "drop_shadow", "dx_pt": 2.0, "dy_pt": 2.0, "blur_pt": 4.0,
                        "color": "#000000", "opacity": 0.6})
                    .to_string(),
                )
                .unwrap(),
        )
        .unwrap();
        assert_eq!(shadow["kind"]["type"], "drop_shadow");
        let id = shadow["id"].as_str().unwrap().to_string();
        let listed: Value =
            serde_json::from_str(&engine.art_effect_get(art.clone()).unwrap()).unwrap();
        assert_eq!(listed["effects"][0], shadow);
        assert_eq!(listed["outset_pt"], json!([4.0, 4.0, 8.0, 8.0]));
        // An unchanged patch records nothing; a change is one step.
        assert!(
            !engine
                .art_effect_set(art.clone(), id.clone(), json!({"dx_pt": 2.0}).to_string())
                .unwrap()
        );
        assert!(
            engine
                .art_effect_set(
                    art.clone(),
                    id.clone(),
                    json!({"enabled": false}).to_string()
                )
                .unwrap()
        );
        assert!(engine.art_effect_remove(art.clone(), id).unwrap());
        engine.undo().unwrap();
        engine.undo().unwrap();
        engine.undo().unwrap();
        assert_eq!(engine.art_effect_get(art.clone()).unwrap(), before);
        // Bad JSON and an unknown effect are errors, not panics.
        assert!(matches!(
            engine.art_effect_add(art.clone(), "{".into()),
            Err(EngineError::Failed(_))
        ));
        assert!(
            engine
                .art_effect_remove(art, "not-an-effect".into())
                .is_err()
        );
    }
    #[test]
    fn layer_glow_is_revision_and_document_bound_and_preserves_the_disabled_recipe() {
        let engine = Engine::new();
        let mut project = carto_core::Project::new("Atlas");
        let coast = carto_core::Layer::group("Land", vec![]);
        let id = coast.id.to_string();
        project.replace_layers(vec![coast]);
        engine
            .load_project_json(project.to_json().unwrap())
            .unwrap();
        let inspect = || -> Value {
            serde_json::from_str(&engine.layer_effect_get(id.clone()).unwrap()).unwrap()
        };
        let edit = |revision, input: Value| {
            let admission = engine
                .document_lifecycle_control()
                .begin_native_edit()
                .unwrap();
            let result = engine.layer_effect_set_native(
                admission.clone(),
                id.clone(),
                revision,
                input.to_string(),
            );
            admission.finish();
            result
        };
        let add = json!({"op": "add", "spec": {"kind": "inner_shadow", "dx_pt": 4, "dy_pt": -2, "choke": 0.5, "size_pt": 8, "blend": "multiply"}});
        let old_revision = engine.revision();
        assert!(edit(old_revision, add.clone()).unwrap());
        let record = inspect();
        let shadow = &record["effects"][0];
        assert_eq!(shadow["kind"]["size_pt"], 8.0);
        assert_eq!(record["outset_pt"], json!([0.0, 0.0, 0.0, 0.0]));
        assert!(edit(old_revision, add.clone()).is_err());
        let off = json!({"op": "set", "effect_id": shadow["id"], "patch": {"enabled":false}});
        assert!(edit(engine.revision(), off.clone()).unwrap());
        let now = engine.revision();
        assert!(!edit(now, off).unwrap());
        assert_eq!(now, engine.revision());
        engine.undo().unwrap();
        assert_eq!(inspect()["effects"], record["effects"]);
        engine.redo().unwrap();
        assert_eq!(inspect()["effects"][0]["enabled"], false);
        engine.set_layer_locked(id.clone(), true).unwrap();
        let locked = engine.project_json().unwrap();
        assert!(edit(engine.revision(), add.clone()).is_err());
        assert_eq!(engine.project_json().unwrap(), locked);
        engine.set_layer_locked(id.clone(), false).unwrap();

        // Reloading preserves layer IDs. Even the new revision cannot
        // authorize a delayed Apply from the original document control.
        let old = engine
            .document_lifecycle_control()
            .begin_native_edit()
            .unwrap();
        engine
            .load_project_json(engine.project_json().unwrap())
            .unwrap();
        let replaced = engine.project_json().unwrap();
        assert!(
            engine
                .layer_effect_set_native(old.clone(), id, engine.revision(), add.to_string())
                .is_err()
        );
        old.finish();
        assert_eq!(engine.project_json().unwrap(), replaced);
    }
}
