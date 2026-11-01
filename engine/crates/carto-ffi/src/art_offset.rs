//! Offset path and outline stroke through the FFI (#889), as JSON text:
//! preview, apply and cancel. Each string is the `carto_session` type
//! serialized exactly (`schemas/art.schema.json`'s `ArtPathPreview`, or an
//! array of `ArtRecord`s), as `carto art offset` and `carto art
//! outline-stroke --json` print them and the `art.offset.*`,
//! `art.outline_stroke.*` rows return them. A preview is computed off the
//! engine's lock: it is captured, run without the session, and kept only
//! when the document has not moved meanwhile (`stale_revision`).

use carto_core::art::offset::{DEFAULT_MITER_LIMIT, OffsetOptions, parse_join};
use carto_core::display_list::LineJoin;
use carto_session::{PathEditWork, SessionError, ValidationProblem};

use crate::{Engine, EngineError};

fn failed(e: serde_json::Error) -> EngineError {
    EngineError::from(SessionError::from(e))
}

/// The offset `distance_pt`, `join` (`miter`, `round` or `bevel`; miter
/// when absent) and `miter_limit` (4 when absent) ask for.
fn options(
    distance_pt: f64,
    join: Option<String>,
    miter_limit: Option<f64>,
) -> Result<OffsetOptions, EngineError> {
    let join = match join {
        Some(name) => parse_join(&name).map_err(|message| {
            EngineError::from(SessionError::Validation(vec![ValidationProblem {
                path: "/join".into(),
                code: "format".into(),
                message,
            }]))
        })?,
        None => LineJoin::Miter,
    };
    Ok(OffsetOptions {
        distance_pt,
        join,
        miter_limit: miter_limit.unwrap_or(DEFAULT_MITER_LIMIT),
    })
}

impl Engine {
    /// Run captured `work` without holding the engine's lock, then keep it
    /// as a preview: its `ArtPathPreview` JSON.
    fn finish_path_preview(&self, work: PathEditWork) -> Result<String, EngineError> {
        let done = work.run()?;
        let preview = self.with(|s| s.art_path_preview_finish(done))?;
        serde_json::to_string(&preview).map_err(failed)
    }
}

#[uniffi::export]
impl Engine {
    /// Preview offsetting `art_id` (a rectangle or a closed path) by
    /// `distance_pt` (outward when positive) with `join` and `miter_limit`,
    /// changing nothing: the `ArtPathPreview` JSON, whose `preview_id`
    /// `art_offset_apply` commits.
    pub fn art_offset_preview(
        &self,
        art_id: String,
        distance_pt: f64,
        join: Option<String>,
        miter_limit: Option<f64>,
    ) -> Result<String, EngineError> {
        let options = options(distance_pt, join, miter_limit)?;
        let work = self.with(|s| s.art_offset_prepare(&art_id, options))?;
        self.finish_path_preview(work)
    }

    /// Offset `art_id` as one undo step: exactly preview `preview_id`
    /// (refused as `stale_revision` once the document moved), or computed
    /// now. The path's `ArtRecord` in a JSON array.
    pub fn art_offset_apply(
        &self,
        art_id: String,
        distance_pt: f64,
        join: Option<String>,
        miter_limit: Option<f64>,
        preview_id: Option<String>,
    ) -> Result<String, EngineError> {
        let options = options(distance_pt, join, miter_limit)?;
        let records = self.with(|s| s.art_offset_apply(&art_id, options, preview_id.as_deref()))?;
        serde_json::to_string(&records).map_err(failed)
    }

    /// Preview outlining stroke slot `slot_id` of `art_id`, changing
    /// nothing: the `ArtPathPreview` JSON.
    pub fn art_outline_stroke_preview(
        &self,
        art_id: String,
        slot_id: String,
    ) -> Result<String, EngineError> {
        let work = self.with(|s| s.art_outline_stroke_prepare(&art_id, &slot_id))?;
        self.finish_path_preview(work)
    }

