//! A map frame's grids through the FFI (#872), as JSON text: each string
//! is the `carto_session` type serialized exactly
//! (`schemas/art.schema.json`), as `carto art grid --json` prints it.

use carto_core::art::FrameGrid;
use carto_session::SessionError;

use crate::{Engine, EngineError};

fn failed(e: serde_json::Error) -> EngineError {
    EngineError::from(SessionError::from(e))
}

#[uniffi::export]
impl Engine {
    /// The map frame `art_id`'s grids and what each draws: its
    /// `FrameGrids` as JSON (each grid's kind, interval, style, resolved
    /// interval and unit, how many lines cross the frame, the portions that
    /// do not project, and why a grid draws nothing).
    pub fn art_frame_grids(&self, art_id: String) -> Result<String, EngineError> {
        let grids = self.with(|s| s.frame_grids(&art_id))?;
        serde_json::to_string(&grids).map_err(failed)
    }

    /// Replace the map frame `art_id`'s grids with a JSON array of
    /// `FrameGrid` (`[{"kind": {"type": "graticule"}, "interval": {"value":
    /// 30}}]`; `[]` removes them) as one undo step. `false` when nothing
    /// changes. Refused for a locked frame, a node that is not a frame, an
    /// interval not more than 0 or making more than 1000 lines in the
    /// frame, and a grid CRS that is unreadable or geographic.
    pub fn art_frame_grid_set(
        &self,
        art_id: String,
        grids_json: String,
    ) -> Result<bool, EngineError> {
        let grids: Vec<FrameGrid> = serde_json::from_str(&grids_json).map_err(failed)?;
        self.with(|s| s.set_frame_grids(&art_id, grids))
    }

    /// Host-only compare and replace under this document's native edit authority.
    pub fn art_frame_grid_set_native(
        &self,
        admission: std::sync::Arc<crate::NativeEditAdmission>,
        incarnation: String,
        art_id: String,
        expected_json: String,
        grids_json: String,
    ) -> Result<bool, EngineError> {
        let expected: Vec<FrameGrid> = serde_json::from_str(&expected_json).map_err(failed)?;
        let grids: Vec<FrameGrid> = serde_json::from_str(&grids_json).map_err(failed)?;
        self.with_native_edit(&admission, |s| {
            s.set_frame_grids_if_current(&incarnation, &art_id, &expected, grids)
        })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use crate::Engine;

    #[test]
    fn grids_round_trip_engine_json_and_undo_exactly() {
        let engine = Engine::new();
        let page: Value = serde_json::from_str(
            &engine
                .page_add(json!({"size_pt": [595.0, 842.0]}).to_string())
                .unwrap(),
        )
        .unwrap();
        let page_id = page["id"].as_str().unwrap().to_string();
        let frame: Value = serde_json::from_str(
            &engine
                .art_add_frame(
                    page_id,
                    json!({"center": [0, 0], "scale_denominator": 5e7}).to_string(),
                )
                .unwrap(),
        )
        .unwrap();
        let id = frame["node"]["id"].as_str().unwrap().to_string();
        let empty: Value =
            serde_json::from_str(&engine.art_frame_grids(id.clone()).unwrap()).unwrap();
        assert_eq!(empty["grids"], json!([]));
        let grids = json!([{"kind": {"type": "graticule"}, "interval": {"value": 10}}]);
        assert!(
            engine
                .art_frame_grid_set(id.clone(), grids.to_string())
                .unwrap()
        );
        assert!(
            !engine
                .art_frame_grid_set(id.clone(), grids.to_string())
                .unwrap()
        );
        // Another editor installed `grids` after the native sheet observed an
        // empty list. Neither a stale list nor a replaced document may commit.
        let control = engine.document_lifecycle_control();
        let admission = control.begin_native_edit().unwrap();
        let revision = engine.revision();
        for (owner, expected) in [
            (control.incarnation_id(), "[]".into()),
            (uuid::Uuid::new_v4().to_string(), grids.to_string()),
        ] {
            assert!(
                engine
                    .art_frame_grid_set_native(
                        admission.clone(),
                        owner,
                        id.clone(),
                        expected,
                        "[]".into()
                    )
                    .is_err()
            );
            assert_eq!(engine.revision(), revision);
        }
        admission.finish();
        let listed: Value =
            serde_json::from_str(&engine.art_frame_grids(id.clone()).unwrap()).unwrap();
        assert_eq!(listed["grids"][0]["resolved_interval"], 10.0);
        assert_eq!(listed["grids"][0]["unit"], "degree");
        engine.undo().unwrap();
        let undone: Value =
            serde_json::from_str(&engine.art_frame_grids(id.clone()).unwrap()).unwrap();
        assert_eq!(undone["grids"], json!([]), "one undo removes it");
        // Malformed JSON, an unknown field and a bad interval are errors.
        for bad in [
            "[".to_string(),
            json!([{"kind": {"type": "graticule"}, "every": 3}]).to_string(),
            json!([{"kind": {"type": "graticule"}, "interval": {"value": 0}}]).to_string(),
        ] {
            assert!(
                engine.art_frame_grid_set(id.clone(), bad.clone()).is_err(),
                "{bad}"
            );
        }
    }
}
