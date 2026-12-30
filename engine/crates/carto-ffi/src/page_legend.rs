//! Dynamic legends through the FFI (#856), as JSON text: each string is the
//! `carto_session` type serialized exactly (`schemas/art.schema.json`), as
//! `carto art add legend --json` and `carto art get --json` print it. A
//! removal that says what to do with legends linked to a removed frame is
//! `Engine.art_remove_with`, as for scale bars.

use carto_session::{LegendOverrideAction, LegendPatch, LegendSpec, SessionError};

use crate::{Engine, EngineError};

fn failed(e: serde_json::Error) -> EngineError {
    EngineError::from(SessionError::from(e))
}

#[uniffi::export]
impl Engine {
    /// Put a legend from a `LegendSpec` JSON object (`frame`, `at_pt`, and
    /// optionally `entries_policy`, `columns`, `max_height_pt`, `heading`,
    /// `font`, `align`, `tracking_pt`, `name`, `fill`, `index`) on a page,
    /// linked to a map frame on it, as one undo step; its `LegendRecord` as
    /// JSON, with its entries laid out from the frame. A frame that is not
    /// a map frame on the page is refused at `/frame`.
    pub fn page_legend_add(
        &self,
        page_id: String,
        spec_json: String,
    ) -> Result<String, EngineError> {
        let spec: LegendSpec = serde_json::from_str(&spec_json).map_err(failed)?;
        let record = self.with(|s| s.add_legend(&page_id, spec))?;
        serde_json::to_string(&record).map_err(failed)
    }

    pub fn page_legend_add_native(
        &self,
        admission: std::sync::Arc<crate::NativeEditAdmission>,
        expected_revision: u64,
        page_id: String,
        spec_json: String,
    ) -> Result<String, EngineError> {
        let spec: LegendSpec = serde_json::from_str(&spec_json).map_err(failed)?;
        let record = self.with_native_edit(&admission, |s| {
            s.check_revision(Some(expected_revision))?;
            s.add_legend(&page_id, spec)
        })?;
        serde_json::to_string(&record).map_err(failed)
    }

    /// One legend's `LegendRecord` as JSON: its record and its entries as
    /// laid out from its frame now (each entry's id, label, sample kind and
    /// box; the ids that do not fit; diagnostics), or a `warning` saying
    /// why it lists nothing.
    pub fn page_legend_get(&self, art_id: String) -> Result<String, EngineError> {
        let legend = self.with(|s| s.legend_get(&art_id))?;
        serde_json::to_string(&legend).map_err(failed)
    }

    /// All configured samples and their retained orphaned edits, before the
    /// visibility policy and column limit are applied, with the revision to edit.
    pub fn page_legend_overrides(&self, art_id: String) -> Result<String, EngineError> {
        let record = self.with(|s| s.legend_overrides(&art_id))?;
        serde_json::to_string(&record).map_err(failed)
    }

    /// A typed set, reorder, or reconcile action applied to the inspected revision.
    pub fn page_legend_edit_override(
        &self,
        admission: std::sync::Arc<crate::NativeEditAdmission>,
        art_id: String,
        expected_revision: u64,
        action_json: String,
    ) -> Result<bool, EngineError> {
        let action: LegendOverrideAction = serde_json::from_str(&action_json).map_err(failed)?;
        self.with_native_edit(&admission, |s| {
            s.edit_legend_override(&art_id, expected_revision, action)
        })
    }

    /// Change a legend from a `LegendPatch` JSON object (`frame`,
    /// `entries_policy`, `columns`, `max_height_pt`, `heading`, `font`,
    /// `align`, `tracking_pt`; `null` clears the maximum height or the
    /// heading), as one undo step; `false` when nothing changes. Refused for
    /// a locked node, a node that is not a legend, and a frame that is not a
    /// map frame on its page, with nothing changed.
    pub fn page_legend_set(&self, art_id: String, patch_json: String) -> Result<bool, EngineError> {
        let patch: LegendPatch = serde_json::from_str(&patch_json).map_err(failed)?;
        self.with(|s| s.set_legend(&art_id, patch))
    }

    pub fn page_legend_set_native(
        &self,
        admission: std::sync::Arc<crate::NativeEditAdmission>,
        art_id: String,
        expected_revision: u64,
        patch_json: String,
    ) -> Result<bool, EngineError> {
        let patch: LegendPatch = serde_json::from_str(&patch_json).map_err(failed)?;
        self.with_native_edit(&admission, |s| {
            s.check_revision(Some(expected_revision))?;
            s.set_legend(&art_id, patch)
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
    fn legends_round_trip_engine_json_and_undo_exactly() {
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
                    "center": [0.0, 0.0], "scale_denominator": 1.5e8})
                .to_string(),
            ),
        );
        let (record, legend) = added(
            engine.page_legend_add(
                page_id.clone(),
                json!({"frame": frame, "at_pt": [56.0, 300.0], "heading": "Legend",
                "columns": 2})
                .to_string(),
            ),
        );
        assert_eq!(record["node"]["kind"]["type"], "legend");
        assert_eq!(record["frame_id"], frame.as_str());
        // A project without layers lists nothing, and says nothing is over.
        assert_eq!(record["entry_count"], 0);
        assert_eq!(record["overflow"], json!([]));
        let got: Value =
            serde_json::from_str(&engine.page_legend_get(legend.clone()).unwrap()).unwrap();
        assert_eq!(got, record);
        let before = engine.art_get(legend.clone()).unwrap();
        assert!(
            engine
                .page_legend_set(
                    legend.clone(),
                    json!({"columns": 3, "heading": null}).to_string()
                )
                .unwrap()
        );
        assert_ne!(engine.art_get(legend.clone()).unwrap(), before);
        engine.undo().unwrap();
        assert_eq!(engine.art_get(legend.clone()).unwrap(), before);
        // Bad values and malformed JSON are errors, not panics or changes.
        assert!(engine.page_legend_set(legend.clone(), "{".into()).is_err());
        assert!(
            engine
                .page_legend_set(legend.clone(), json!({"zoom": 2}).to_string())
                .is_err()
        );
        assert!(
            engine
                .page_legend_set(legend.clone(), json!({"columns": 0}).to_string())
                .is_err()
        );
        assert!(
            engine
                .page_legend_add(
                    page_id,
                    json!({"frame": legend, "at_pt": [0, 0]}).to_string()
                )
                .is_err()
        );
        assert!(engine.page_legend_get(frame.clone()).is_err());
        assert_eq!(engine.art_get(legend.clone()).unwrap(), before);
        // Its frame goes only with a choice.
        let linked = engine.art_remove(vec![frame.clone()]).unwrap_err();
        assert!(linked.to_string().contains("retarget"), "{linked}");
        assert_eq!(
            engine
                .art_remove_with(vec![frame.clone()], "\"remove\"".into())
                .unwrap(),
            2
        );
        engine.undo().unwrap();
        let revision = engine.revision();
        let owner = engine.document_lifecycle_control();
        let admission = owner.begin_native_edit().unwrap();
        assert!(
            engine
                .page_legend_set_native(
                    admission.clone(),
                    legend.clone(),
                    revision - 1,
                    r#"{"columns":3}"#.into()
                )
                .is_err()
        );
        owner.invalidate();
        assert!(
            engine
                .page_legend_set_native(
                    admission.clone(),
                    legend.clone(),
                    revision,
                    r#"{"columns":3}"#.into()
                )
                .is_err()
        );
        admission.finish();
        assert_eq!(engine.revision(), revision);
        assert_eq!(engine.art_get(legend).unwrap(), before);
    }
}
