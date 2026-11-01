//! Paragraph and character styles through the FFI (#867), as JSON text:
//! each string is the `carto_session` type serialized exactly
//! (`schemas/art.schema.json`'s `TextStyleRecord`, `TextStyleSpec`,
//! `TextStyleUpdate` and `TextStyleProps`), as `carto art text-style
//! --json` prints it. A style is named by its id or its name; a range is a
//! JSON `[start, end]` of bytes of the content on character boundaries.
//! The typography inspector (#870) reads and edits styles through these.

use carto_core::art::TextProp;
use carto_session::{
    SessionError, TextStyleProps, TextStyleSpec, TextStyleUpdate, ValidationProblem,
};

use crate::{Engine, EngineError};

fn failed(e: serde_json::Error) -> EngineError {
    EngineError::from(SessionError::from(e))
}

/// A `[start, end]` range from JSON, when given.
fn range(range_json: Option<String>) -> Result<Option<[usize; 2]>, EngineError> {
    range_json
        .map(|r| serde_json::from_str::<[usize; 2]>(&r).map_err(failed))
        .transpose()
}

#[uniffi::export]
impl Engine {
    /// The document's text styles as a JSON array of `TextStyleRecord`, in
    /// order.
    pub fn text_style_list(&self) -> String {
        self.with_infallible(|s| serde_json::to_string(&s.text_style_list()))
            .unwrap_or_else(|_| "[]".into())
    }

    /// Add a text style from a `TextStyleSpec` JSON object, as one undo
    /// step; its new `TextStyleRecord` as JSON.
    pub fn text_style_add(&self, spec_json: String) -> Result<String, EngineError> {
        let spec: TextStyleSpec = serde_json::from_str(&spec_json).map_err(failed)?;
        let record = self.with(|s| s.text_style_add(spec))?;
        serde_json::to_string(&record).map_err(failed)
    }

    /// Edit a text style from a `TextStyleUpdate` JSON object (a property
    /// given as `null` is no longer set), as one undo step that restyles
    /// every text using it, but for their overrides; `false` when nothing
    /// changes.
    pub fn text_style_set(
        &self,
        style_id: String,
        update_json: String,
    ) -> Result<bool, EngineError> {
        let update: TextStyleUpdate = serde_json::from_str(&update_json).map_err(failed)?;
        self.with(|s| s.text_style_set(&style_id, update))
    }

    /// Remove a text style, as one undo step; texts using it keep their
    /// values and are unlinked.
    pub fn text_style_remove(&self, style_id: String) -> Result<(), EngineError> {
        self.with(|s| s.text_style_remove(&style_id))
    }

    /// Apply style `style_id` (an id or name; `None` unlinks) to a text, or
    /// a character style to `range_json`, as one undo step; `false` when
    /// unchanged.
    pub fn art_text_apply_style(
        &self,
        art_id: String,
        style_id: Option<String>,
        range_json: Option<String>,
    ) -> Result<bool, EngineError> {
        let range = range(range_json)?;
        self.with(|s| s.text_apply_style(&art_id, style_id.as_deref(), range))
    }

    /// Set the values of a `TextStyleProps` JSON object on `range_json` of a
    /// text (character values) or, without a range, on the whole text, as
    /// one undo step; `false` when unchanged.
    pub fn art_text_set_range(
        &self,
        art_id: String,
        range_json: Option<String>,
        props_json: String,
    ) -> Result<bool, EngineError> {
        let range = range(range_json)?;
        let props: TextStyleProps = serde_json::from_str(&props_json).map_err(failed)?;
        self.with(|s| s.text_set_range(&art_id, range, props))
    }

    /// Reset the override of `property` (`size_pt`, `leading_pt`, …) on a
    /// text, or on its runs in `range_json`, as one undo step; `false` when
    /// it was not overridden.
    pub fn art_text_reset_override(
        &self,
        art_id: String,
        property: String,
        range_json: Option<String>,
    ) -> Result<bool, EngineError> {
        let range = range(range_json)?;
        // An unknown property is the caller's problem, at `/property`.
        let prop: TextProp = property.parse().map_err(|message: String| {
            EngineError::from(SessionError::Validation(vec![ValidationProblem {
                path: "/property".into(),
                code: "enum".into(),
                message,
            }]))
        })?;
        self.with(|s| s.text_reset_override(&art_id, prop, range))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use crate::Engine;

    #[test]
    fn a_style_edit_through_engine_json_restyles_its_text_and_undoes() {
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
                    page_id,
                    json!({"at_pt": [72.0, 72.0], "content": "Larkspur Range",
                        "font": {"family": "Georgia", "size_pt": 24.0}})
                    .to_string(),
                )
                .unwrap(),
        )
        .unwrap();
        let art = record["node"]["id"].as_str().unwrap().to_string();
        let style: Value = serde_json::from_str(
            &engine
                .text_style_add(json!({"name": "Heading", "size_pt": 36.0}).to_string())
                .unwrap(),
        )
        .unwrap();
        assert_eq!(style["style"]["size_pt"], 36.0);
        assert!(
            engine
                .art_text_apply_style(art.clone(), Some("Heading".into()), None)
                .unwrap()
        );
        assert!(
            engine
                .text_style_set("Heading".into(), json!({"size_pt": 60.0}).to_string())
                .unwrap()
        );
        let size = |engine: &Engine| -> f64 {
            let text: Value =
                serde_json::from_str(&engine.art_text_get(art.clone()).unwrap()).unwrap();
            text["node"]["kind"]["font"]["size_pt"].as_f64().unwrap()
        };
        assert_eq!(size(&engine), 60.0);
        assert!(
            engine
                .art_text_set_range(
                    art.clone(),
                    Some("[0, 8]".into()),
                    json!({"italic": true}).to_string()
                )
                .unwrap()
        );
        // A range across nothing valid is refused.
        assert!(
            engine
                .art_text_set_range(
                    art.clone(),
                    Some("[0, 99]".into()),
                    json!({"italic": true}).to_string()
                )
                .is_err()
        );
        assert!(
            !engine
                .art_text_reset_override(art.clone(), "size_pt".into(), None)
                .unwrap()
        );
        let list: Value = serde_json::from_str(&engine.text_style_list()).unwrap();
        assert_eq!(list[0]["text_count"], 1);
        engine.text_style_remove("Heading".into()).unwrap();
        assert_eq!(size(&engine), 60.0, "kept its value");
        engine.undo().unwrap();
        let list: Value = serde_json::from_str(&engine.text_style_list()).unwrap();
        assert_eq!(list.as_array().unwrap().len(), 1);
    }
}
