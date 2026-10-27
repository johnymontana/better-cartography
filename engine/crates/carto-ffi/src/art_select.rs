//! Hit tests, transforms, alignment and stacking order of page artwork
//! through the FFI (#846), as JSON text: each string is the `carto_session`
//! type serialized exactly (`schemas/art-select.schema.json`,
//! `schemas/art.schema.json`), as `carto art hit|move|…|order --json`
//! prints it.

use carto_core::command::ArtOrder;
use carto_session::{AlignRequest, SessionError, TransformRequest};

use crate::{Engine, EngineError};

fn failed(e: serde_json::Error) -> EngineError {
    EngineError::from(SessionError::from(e))
}

#[uniffi::export]
impl Engine {
    /// The visible, unlocked artwork of a page at page point `(x_pt, y_pt)`,
    /// topmost first, as `ArtHits` JSON; `tolerance_pt` widens each
    /// stroke's band, in page points (a screen tolerance over the zoom).
    pub fn art_hit(
        &self,
        page_id: String,
        x_pt: f64,
        y_pt: f64,
        tolerance_pt: f64,
    ) -> Result<String, EngineError> {
        let hits = self.with(|s| s.art_hit(&page_id, [x_pt, y_pt], tolerance_pt))?;
        serde_json::to_string(&hits).map_err(failed)
    }

    /// Transform nodes from a `TransformRequest` JSON object, as one undo
    /// step; their `ArtRecord`s as a JSON array.
    pub fn art_transform(&self, request_json: String) -> Result<String, EngineError> {
        let request: TransformRequest = serde_json::from_str(&request_json).map_err(failed)?;
        let records = self.with(|s| s.art_transform(request))?;
        serde_json::to_string(&records).map_err(failed)
    }

    /// Align or distribute nodes from an `AlignRequest` JSON object, as one
    /// undo step; their `ArtRecord`s as a JSON array.
    pub fn art_align(&self, request_json: String) -> Result<String, EngineError> {
        let request: AlignRequest = serde_json::from_str(&request_json).map_err(failed)?;
        let records = self.with(|s| s.art_align(request))?;
        serde_json::to_string(&records).map_err(failed)
    }

    /// Move nodes in their page's stacking order: `order` is `front`,
    /// `back`, `forward` or `backward`; one undo step. Their `ArtRecord`s
    /// as a JSON array.
    pub fn art_order(&self, art_ids: Vec<String>, order: String) -> Result<String, EngineError> {
        let order: ArtOrder = order
            .parse()
            .map_err(|e: String| EngineError::from(SessionError::Other(e)))?;
        let records = self.with(|s| s.art_order(&art_ids, order))?;
        serde_json::to_string(&records).map_err(failed)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use crate::Engine;

    #[test]
    fn hits_transforms_alignment_and_order_round_trip_engine_json() {
        let engine = Engine::new();
        let page: Value = serde_json::from_str(
            &engine
                .page_add(json!({"size_pt": [595.0, 842.0]}).to_string())
                .unwrap(),
        )
        .unwrap();
        let page_id = page["id"].as_str().unwrap().to_string();
        let add = |x: f64| -> String {
            let r: Value = serde_json::from_str(
                &engine
                    .art_add_rect(
                        page_id.clone(),
                        json!({"at_pt": [x, 100.0], "size_pt": [100.0, 40.0], "fill": "#c33"})
                            .to_string(),
                    )
                    .unwrap(),
            )
            .unwrap();
            r["node"]["id"].as_str().unwrap().to_string()
        };
        let (a, b) = (add(100.0), add(150.0));
        let hits: Value =
            serde_json::from_str(&engine.art_hit(page_id.clone(), 175.0, 120.0, 1.0).unwrap())
                .unwrap();
        assert_eq!(
            hits,
            json!({"hits": [{"art_id": b, "part": "fill"}, {"art_id": a, "part": "fill"}]})
        );
        let rotated: Value = serde_json::from_str(
            &engine
                .art_transform(
                    json!({"art_ids": [a], "op": {"type": "rotate", "angle_deg": 90.0}})
                        .to_string(),
                )
                .unwrap(),
        )
        .unwrap();
        assert_eq!(rotated[0]["bounds_pt"], json!([130.0, 70.0, 170.0, 170.0]));
        let aligned: Value = serde_json::from_str(
            &engine
                .art_align(json!({"art_ids": [a, b], "edge": "left"}).to_string())
                .unwrap(),
        )
        .unwrap();
        assert_eq!(aligned[1]["bounds_pt"][0], 130.0);
        let ordered: Value =
            serde_json::from_str(&engine.art_order(vec![a.clone()], "front".into()).unwrap())
                .unwrap();
        assert_eq!(ordered[0]["index"], 1);
        // Malformed input is an error, not a panic.
        assert!(engine.art_transform("{".into()).is_err());
        assert!(engine.art_order(vec![a.clone()], "up".into()).is_err());
        assert!(engine.art_hit(page_id, 0.0, 0.0, -1.0).is_err());
        assert!(
            engine
                .art_align(json!({"art_ids": [a], "edge": "left", "extra": 1}).to_string())
                .is_err()
        );
    }
}
