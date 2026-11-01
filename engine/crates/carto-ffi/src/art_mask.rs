//! Opacity and luminance masks of page artwork through the FFI (#882), as
//! JSON text: mask a group by one of its children, change the mask and
//! release it, each one undo step. Each string is the group's
//! `carto_session::ArtRecord` serialized exactly (`schemas/art.schema.json`),
//! as `carto art mask make|set|release --json` prints it and the
//! `art.mask.add`, `art.mask.set` and `art.mask.remove` rows return it.

use carto_core::art::MaskKind;
use carto_session::{SessionError, ValidationProblem};

use crate::{Engine, EngineError};

fn failed(e: serde_json::Error) -> EngineError {
    EngineError::from(SessionError::from(e))
}

/// `"luminance"` or `"alpha"`, refused at `/kind` otherwise.
fn kind(kind: Option<String>) -> Result<Option<MaskKind>, EngineError> {
    kind.map(|k| {
        serde_json::from_value(serde_json::Value::String(k.clone())).map_err(|_| {
            EngineError::from(SessionError::Validation(vec![ValidationProblem {
                path: "/kind".into(),
                code: "enum".into(),
                message: format!("a mask is luminance or alpha, not “{k}”"),
            }]))
        })
    })
    .transpose()
}

#[uniffi::export]
impl Engine {
    /// Mask group `art_id` by its child `by` (any item directly in it but a
    /// map frame or a scale bar; the topmost child when `None`), by its `kind`
    /// (`"luminance"`, the default, or `"alpha"`), inverted when `invert`,
    /// clipping unless `clip` is `Some(false)`, as one undo step; the
    /// group's `ArtRecord` JSON. No step when it already has that mask.
    pub fn art_mask_make(
        &self,
        art_id: String,
        by: Option<String>,
        kind: Option<String>,
        invert: bool,
        clip: Option<bool>,
    ) -> Result<String, EngineError> {
        let kind = self::kind(kind)?.unwrap_or_default();
        let clip = clip.unwrap_or(true);
        let record = self.with(|s| s.art_mask_make(&art_id, by.as_deref(), kind, invert, clip))?;
        serde_json::to_string(&record).map_err(failed)
    }

    /// Change group `art_id`'s mask, its kind, inversion and clipping each
    /// kept when `None`, as one undo step; the group's `ArtRecord` JSON. No
    /// step when nothing changes.
    pub fn art_mask_set(
        &self,
        art_id: String,
        kind: Option<String>,
        invert: Option<bool>,
        clip: Option<bool>,
    ) -> Result<String, EngineError> {
        let kind = self::kind(kind)?;
        let record = self.with(|s| s.art_mask_set(&art_id, kind, invert, clip))?;
        serde_json::to_string(&record).map_err(failed)
    }

    /// Release group `art_id`'s mask, as one undo step: every child draws
    /// again. The group's `ArtRecord` JSON; no step when it has no mask.
    pub fn art_mask_release(&self, art_id: String) -> Result<String, EngineError> {
        let record = self.with(|s| s.art_mask_release(&art_id))?;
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
    fn mask_make_set_and_release_round_trip_engine_json_and_undo() {
        let engine = Engine::new();
        let page = parse(
            engine
                .page_add(json!({"size_pt": [595.0, 842.0]}).to_string())
                .unwrap(),
        );
        let page_id = page["id"].as_str().unwrap().to_string();
        let rect = |fill: &str| {
            let r = parse(
                engine
                    .art_add_rect(
                        page_id.clone(),
                        json!({"at_pt": [100.0, 100.0], "size_pt": [120.0, 80.0], "fill": fill})
                            .to_string(),
                    )
                    .unwrap(),
            );
            r["node"]["id"].as_str().unwrap().to_string()
        };
        let (red, grey) = (rect("#c33"), rect("#808080"));
        let group = parse(engine.art_group(vec![red, grey.clone()], None).unwrap());
        let gid = group["node"]["id"].as_str().unwrap().to_string();
        let flat: Value = parse(engine.project_json().unwrap());
        let masked = parse(
            engine
                .art_mask_make(gid.clone(), None, Some("luminance".into()), false, None)
                .unwrap(),
        );
        assert_eq!(
            masked["node"]["kind"]["mask"],
            json!({"by": grey, "kind": "luminance", "invert": false})
        );
        let set = parse(
            engine
                .art_mask_set(gid.clone(), Some("alpha".into()), Some(true), None)
                .unwrap(),
        );
        assert_eq!(
            set["node"]["kind"]["mask"],
            json!({"by": grey, "kind": "alpha", "invert": true})
        );
        // An alpha mask always clips; the refusal is no step.
        assert!(
            engine
                .art_mask_set(gid.clone(), None, None, Some(false))
                .is_err()
        );
        engine.undo().unwrap();
        engine.undo().unwrap();
        let undone: Value = parse(engine.project_json().unwrap());
        assert_eq!(undone["pages"], flat["pages"]);
        engine.redo().unwrap();
        let released = parse(engine.art_mask_release(gid.clone()).unwrap());
        assert!(released["node"]["kind"].get("mask").is_none());
        let after: Value = parse(engine.project_json().unwrap());
        assert_eq!(after["pages"], flat["pages"]);
        // Malformed input is an error, not a panic.
        assert!(
            engine
                .art_mask_make(gid.clone(), Some(gid.clone()), None, false, None)
                .is_err()
        );
        assert!(
            engine
                .art_mask_make(gid.clone(), None, Some("colour".into()), false, None)
                .is_err()
        );
        assert!(engine.art_mask_set(gid, None, Some(true), None).is_err());
        assert!(engine.art_mask_release("nope".into()).is_err());
    }
}