    /// Outline stroke slot `slot_id` of `art_id` as one undo step: exactly
    /// preview `preview_id`, or computed now. The `ArtRecord`s of the nodes
    /// in its place as a JSON array, bottom first (the outline last).
    pub fn art_outline_stroke_apply(
        &self,
        art_id: String,
        slot_id: String,
        preview_id: Option<String>,
    ) -> Result<String, EngineError> {
        let records =
            self.with(|s| s.art_outline_stroke_apply(&art_id, &slot_id, preview_id.as_deref()))?;
        serde_json::to_string(&records).map_err(failed)
    }

    /// Drop preview `preview_id`; `false` when there is none.
    pub fn art_path_preview_cancel(&self, preview_id: String) -> Result<bool, EngineError> {
        self.with(|s| Ok(s.art_path_preview_cancel(&preview_id)))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use crate::Engine;

    fn parse(s: String) -> Value {
        serde_json::from_str(&s).unwrap()
    }

    #[test]
    fn offsets_and_outlines_round_trip_engine_json_and_undo() {
        let engine = Engine::new();
        let page = parse(
            engine
                .page_add(json!({"size_pt": [595.0, 842.0]}).to_string())
                .unwrap(),
        );
        let page_id = page["id"].as_str().unwrap().to_string();
        let added = parse(
            engine
                .art_add_path(
                    page_id,
                    json!({
                        "svg_d": "M50 100 L150 100 L150 200 L50 200 Z",
                        "fill": "#c33",
                        "stroke": "#000",
                        "stroke_width_pt": 4.0
                    })
                    .to_string(),
                )
                .unwrap(),
        );
        let id = added["node"]["id"].as_str().unwrap().to_string();
        let before: Value = parse(engine.project_json().unwrap());

        let preview = parse(
            engine
                .art_offset_preview(id.clone(), 10.0, Some("round".into()), None)
                .unwrap(),
        );
        assert_eq!(preview["operation"], "offset");
        let preview_id = preview["preview_id"].as_str().unwrap().to_string();
        assert_eq!(
            parse(engine.project_json().unwrap())["pages"],
            before["pages"]
        );
        let records = parse(
            engine
                .art_offset_apply(
                    id.clone(),
                    10.0,
                    Some("round".into()),
                    None,
                    Some(preview_id),
                )
                .unwrap(),
        );
        assert_eq!(records[0]["node"], preview["nodes"][0]);
        assert_eq!(records[0]["node"]["kind"]["fill_rule"], "evenodd");
        engine.undo().unwrap();
        assert_eq!(
            parse(engine.project_json().unwrap())["pages"],
            before["pages"]
        );

        let stroke = "00000000-0000-4000-8000-000000000002".to_string();
        let preview = parse(
            engine
                .art_outline_stroke_preview(id.clone(), stroke.clone())
                .unwrap(),
        );
        let preview_id = preview["preview_id"].as_str().unwrap().to_string();
        assert!(engine.art_path_preview_cancel(preview_id.clone()).unwrap());
        assert!(!engine.art_path_preview_cancel(preview_id).unwrap());
        let records = parse(
            engine
                .art_outline_stroke_apply(id.clone(), stroke, None)
                .unwrap(),
        );
        assert_eq!(
            records.as_array().unwrap().len(),
            2,
            "the square and its outline"
        );
        engine.undo().unwrap();
        assert_eq!(
            parse(engine.project_json().unwrap())["pages"],
            before["pages"]
        );
        // Malformed input is an error, not a panic.
        assert!(
            engine
                .art_offset_apply(id.clone(), 1.0, Some("mitre".into()), None, None)
                .is_err()
        );
        assert!(
            engine
                .art_offset_preview(id.clone(), 0.0, None, None)
                .is_err()
        );
        assert!(
            engine
                .art_outline_stroke_preview(id, "nope".into())
                .is_err()
        );
        assert!(
            engine
                .art_offset_preview("nope".into(), 1.0, None, None)
                .is_err()
        );
    }
}
