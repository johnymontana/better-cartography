//! Fonts through the FFI (#862), as JSON text: the font report, replacing
//! a family and outlining text. Each string is the `carto_session` type
//! serialized exactly (`schemas/art.schema.json`), as `carto fonts report
//! --json`, `carto fonts replace --json` and `carto art outline --json`
//! print it.

use carto_session::{FontReplaceSpec, SessionError};

use crate::{Engine, EngineError};

fn failed(e: serde_json::Error) -> EngineError {
    EngineError::from(SessionError::from(e))
}

#[uniffi::export]
impl Engine {
    /// The document's `FontReport` as JSON: one entry per requested font
    /// of its drawn text, worst first, with its status (`substituted`,
    /// `missing_glyphs`, `fallback` or `ok`), the faces it is set in and
    /// the text nodes using it.
    pub fn fonts_report(&self) -> Result<String, EngineError> {
        let report = self.with(|s| Ok::<_, SessionError>(s.font_report()))?;
        serde_json::to_string(&report).map_err(failed)
    }

    /// Replace a font family from a `FontReplaceSpec` JSON object
    /// (`{"from_family", "to_family", "page_id"?, "preview"?}`): every
    /// unlocked text in the family, as one undo step, or with `preview`
    /// nothing. The `FontReplacement` as JSON.
    pub fn art_text_replace_font(&self, spec_json: String) -> Result<String, EngineError> {
        let spec: FontReplaceSpec = serde_json::from_str(&spec_json).map_err(failed)?;
        let done = self.with(|s| s.replace_font(&spec))?;
        serde_json::to_string(&done).map_err(failed)
    }

    /// Outline texts: each becomes one compound path of its glyphs directly
    /// above it and is hidden, all as one undo step. The `TextOutlines` as
    /// JSON.
    pub fn art_text_outline(&self, art_ids: Vec<String>) -> Result<String, EngineError> {
        let ids: Vec<&str> = art_ids.iter().map(String::as_str).collect();
        let done = self.with(|s| s.outline_text(&ids))?;
        serde_json::to_string(&done).map_err(failed)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use crate::Engine;

    #[test]
    fn the_report_replacement_and_outline_go_through_engine_json_and_undo() {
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
                .art_add_text(
                    page_id.clone(),
                    json!({"at_pt": [72.0, 72.0], "content": "Larkspur Range",
                        "font": {"family": "Aventa Next", "size_pt": 36.0}})
                    .to_string(),
                )
                .unwrap(),
        )
        .unwrap();
        let art = record["node"]["id"].as_str().unwrap().to_string();
        let report: Value = serde_json::from_str(&engine.fonts_report().unwrap()).unwrap();
        assert_eq!(report["fonts"][0]["requested"]["family"], "Aventa Next");
        assert_eq!(report["fonts"][0]["status"], "substituted");
        assert_eq!(report["fonts"][0]["objects"][0], art.as_str());

        let before = engine.art_get(art.clone()).unwrap();
        let spec = json!({"from_family": "Aventa Next", "to_family": "Helvetica",
            "preview": true});
        let preview: Value =
            serde_json::from_str(&engine.art_text_replace_font(spec.to_string()).unwrap()).unwrap();
        assert_eq!(preview["committed"], false);
        assert_eq!(preview["texts"][0]["art_id"], art.as_str());
        assert_eq!(engine.art_get(art.clone()).unwrap(), before);
        let mut apply = spec.clone();
        apply["preview"] = json!(false);
        let done: Value =
            serde_json::from_str(&engine.art_text_replace_font(apply.to_string()).unwrap())
                .unwrap();
        assert_eq!(done["committed"], true);
        engine.undo().unwrap();
        assert_eq!(engine.art_get(art.clone()).unwrap(), before);

        let outlined: Value =
            serde_json::from_str(&engine.art_text_outline(vec![art.clone()]).unwrap()).unwrap();
        assert_eq!(outlined["outlined"][0]["text_id"], art.as_str());
        let text: Value = serde_json::from_str(&engine.art_get(art.clone()).unwrap()).unwrap();
        assert_eq!(text["node"]["visible"], false);
        engine.undo().unwrap();
        assert_eq!(engine.art_get(art.clone()).unwrap(), before);
        // Bad JSON and bad ids are errors, not panics or changes.
        assert!(engine.art_text_replace_font("{".into()).is_err());
        assert!(
            engine
                .art_text_replace_font(json!({"from_family": "X"}).to_string())
                .is_err()
        );
        assert!(engine.art_text_outline(vec![page_id]).is_err());
        assert_eq!(engine.art_get(art).unwrap(), before);
    }
}
