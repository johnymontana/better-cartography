//! Frame-linked north arrows through the FFI (#865), as JSON text: each
//! string is the `carto_session` type serialized exactly
//! (`schemas/art.schema.json`), as `carto art add north-arrow --json` and
//! `carto art get --json` print it. A removal that says what to do with
//! arrows linked to a removed frame is `Engine.art_remove_with`, shared
//! with scale bars.

use carto_session::{NorthArrowPatch, NorthArrowSpec, SessionError};

use crate::{Engine, EngineError};

fn failed(e: serde_json::Error) -> EngineError {
    EngineError::from(SessionError::from(e))
}

#[uniffi::export]
impl Engine {
    /// Put a north arrow from a `NorthArrowSpec` JSON object (`frame`,
    /// `at_pt`, and optionally `mode`, `reference`, `style`, `size_pt`,
    /// `font`, `name`, `fill`, `index`) on a page, linked to a map frame on
    /// it, as one undo step; its `NorthArrowRecord` as JSON, with the
    /// convergence it measures on the frame. A frame that is not a map frame
    /// on the page is refused at `/frame`.
    pub fn page_north_arrow_add(
        &self,
        page_id: String,
        spec_json: String,
    ) -> Result<String, EngineError> {
        let spec: NorthArrowSpec = serde_json::from_str(&spec_json).map_err(failed)?;
        let record = self.with(|s| s.add_north_arrow(&page_id, spec))?;
        serde_json::to_string(&record).map_err(failed)
    }

    /// Check the native document and revision under the same lock as the edit.
    pub fn page_north_arrow_add_native(
        &self,
        admission: std::sync::Arc<crate::NativeEditAdmission>,
        expected_revision: u64,
        page_id: String,
        spec_json: String,
    ) -> Result<String, EngineError> {
        let spec: NorthArrowSpec = serde_json::from_str(&spec_json).map_err(failed)?;
        let record = self.with_native_edit(&admission, |s| {
            s.check_revision(Some(expected_revision))?;
            s.add_north_arrow(&page_id, spec)
        })?;
        serde_json::to_string(&record).map_err(failed)
    }

    /// One north arrow's `NorthArrowRecord` as JSON: its record and what it
    /// measures on its frame now (the frame CRS, the reference, the
    /// convergence and the grid, true and drawn angles), or a `warning`
    /// saying why it has no measurement.
    pub fn page_north_arrow_get(&self, art_id: String) -> Result<String, EngineError> {
        let arrow = self.with(|s| s.north_arrow_get(&art_id))?;
        serde_json::to_string(&arrow).map_err(failed)
    }

    /// Change a north arrow from a `NorthArrowPatch` JSON object (`frame`,
    /// `mode`, `reference`, `style`, `size_pt`, `font`), as one undo step;
    /// `false` when nothing changes. Refused for a locked node, a node that
    /// is not a north arrow, and a frame that is not a map frame on its
    /// page, with nothing changed.
    pub fn page_north_arrow_set(
        &self,
        art_id: String,
        patch_json: String,
    ) -> Result<bool, EngineError> {
        let patch: NorthArrowPatch = serde_json::from_str(&patch_json).map_err(failed)?;
        self.with(|s| s.set_north_arrow(&art_id, patch))
    }

    /// Check the native document and revision under the same lock as the edit.
    pub fn page_north_arrow_set_native(
        &self,
        admission: std::sync::Arc<crate::NativeEditAdmission>,
        expected_revision: u64,
        art_id: String,
        patch_json: String,
    ) -> Result<bool, EngineError> {
        let patch: NorthArrowPatch = serde_json::from_str(&patch_json).map_err(failed)?;
        self.with_native_edit(&admission, |s| {
            s.check_revision(Some(expected_revision))?;
            s.set_north_arrow(&art_id, patch)
        })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use crate::Engine;

    fn added(call: Result<String, crate::EngineError>) -> (Value, String) {
        let v: Value = serde_json::from_str(&call.unwrap()).unwrap();
        let id = v["node"]["id"].as_str().unwrap().to_string();
        (v, id)
    }

    #[test]
    fn north_arrows_round_trip_engine_json_and_undo_exactly() {
        let engine = Engine::new();
        let page: Value = serde_json::from_str(
            &engine
                .page_add(json!({"size_pt": [595.0, 842.0]}).to_string())
                .unwrap(),
        )
        .unwrap();
        let page_id = page["id"].as_str().unwrap().to_string();
        let (_, frame) = added(
            engine.art_add_frame(
                page_id.clone(),
                json!({"at_pt": [56.0, 56.0], "size_pt": [288.0, 216.0],
                    "center": [500000.0, 5205000.0], "scale_denominator": 25000.0})
                .to_string(),
            ),
        );
        engine
            .art_frame_set(frame.clone(), json!({"crs": "EPSG:32632"}).to_string())
            .unwrap();
        let (record, arrow) = added(
            engine.page_north_arrow_add(
                page_id.clone(),
                json!({"frame": frame, "at_pt": [400.0, 56.0],
                "reference": {"point": {"x": 11.0, "y": 47.0, "crs": "EPSG:4326"}}})
                .to_string(),
            ),
        );
        assert_eq!(record["node"]["kind"]["type"], "north_arrow");
        assert_eq!(record["mode"], "true");
        let gamma = record["convergence_deg"].as_f64().unwrap();
        assert!((gamma - 1.463).abs() < 0.05, "{gamma}");
        let got: Value =
            serde_json::from_str(&engine.page_north_arrow_get(arrow.clone()).unwrap()).unwrap();
        assert_eq!(got, record);
        let before = engine.art_get(arrow.clone()).unwrap();
        assert!(
            engine
                .page_north_arrow_set(arrow.clone(), json!({"mode": "grid"}).to_string())
                .unwrap()
        );
        let grid: Value =
            serde_json::from_str(&engine.page_north_arrow_get(arrow.clone()).unwrap()).unwrap();
        assert_eq!(grid["drawn_deg"], 0.0);
        engine.undo().unwrap();
        assert_eq!(engine.art_get(arrow.clone()).unwrap(), before);
        // Bad values and malformed JSON are errors, not panics or changes.
        assert!(
            engine
                .page_north_arrow_set(arrow.clone(), "{".into())
                .is_err()
        );
        assert!(
            engine
                .page_north_arrow_set(arrow.clone(), json!({"mode": "magnetic"}).to_string())
                .is_err()
        );
        assert!(
            engine
                .page_north_arrow_add(
                    page_id,
                    json!({"frame": arrow, "at_pt": [0, 0]}).to_string()
                )
                .is_err()
        );
        assert!(engine.page_north_arrow_get(frame.clone()).is_err());
        // Its frame goes only with a choice.
        assert!(engine.art_remove(vec![frame.clone()]).is_err());
        assert_eq!(
            engine
                .art_remove_with(vec![frame.clone()], "\"remove\"".into())
                .unwrap(),
            2
        );
        engine.undo().unwrap();
        assert_eq!(engine.art_get(arrow).unwrap(), before);
    }
}
