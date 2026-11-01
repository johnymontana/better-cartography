//! Attribution blocks on pages through the FFI (#884), as JSON text: each
//! string is the `carto_session` type serialized exactly
//! (`schemas/art.schema.json`), as `carto page attribution add|get|set|apply
//! --json` print it.

use carto_session::{AttributionPatch, AttributionSpec, SessionError};

use crate::{Engine, EngineError};

fn failed(e: serde_json::Error) -> EngineError {
    EngineError::from(SessionError::from(e))
}

#[uniffi::export]
impl Engine {
    /// Put an attribution block from an `AttributionSpec` JSON object on a
    /// page, its credits generated from its scope's map frames, as one undo
    /// step; its `ArtRecord` as JSON.
    pub fn page_attribution_add(
        &self,
        page_id: String,
        spec_json: String,
    ) -> Result<String, EngineError> {
        let spec: AttributionSpec = serde_json::from_str(&spec_json).map_err(failed)?;
        let record = self.with(|s| s.add_attribution(&page_id, spec))?;
        serde_json::to_string(&record).map_err(failed)
    }

    /// One block's `AttributionRecord` as JSON: its record and layout, the
    /// credits its scope gives now, whether the stored ones are stale, their
    /// sources and the diagnostics preflight (#893) reads.
    pub fn page_attribution_get(&self, art_id: String) -> Result<String, EngineError> {
        let block = self.with(|s| s.attribution_get(&art_id))?;
        serde_json::to_string(&block).map_err(failed)
    }

    /// Change a block's scope, font, alignment, tracking, separator, prefix
    /// or suffix from an `AttributionPatch` JSON object, as one undo step;
    /// `false` when nothing changes. A new scope regenerates the credits in
    /// the same step.
    pub fn page_attribution_set(
        &self,
        art_id: String,
        patch_json: String,
    ) -> Result<bool, EngineError> {
        let patch: AttributionPatch = serde_json::from_str(&patch_json).map_err(failed)?;
        self.with(|s| s.set_attribution(&art_id, patch))
    }

    /// Regenerate a block's credits from its scope as one undo step (none
    /// when they are current); the `AttributionRegeneration` as JSON.
    pub fn page_attribution_apply(&self, art_id: String) -> Result<String, EngineError> {
        let regeneration = self.with(|s| s.regenerate_attribution(&art_id))?;
        serde_json::to_string(&regeneration).map_err(failed)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use crate::Engine;

    #[test]
    fn attribution_blocks_round_trip_engine_json_and_undo_exactly() {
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
                    page_id.clone(),
                    json!({"at_pt": [56.0, 56.0], "size_pt": [288.0, 216.0],
                        "center": [0.0, 0.0], "scale_denominator": 25000.0})
                    .to_string(),
                )
                .unwrap(),
        )
        .unwrap();
        let frame_id = frame["node"]["id"].as_str().unwrap().to_string();
        let spec = json!({"at_pt": [56.0, 800.0],
            "font": {"family": "Helvetica", "size_pt": 7.0},
            "scope": {"type": "frame", "id": frame_id}, "prefix": "Sources: "});
        let record: Value = serde_json::from_str(
            &engine
                .page_attribution_add(page_id.clone(), spec.to_string())
                .unwrap(),
        )
        .unwrap();
        let art = record["node"]["id"].as_str().unwrap().to_string();
        let kind = &record["node"]["kind"];
        assert_eq!(kind["type"], "attribution");
        assert_eq!(kind["scope"], json!({"type": "frame", "id": frame_id}));
        assert_eq!(kind["credits"], json!([]), "no layers, no credits");
        let block: Value =
            serde_json::from_str(&engine.page_attribution_get(art.clone()).unwrap()).unwrap();
        assert_eq!(block["node"], record["node"]);
        assert_eq!(block["stale"], false);
        assert_eq!(block["layout"]["lines"][0]["text"], "Sources:");
        // Edit, then undo exactly.
        let before = engine.art_get(art.clone()).unwrap();
        assert!(
            engine
                .page_attribution_set(
                    art.clone(),
                    json!({"prefix": "Data: ", "scope": {"type": "page"}}).to_string()
                )
                .unwrap()
        );
        assert_ne!(engine.art_get(art.clone()).unwrap(), before);
        engine.undo().unwrap();
        assert_eq!(engine.art_get(art.clone()).unwrap(), before);
        // Applying current credits changes nothing.
        let applied: Value =
            serde_json::from_str(&engine.page_attribution_apply(art.clone()).unwrap()).unwrap();
        assert_eq!(
            applied,
            json!({"before": [], "after": [], "changed": false, "diagnostics": []})
        );
        assert_eq!(engine.art_get(art.clone()).unwrap(), before);
        // Bad values and malformed JSON are errors, not panics or changes.
        assert!(
            engine
                .page_attribution_set(art.clone(), json!({"separator": ""}).to_string())
                .is_err()
        );
        assert!(
            engine
                .page_attribution_set(art.clone(), "{".into())
                .is_err()
        );
        assert!(
            engine
                .page_attribution_set(art.clone(), json!({"credits": ["x"]}).to_string())
                .is_err(),
            "credits are regenerated, never set"
        );
        assert!(
            engine
                .page_attribution_add(page_id, json!({"zoom": 2}).to_string())
                .is_err()
        );
        assert!(engine.page_attribution_get(frame_id).is_err());
        assert_eq!(engine.art_get(art).unwrap(), before);
    }
}
