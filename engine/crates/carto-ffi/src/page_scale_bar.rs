//! Frame-linked scale bars through the FFI (#853), as JSON text: each string
//! is the `carto_session` type serialized exactly (`schemas/art.schema.json`),
//! as `carto art add scale-bar --json` and `carto art get --json` print it.
//! A removal that says what to do with bars linked to a removed frame is
//! `Engine.art_remove_with`.

use carto_session::{LinkedArt, ScaleBarPatch, ScaleBarSpec, SessionError};

use crate::{Engine, EngineError};

fn failed(e: serde_json::Error) -> EngineError {
    EngineError::from(SessionError::from(e))
}

#[uniffi::export]
impl Engine {
    /// Put a scale bar from a `ScaleBarSpec` JSON object (`frame`, `at_pt`,
    /// and optionally `length_hint_pt`, `units`, `segments`, `style`,
    /// `font`, `show_note`, `name`, `fill`, `index`) on a page, linked to a
    /// map frame on it, as one undo step; its `ScaleBarRecord` as JSON,
    /// with what it measures on the frame. A frame that is not a map frame
    /// on the page is refused at `/frame`.
    pub fn page_scale_bar_add(
        &self,
        page_id: String,
        spec_json: String,
    ) -> Result<String, EngineError> {
        let spec: ScaleBarSpec = serde_json::from_str(&spec_json).map_err(failed)?;
        let record = self.with(|s| s.add_scale_bar(&page_id, spec))?;
        serde_json::to_string(&record).map_err(failed)
    }

    /// Check the native document and revision under the same lock as the edit.
    pub fn page_scale_bar_add_native(
        &self,
        admission: std::sync::Arc<crate::NativeEditAdmission>,
        expected_revision: u64,
        page_id: String,
        spec_json: String,
    ) -> Result<String, EngineError> {
        let spec: ScaleBarSpec = serde_json::from_str(&spec_json).map_err(failed)?;
        let record = self.with_native_edit(&admission, |s| {
            s.check_revision(Some(expected_revision))?;
            s.add_scale_bar(&page_id, spec)
        })?;
        serde_json::to_string(&record).map_err(failed)
    }

    /// One scale bar's `ScaleBarRecord` as JSON: its record and what it
    /// measures on its frame now (method, k, whether the scale varies, its
    /// ground and page lengths, labels and note), or a `warning` saying why
    /// it has no measurement.
    pub fn page_scale_bar_get(&self, art_id: String) -> Result<String, EngineError> {
        let bar = self.with(|s| s.scale_bar_get(&art_id))?;
        serde_json::to_string(&bar).map_err(failed)
    }

    /// Change a scale bar from a `ScaleBarPatch` JSON object (`frame`,
    /// `units`, `segments`, `length_hint_pt`, `style`, `font`,
    /// `show_note`), as one undo step; `false` when nothing changes.
    /// Refused for a locked node, a node that is not a scale bar, and a
    /// frame that is not a map frame on its page, with nothing changed.
    pub fn page_scale_bar_set(
        &self,
        art_id: String,
        patch_json: String,
    ) -> Result<bool, EngineError> {
        let patch: ScaleBarPatch = serde_json::from_str(&patch_json).map_err(failed)?;
        self.with(|s| s.set_scale_bar(&art_id, patch))
    }

    /// Check the native document and revision under the same lock as the edit.
    pub fn page_scale_bar_set_native(
        &self,
        admission: std::sync::Arc<crate::NativeEditAdmission>,
        expected_revision: u64,
        art_id: String,
        patch_json: String,
    ) -> Result<bool, EngineError> {
        let patch: ScaleBarPatch = serde_json::from_str(&patch_json).map_err(failed)?;
        self.with_native_edit(&admission, |s| {
            s.check_revision(Some(expected_revision))?;
            s.set_scale_bar(&art_id, patch)
        })
    }

    /// `art_remove` that says what to do with scale bars linked to a map
    /// frame it removes, from a `LinkedArt` JSON value: `"remove"` or
    /// `{"retarget": "<frame id>"}` (#853). Without it such a removal is
    /// refused with the problem code `linked`.
    pub fn art_remove_with(
        &self,
        art_ids: Vec<String>,
        linked_json: String,
    ) -> Result<u32, EngineError> {
        let linked: LinkedArt = serde_json::from_str(&linked_json).map_err(failed)?;
        self.with(|s| {
            let ids: Vec<&str> = art_ids.iter().map(String::as_str).collect();
            s.remove_art_with(&ids, Some(linked))
                .map(|n| u32::try_from(n).unwrap_or(u32::MAX))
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
    fn scale_bars_round_trip_engine_json_and_undo_exactly() {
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
                    "center": [500000.0, 5200000.0], "scale_denominator": 25000.0})
                .to_string(),
            ),
        );
        engine
            .art_frame_set(frame.clone(), json!({"crs": "EPSG:32632"}).to_string())
            .unwrap();
        let (record, bar) = added(engine.page_scale_bar_add(
            page_id.clone(),
            json!({"frame": frame, "at_pt": [56.0, 300.0], "length_hint_pt": 141.732}).to_string(),
        ));
        assert_eq!(record["node"]["kind"]["type"], "scale_bar");
        assert_eq!(record["unit"], "km");
        assert_eq!(record["ground_length_m"], 1000.0);
        let got: Value =
            serde_json::from_str(&engine.page_scale_bar_get(bar.clone()).unwrap()).unwrap();
        assert_eq!(got, record);
        let before = engine.art_get(bar.clone()).unwrap();
        assert!(
            engine
                .page_scale_bar_set(bar.clone(), json!({"segments": 2}).to_string())
                .unwrap()
        );
        engine.undo().unwrap();
        assert_eq!(engine.art_get(bar.clone()).unwrap(), before);
        // Bad values and malformed JSON are errors, not panics or changes.
        assert!(engine.page_scale_bar_set(bar.clone(), "{".into()).is_err());
        assert!(
            engine
                .page_scale_bar_set(bar.clone(), json!({"zoom": 2}).to_string())
                .is_err()
        );
        assert!(
            engine
                .page_scale_bar_add(page_id, json!({"frame": bar, "at_pt": [0, 0]}).to_string())
                .is_err()
        );
        assert!(engine.page_scale_bar_get(frame.clone()).is_err());
        // Its frame goes only with a choice.
        let linked = engine.art_remove(vec![frame.clone()]).unwrap_err();
        assert!(linked.to_string().contains("retarget"), "{linked}");
        assert!(
            engine
                .art_remove_with(vec![frame.clone()], "\"keep\"".into())
                .is_err()
        );
        assert_eq!(
            engine
                .art_remove_with(vec![frame.clone()], "\"remove\"".into())
                .unwrap(),
            2
        );
        engine.undo().unwrap();
        assert_eq!(engine.art_get(bar).unwrap(), before);
    }
}
