//! Map frames on pages through the FFI (#844), as JSON text: each string is
//! the `carto_session` type serialized exactly (`schemas/art.schema.json`),
//! as `carto art add frame --json` and `carto art get --json` print it.

use carto_session::{FramePatch, FrameSpec, SessionError};

use crate::{Engine, EngineError};

fn failed(e: serde_json::Error) -> EngineError {
    EngineError::from(SessionError::from(e))
}

#[uniffi::export]
impl Engine {
    /// Put a map frame from a `FrameSpec` JSON object on a page, as one
    /// undo step; its `ArtRecord` as JSON. `{}` takes the defaults (#847):
    /// the page's margin box, the map view's centre and a round scale that
    /// fits the view. The map view is unchanged; `rotation_deg` turns the
    /// map in the box (#895).
    pub fn art_add_frame(&self, page_id: String, spec_json: String) -> Result<String, EngineError> {
        let spec: FrameSpec = serde_json::from_str(&spec_json).map_err(failed)?;
        let record = self.with(|s| s.add_frame(&page_id, spec))?;
        serde_json::to_string(&record).map_err(failed)
    }

    /// One map frame's `FrameRecord` as JSON: its record, frame CRS (its
    /// own or the project's), the extent its map shows, the CRS units per
    /// point, its scale policy (`fixed` or `fit_extent`) with the resolved
    /// `center` and `scale_denominator`, the `fit_extent` (#850) and the
    /// `rotation_deg` as stored (#895).
    pub fn art_frame_get(&self, art_id: String) -> Result<String, EngineError> {
        let frame = self.with(|s| s.frame_get(&art_id))?;
        serde_json::to_string(&frame).map_err(failed)
    }

    /// Change a frame's view from a `FramePatch` JSON object (`center`,
    /// `scale_denominator`, `rotation_deg`, `clip`, and #850's `crs` and
    /// `fit_extent`, `null` clearing either), as one undo step; `false`
    /// when nothing changes. Refused for a locked node, a node that is not
    /// a frame, and an unknown CRS or degenerate extent, with nothing
    /// changed.
    pub fn art_frame_set(&self, art_id: String, patch_json: String) -> Result<bool, EngineError> {
        let patch: FramePatch = serde_json::from_str(&patch_json).map_err(failed)?;
        self.with(|s| s.set_frame(&art_id, patch))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use crate::Engine;

    #[test]
    fn frames_round_trip_engine_json_and_undo_exactly() {
        let engine = Engine::new();
        let page: Value = serde_json::from_str(
            &engine
                .page_add(json!({"size_pt": [595.0, 842.0]}).to_string())
                .unwrap(),
        )
        .unwrap();
        let page_id = page["id"].as_str().unwrap().to_string();
        let spec = json!({"at_pt": [56.0, 56.0], "size_pt": [288.0, 216.0],
            "center": [652049.037, 5207105.327], "scale_denominator": 25000.0,
            "stroke": "#000"});
        let record: Value = serde_json::from_str(
            &engine
                .art_add_frame(page_id.clone(), spec.to_string())
                .unwrap(),
        )
        .unwrap();
        let art = record["node"]["id"].as_str().unwrap().to_string();
        assert_eq!(record["node"]["kind"]["type"], "frame");
        let frame: Value =
            serde_json::from_str(&engine.art_frame_get(art.clone()).unwrap()).unwrap();
        assert_eq!(frame["node"], record["node"]);
        assert!(frame["extent"].is_array());
        let before = engine.art_get(art.clone()).unwrap();
        assert!(
            engine
                .art_frame_set(art.clone(), json!({"scale_denominator": 50000}).to_string())
                .unwrap()
        );
        assert_ne!(engine.art_get(art.clone()).unwrap(), before);
        engine.undo().unwrap();
        assert_eq!(engine.art_get(art.clone()).unwrap(), before);
        // #895: a turn is one undo step, read back as stored.
        assert!(
            engine
                .art_frame_set(art.clone(), json!({"rotation_deg": 390}).to_string())
                .unwrap()
        );
        let turned: Value =
            serde_json::from_str(&engine.art_frame_get(art.clone()).unwrap()).unwrap();
        assert_eq!(turned["rotation_deg"], 390.0);
        engine.undo().unwrap();
        assert_eq!(engine.art_get(art.clone()).unwrap(), before);
        // Bad values and malformed JSON are errors, not panics or changes.
        assert!(engine.art_frame_set(art.clone(), "{".into()).is_err());
        assert!(
            engine
                .art_frame_set(art.clone(), json!({"zoom": 2}).to_string())
                .is_err()
        );
        assert!(
            engine
                .art_add_frame(page_id.clone(), json!({"zoom": 2}).to_string())
                .is_err()
        );
        assert_eq!(engine.art_get(art).unwrap(), before);
        // An empty spec takes the defaults (#847) and leaves the view.
        let view = engine.view_extent();
        let defaulted: Value = serde_json::from_str(
            &engine
                .art_add_frame(page_id, json!({}).to_string())
                .unwrap(),
        )
        .unwrap();
        assert_eq!(defaulted["node"]["kind"]["type"], "frame");
        assert_eq!(engine.view_extent(), view);
    }
}
