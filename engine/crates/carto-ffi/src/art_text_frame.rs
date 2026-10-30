//! Area and path text through the FFI (#851), as JSON text: each string is
//! the `carto_session` type serialized exactly (`schemas/art.schema.json`),
//! as `carto art set --box/--on-path` and `carto art get --layout --json`
//! take and print it.

use carto_session::{SessionError, TextFrame};

use crate::{Engine, EngineError};

fn failed(e: serde_json::Error) -> EngineError {
    EngineError::from(SessionError::from(e))
}

#[uniffi::export]
impl Engine {
    /// Set a text's frame from a `TextFrame` JSON object (`{"type":
    /// "point"}`, `{"type": "area", "w", "h", "inset"?, "valign"?}` or
    /// `{"type": "on_path", "path", "offset"?}`), as one undo step; `false`
    /// when unchanged. Refused for a locked node, a node that is not text
    /// and a path that is not a path on the text's page.
    pub fn art_text_set_frame(
        &self,
        art_id: String,
        frame_json: String,
    ) -> Result<bool, EngineError> {
        let frame: TextFrame = serde_json::from_str(&frame_json).map_err(failed)?;
        self.with(|s| s.set_text_frame(&art_id, frame))
    }

    /// One text's `TextLayout` as JSON: its frame type, whether it is
    /// overset, the lines drawn and how many lines and glyphs there are and
    /// are drawn.
    pub fn art_text_layout_get(&self, art_id: String) -> Result<String, EngineError> {
        let layout = self.with(|s| s.text_layout(&art_id))?;
        serde_json::to_string(&layout).map_err(failed)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use crate::Engine;

    #[test]
    fn an_overset_box_grows_clear_through_engine_json_and_undoes_exactly() {
        let engine = Engine::new();
        let page: Value = serde_json::from_str(
            &engine
                .page_add(json!({"size_pt": [595.0, 842.0]}).to_string())
                .unwrap(),
        )
        .unwrap();
        let page_id = page["id"].as_str().unwrap().to_string();
        let content = "One two three four five six seven eight nine ten eleven twelve";
        let record: Value = serde_json::from_str(
            &engine
                .art_add_text(
                    page_id.clone(),
                    json!({"at_pt": [72.0, 72.0], "content": content,
                        "font": {"family": "Helvetica", "size_pt": 12.0},
                        "frame": {"type": "area", "w": 80.0, "h": 20.0}})
                    .to_string(),
                )
                .unwrap(),
        )
        .unwrap();
        let art = record["node"]["id"].as_str().unwrap().to_string();
        let layout: Value =
            serde_json::from_str(&engine.art_text_layout_get(art.clone()).unwrap()).unwrap();
        assert_eq!(layout["frame"], "area");
        assert_eq!(layout["overset"], true, "{layout}");
        assert!(layout["line_count"].as_u64().unwrap() > 1);
        let before = engine.art_get(art.clone()).unwrap();
        assert!(
            engine
                .art_text_set_frame(
                    art.clone(),
                    json!({"type": "area", "w": 400.0, "h": 200.0}).to_string()
                )
                .unwrap()
        );
        let layout: Value =
            serde_json::from_str(&engine.art_text_layout_get(art.clone()).unwrap()).unwrap();
        assert_eq!(layout["overset"], false, "{layout}");
        engine.undo().unwrap();
        assert_eq!(engine.art_get(art.clone()).unwrap(), before);
        // Bad frames and malformed JSON are errors, not panics or changes.
        let missing = json!({"type": "on_path", "path": "00000000-0000-0000-0000-000000000000"});
        assert!(
            engine
                .art_text_set_frame(art.clone(), missing.to_string())
                .is_err()
        );
        assert!(
            engine
                .art_text_set_frame(
                    art.clone(),
                    json!({"type": "area", "w": 0, "h": 9}).to_string()
                )
                .is_err()
        );
        assert!(engine.art_text_set_frame(art.clone(), "{".into()).is_err());
        assert!(
            engine
                .art_text_set_frame(art.clone(), "\"area\"".into())
                .is_err()
        );
        assert_eq!(engine.art_get(art).unwrap(), before);
    }
}
