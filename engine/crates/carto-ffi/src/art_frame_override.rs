//! Frame overrides and the locator frame through the FFI (#859), as JSON
//! text: each string is the `carto_session` type serialized exactly
//! (`schemas/art.schema.json`), as `carto art override --json` prints it.

use carto_core::art::FrameLayerOverride;
use carto_session::SessionError;

use crate::{Engine, EngineError};

fn failed(e: serde_json::Error) -> EngineError {
    EngineError::from(SessionError::from(e))
}

#[uniffi::export]
impl Engine {
    /// How each layer shows in the map frame `art_id`: its
    /// `FrameOverrides` as JSON (one row per layer in tree order, with the
    /// frame's override of it, and the overrides whose layer is gone).
    pub fn art_frame_overrides(&self, art_id: String) -> Result<String, EngineError> {
        let list = self.with(|s| s.frame_overrides(&art_id))?;
        serde_json::to_string(&list).map_err(failed)
    }

    /// Change the frame `art_id`'s override of layer `layer_id` from a
    /// `FrameLayerOverride` JSON object (`{"visible": false}`,
    /// `{"labels": false}`; absent fields are kept, and a field equal to
    /// what the frame shows without it is dropped), as one undo step;
    /// `null` clears it. `false` when nothing changes. Refused for a locked
    /// frame, a node that is not a frame and a layer not in the project.
    pub fn art_frame_override_set(
        &self,
        art_id: String,
        layer_id: String,
        override_json: String,
    ) -> Result<bool, EngineError> {
        let next: Option<FrameLayerOverride> =
            serde_json::from_str(&override_json).map_err(failed)?;
        self.with(|s| s.set_frame_override(&art_id, &layer_id, next))
    }

    /// Add a locator frame for the page's map frame `main_art_id` (the
    /// page's first frame when `None`) as one undo step named "Add Locator
    /// Frame"; its `ArtRecord` as JSON. Refused when the page has no frame.
    pub fn art_add_locator_frame(
        &self,
        page_id: String,
        main_art_id: Option<String>,
    ) -> Result<String, EngineError> {
        let record = self.with(|s| s.add_locator_frame(&page_id, main_art_id.as_deref()))?;
        serde_json::to_string(&record).map_err(failed)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use crate::Engine;

    #[test]
    fn overrides_and_locators_round_trip_engine_json_and_undo_exactly() {
        let engine = Engine::new();
        let page: Value = serde_json::from_str(
            &engine
                .page_add(json!({"size_pt": [595.0, 842.0]}).to_string())
                .unwrap(),
        )
        .unwrap();
        let page_id = page["id"].as_str().unwrap().to_string();
        // No frame yet: the locator is refused, naming Add Map Frame.
        let e = engine
            .art_add_locator_frame(page_id.clone(), None)
            .unwrap_err();
        assert!(e.to_string().contains("Add Map Frame"), "{e}");
        let main: Value = serde_json::from_str(
            &engine
                .art_add_frame(
                    page_id.clone(),
                    json!({"center": [0, 0], "scale_denominator": 1e6}).to_string(),
                )
                .unwrap(),
        )
        .unwrap();
        let main_id = main["node"]["id"].as_str().unwrap().to_string();
        let list: Value =
            serde_json::from_str(&engine.art_frame_overrides(main_id.clone()).unwrap()).unwrap();
        assert_eq!(list["layers"], json!([]));
        assert_eq!(list["name"], main["node"]["name"]);

        let view = engine.view_extent();
        let locator: Value = serde_json::from_str(
            &engine
                .art_add_locator_frame(page_id.clone(), Some(main_id.clone()))
                .unwrap(),
        )
        .unwrap();
        assert_eq!(locator["node"]["name"], "Locator");
        assert_eq!(locator["node"]["kind"]["view"]["scale_denominator"], 1e7);
        assert_eq!(engine.view_extent(), view);
        engine.undo().unwrap();
        let items: Value = serde_json::from_str(&engine.art_list(None).unwrap()).unwrap();
        assert_eq!(items.as_array().unwrap().len(), 1, "one undo removes it");

        // An unknown layer, malformed JSON and an unknown field are errors.
        let missing = "00000000-0000-0000-0000-000000000000".to_string();
        assert!(
            engine
                .art_frame_override_set(
                    main_id.clone(),
                    missing.clone(),
                    r#"{"visible":false}"#.into()
                )
                .is_err()
        );
        assert!(
            engine
                .art_frame_override_set(main_id.clone(), missing.clone(), "{".into())
                .is_err()
        );
        assert!(
            engine
                .art_frame_override_set(main_id, missing, r#"{"hidden":true}"#.into())
                .is_err()
        );
    }
}
