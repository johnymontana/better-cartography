//! A node's appearance stack through the FFI (#866), as JSON text: each
//! string is the `carto_session` type serialized exactly
//! (`schemas/art.schema.json`'s `AppearanceRecord`, `AppearanceSlot`,
//! `SlotSpec` and `SlotPatch`), as `carto art appearance --json` prints it.
//! Every edit that changes something is one undo step.

use carto_session::{SessionError, SlotPatch, SlotSpec};

use crate::{Engine, EngineError};

fn failed(e: serde_json::Error) -> EngineError {
    EngineError::from(SessionError::from(e))
}

#[uniffi::export]
impl Engine {
    /// Apply the exact slot edit authorized by the open document's inspector.
    pub fn art_appearance_edit_native(
        &self,
        admission: std::sync::Arc<crate::NativeEditAdmission>,
        art_id: String,
        expected_revision: u64,
        edit_json: String,
    ) -> Result<bool, EngineError> {
        let edit = serde_json::from_str(&edit_json).map_err(failed)?;
        self.with_native_edit(&admission, |s| {
            s.art_appearance_edit(&art_id, expected_revision, edit)
        })
    }

    /// Artwork `art_id`'s appearance as an `AppearanceRecord` JSON object:
    /// its fill and stroke slots, bottom first.
    pub fn art_appearance_get(&self, art_id: String) -> Result<String, EngineError> {
        let record = self.with(|s| s.art_appearance_get(&art_id))?;
        serde_json::to_string(&record).map_err(failed)
    }

    /// Add a slot from a `SlotSpec` JSON object, as one undo step; the new
    /// `AppearanceSlot` (with its id) as JSON.
    pub fn art_appearance_add(
        &self,
        art_id: String,
        spec_json: String,
    ) -> Result<String, EngineError> {
        let spec: SlotSpec = serde_json::from_str(&spec_json).map_err(failed)?;
        let slot = self.with(|s| s.art_appearance_add(&art_id, spec))?;
        serde_json::to_string(&slot).map_err(failed)
    }

    /// Edit slot `slot_id` from a `SlotPatch` JSON object, as one undo
    /// step; `false`, and no step, when nothing changes.
    pub fn art_appearance_set(
        &self,
        art_id: String,
        slot_id: String,
        patch_json: String,
    ) -> Result<bool, EngineError> {
        let patch: SlotPatch = serde_json::from_str(&patch_json).map_err(failed)?;
        self.with(|s| s.art_appearance_set(&art_id, &slot_id, patch))
    }

    /// Remove slot `slot_id`, as one undo step.
    pub fn art_appearance_remove(
        &self,
        art_id: String,
        slot_id: String,
    ) -> Result<bool, EngineError> {
        self.with(|s| s.art_appearance_remove(&art_id, &slot_id))
    }

    /// Put the slots in the order `slot_ids` gives, bottom first (each id
    /// exactly once), as one undo step; `false`, and no step, when the
    /// order is unchanged.
    pub fn art_appearance_reorder(
        &self,
        art_id: String,
        slot_ids: Vec<String>,
    ) -> Result<bool, EngineError> {
        let ids: Vec<&str> = slot_ids.iter().map(String::as_str).collect();
        self.with(|s| s.art_appearance_reorder(&art_id, &ids))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use crate::{Engine, EngineError};

    fn slot_id(json: &str) -> String {
        let slot: Value = serde_json::from_str(json).unwrap();
        slot["id"].as_str().unwrap().to_string()
    }

    #[test]
    fn appearance_slots_round_trip_json_and_reorder_undoes_exactly() {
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
        let wide = slot_id(
            &engine
                .art_appearance_add(
                    art.clone(),
                    json!({"kind": "stroke", "paint": "#ffffff", "width_pt": 4.0}).to_string(),
                )
                .unwrap(),
        );
        let narrow = slot_id(
            &engine
                .art_appearance_add(
                    art.clone(),
                    json!({"kind": "stroke", "paint": "#333333", "width_pt": 2.0}).to_string(),
                )
                .unwrap(),
        );
        let before = engine.art_appearance_get(art.clone()).unwrap();
        let listed: Value = serde_json::from_str(&before).unwrap();
        let ids: Vec<String> = listed["slots"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["id"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(ids.len(), 3);
        assert_eq!(&ids[1..], &[wide.clone(), narrow.clone()]);

        let swapped = vec![ids[0].clone(), narrow.clone(), wide.clone()];
        assert!(
            engine
                .art_appearance_reorder(art.clone(), swapped.clone())
                .unwrap()
        );
        assert!(!engine.art_appearance_reorder(art.clone(), swapped).unwrap());
        engine.undo().unwrap();
        assert_eq!(engine.art_appearance_get(art.clone()).unwrap(), before);

        // An unchanged patch records nothing; a change is one step.
        assert!(
            !engine
                .art_appearance_set(
                    art.clone(),
                    wide.clone(),
                    json!({"width_pt": 4.0}).to_string()
                )
                .unwrap()
        );
        assert!(
            engine
                .art_appearance_set(
                    art.clone(),
                    wide.clone(),
                    json!({"enabled": false}).to_string()
                )
                .unwrap()
        );
        assert!(engine.art_appearance_remove(art.clone(), narrow).unwrap());
        engine.undo().unwrap();
        engine.undo().unwrap();
        assert_eq!(engine.art_appearance_get(art.clone()).unwrap(), before);

        // Bad JSON and an unknown slot are errors, not panics.
        assert!(matches!(
            engine.art_appearance_add(art.clone(), "{".into()),
            Err(EngineError::Failed(_))
        ));
        assert!(
            engine
                .art_appearance_remove(art, "not-a-slot".into())
                .is_err()
        );
    }
}
