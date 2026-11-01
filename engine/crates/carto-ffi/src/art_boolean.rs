//! Compound paths and path booleans through the FFI (#873), as JSON text:
//! unite, subtract, intersect or exclude paths and rectangles, combine them
//! into a compound path and release one, each one undo step. Each string is
//! the `carto_session` type serialized exactly (`schemas/art.schema.json`'s
//! `ArtRecord`, or an array of them), as `carto art boolean` and `carto art
//! compound make|release --json` print it and the `art.boolean.apply`,
//! `art.compound.group` and `art.compound.ungroup` rows return it.

use carto_core::art::FillRule;
use carto_core::art::boolean::BooleanOp;
use carto_session::{SessionError, ValidationProblem};

use crate::{Engine, EngineError};

fn failed(e: serde_json::Error) -> EngineError {
    EngineError::from(SessionError::from(e))
}

/// `value` parsed, or a validation error at `/<name>`.
fn parsed<T: std::str::FromStr<Err = String>>(name: &str, value: &str) -> Result<T, EngineError> {
    value.parse().map_err(|message| {
        EngineError::from(SessionError::Validation(vec![ValidationProblem {
            path: format!("/{name}"),
            code: "format".into(),
            message,
        }]))
    })
}

#[uniffi::export]
impl Engine {
    /// `op` (`union`, `subtract`, `intersect` or `exclude`) over the paths
    /// and rectangles `art_ids`, which share one parent, as one undo step:
    /// they are replaced by one `evenodd` path that keeps the topmost one's
    /// id, name, appearance and transform at its place. The path's
    /// `ArtRecord` JSON.
    pub fn art_boolean(&self, op: String, art_ids: Vec<String>) -> Result<String, EngineError> {
        let op: BooleanOp = parsed("op", &op)?;
        let record = self.with(|s| s.art_boolean(op, &art_ids))?;
        serde_json::to_string(&record).map_err(failed)
    }

    /// Combine the paths and rectangles `art_ids` into one compound path
    /// under `fill_rule` (`nonzero` or `evenodd`), as one undo step; the
    /// compound's `ArtRecord` JSON.
    pub fn art_compound_make(
        &self,
        art_ids: Vec<String>,
        fill_rule: String,
    ) -> Result<String, EngineError> {
        let rule: FillRule = parsed("fill_rule", &fill_rule)?;
        let record = self.with(|s| s.art_compound_make(&art_ids, rule))?;
        serde_json::to_string(&record).map_err(failed)
    }

    /// Release compound path `art_id` into one path per subpath, as one
    /// undo step; their `ArtRecord`s as a JSON array, bottom first.
    pub fn art_compound_release(&self, art_id: String) -> Result<String, EngineError> {
        let records = self.with(|s| s.art_compound_release(&art_id))?;
        serde_json::to_string(&records).map_err(failed)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use crate::Engine;

    fn parse(s: String) -> Value {
        serde_json::from_str(&s).unwrap()
    }

    fn circle(engine: &Engine, page: &str, d: &str) -> String {
        let added = parse(
            engine
                .art_add_path(page.into(), json!({"svg_d": d, "fill": "#c33"}).to_string())
                .unwrap(),
        );
        added["node"]["id"].as_str().unwrap().to_string()
    }

    #[test]
    fn booleans_and_compounds_round_trip_engine_json_and_undo() {
        let engine = Engine::new();
        let page = parse(
            engine
                .page_add(json!({"size_pt": [595.0, 842.0]}).to_string())
                .unwrap(),
        );
        let page_id = page["id"].as_str().unwrap().to_string();
        // Two four-cubic circles, r60 and r25, at (200, 500).
        let outer = circle(
            &engine,
            &page_id,
            "M260 500 C260 533.137 233.137 560 200 560 C166.863 560 140 533.137 140 500 \
             C140 466.863 166.863 440 200 440 C233.137 440 260 466.863 260 500 Z",
        );
        let inner = circle(
            &engine,
            &page_id,
            "M225 500 C225 513.807 213.807 525 200 525 C186.193 525 175 513.807 175 500 \
             C175 486.193 186.193 475 200 475 C213.807 475 225 486.193 225 500 Z",
        );
        let before: Value = parse(engine.project_json().unwrap());
        let ring = parse(
            engine
                .art_boolean("subtract".into(), vec![outer.clone(), inner.clone()])
                .unwrap(),
        );
        assert_eq!(ring["node"]["kind"]["fill_rule"], "evenodd");
        assert_eq!(
            ring["node"]["kind"]["subpaths"].as_array().unwrap().len(),
            2
        );
        engine.undo().unwrap();
        let undone: Value = parse(engine.project_json().unwrap());
        assert_eq!(undone["pages"], before["pages"]);

        let compound = parse(
            engine
                .art_compound_make(vec![outer, inner], "evenodd".into())
                .unwrap(),
        );
        let id = compound["node"]["id"].as_str().unwrap().to_string();
        let pieces = parse(engine.art_compound_release(id).unwrap());
        assert_eq!(pieces.as_array().unwrap().len(), 2);
        engine.undo().unwrap();
        engine.undo().unwrap();
        let undone: Value = parse(engine.project_json().unwrap());
        assert_eq!(undone["pages"], before["pages"]);
        // Malformed input is an error, not a panic.
        assert!(engine.art_boolean("minus".into(), vec![]).is_err());
        assert!(engine.art_compound_make(vec![], "winding".into()).is_err());
        assert!(engine.art_compound_release("nope".into()).is_err());
    }
}
