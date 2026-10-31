//! Clipping groups of page artwork through the FFI (#879), as JSON text:
//! clip a group by one of its children and release the clip, each one
//! undo step. Each string is the group's `carto_session::ArtRecord`
//! serialized exactly (`schemas/art.schema.json`), as
//! `carto art clip make|release --json` prints it and the `art.clip.add`
//! and `art.clip.remove` rows return it.

use carto_session::SessionError;

use crate::{Engine, EngineError};

fn failed(e: serde_json::Error) -> EngineError {
    EngineError::from(SessionError::from(e))
}

#[uniffi::export]
impl Engine {
    /// Clip group `art_id` by its child `by` (a rectangle or path directly
    /// in it; the topmost child when `None`), as one undo step; the group's
    /// `ArtRecord` JSON. No step when it is already clipped by that child.
    pub fn art_clip_make(&self, art_id: String, by: Option<String>) -> Result<String, EngineError> {
        let record = self.with(|s| s.art_clip_make(&art_id, by.as_deref()))?;
        serde_json::to_string(&record).map_err(failed)
    }

    /// Release group `art_id`'s clip, as one undo step: every child draws
    /// again. The group's `ArtRecord` JSON; no step when it has no clip.
    pub fn art_clip_release(&self, art_id: String) -> Result<String, EngineError> {
        let record = self.with(|s| s.art_clip_release(&art_id))?;
        serde_json::to_string(&record).map_err(failed)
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
    fn clip_make_and_release_round_trip_engine_json_and_undo() {
        let engine = Engine::new();
        let page = parse(
            engine
                .page_add(json!({"size_pt": [595.0, 842.0]}).to_string())
                .unwrap(),
        );
        let page_id = page["id"].as_str().unwrap().to_string();
        let rect = parse(
            engine
                .art_add_rect(
                    page_id.clone(),
                    json!({"at_pt": [100.0, 100.0], "size_pt": [120.0, 80.0], "fill": "#c33"})
                        .to_string(),
                )
                .unwrap(),
        );
        let ellipse = parse(
            engine
                .art_add_path(
                    page_id.clone(),
                    json!({
                        "name": "Ellipse",
                        "svg_d": "M 100 30 C 100 46.57 77.61 60 50 60 C 22.39 60 0 46.57 0 30 \
                                  C 0 13.43 22.39 0 50 0 C 77.61 0 100 13.43 100 30 Z",
                        "at_pt": [110.0, 110.0]
                    })
                    .to_string(),
                )
                .unwrap(),
        );
        let (r, e) = (
            rect["node"]["id"].as_str().unwrap().to_string(),
            ellipse["node"]["id"].as_str().unwrap().to_string(),
        );
        let group = parse(engine.art_group(vec![r, e.clone()], None).unwrap());
        let gid = group["node"]["id"].as_str().unwrap().to_string();
        let flat: Value = parse(engine.project_json().unwrap());
        let clipped = parse(engine.art_clip_make(gid.clone(), None).unwrap());
        assert_eq!(clipped["node"]["kind"]["clip"], json!(e));
        assert_eq!(clipped["bounds_pt"], json!([110.0, 110.0, 210.0, 170.0]));
        // Outside the ellipse, on the rectangle: nothing is hit.
        let hits = parse(engine.art_hit(page_id.clone(), 102.0, 102.0, 0.0).unwrap());
        assert_eq!(hits["hits"], json!([]));
        engine.undo().unwrap();
        let undone: Value = parse(engine.project_json().unwrap());
        assert_eq!(undone["pages"], flat["pages"]);
        engine.redo().unwrap();
        let released = parse(engine.art_clip_release(gid.clone()).unwrap());
        assert!(released["node"]["kind"].get("clip").is_none());
        let after: Value = parse(engine.project_json().unwrap());
        assert_eq!(after["pages"], flat["pages"]);
        // Malformed input is an error, not a panic.
        assert!(engine.art_clip_make(gid.clone(), Some(gid)).is_err());
        assert!(engine.art_clip_release("nope".into()).is_err());
    }
}
