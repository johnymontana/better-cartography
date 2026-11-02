//! Native transport for the typed document visibility declaration (#990).
use crate::{Engine, EngineError};
use carto_session::{SessionError, VisibilityAssumptions};

#[uniffi::export]
impl Engine {
    /// VisibilityInspection JSON from a single read, including the expected
    /// revision to send when the user accepts any edits.
    pub fn visibility_settings(&self) -> Result<String, EngineError> {
        self.with(|s| Ok(serde_json::to_string(&s.visibility_settings())?))
    }

    /// Accept the four sightline assumptions in the visibility schema.
    /// A stale or locked document refuses the edit before creating history.
    pub fn set_visibility_settings(
        &self,
        assumptions_json: String,
        expected_revision: u64,
    ) -> Result<bool, EngineError> {
        let assumptions: VisibilityAssumptions =
            serde_json::from_str(&assumptions_json).map_err(SessionError::from)?;
        self.with(|s| s.set_visibility_settings(assumptions, expected_revision))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn ffi_visibility_accepts_one_draft_and_refuses_its_stale_replay() {
        let engine = Engine::new();
        let inspect =
            || serde_json::from_str::<Value>(&engine.visibility_settings().unwrap()).unwrap();
        let before = inspect();
        let revision = before["document_revision"].as_u64().unwrap();
        let draft = json!({
            "observer_height_m": null, "max_distance_m": 21000.0,
            "target_height_m": 0, "curvature_coefficient": 1
        });
        assert!(
            engine
                .set_visibility_settings(draft.to_string(), revision)
                .unwrap()
        );
        assert!(
            engine
                .set_visibility_settings(draft.to_string(), revision)
                .is_err()
        );
        let saved = inspect();
        assert_eq!(saved["settings"]["max_distance_m"], 21000.0);
        assert_eq!(saved["saved"], true);
        assert_eq!(saved["calculation_available"], false);
        engine.undo().unwrap();
        assert_eq!(inspect()["saved"], false);
    }
}
