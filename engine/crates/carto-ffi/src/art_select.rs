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
    /// Inspect the engine's page-space snap targets for a gesture or pen anchor.
    pub fn art_snap(&self, page_id: String, request_json: String) -> Result<String, EngineError> {
        let request = serde_json::from_str(&request_json).map_err(failed)?;
        let result = self.with(|s| s.snap(&page_id, request))?;
        serde_json::to_string(&result).map_err(failed)
    }

    /// Publish one guide gesture against its original History and page revision.
    pub fn edit_page_guide(
        &self,
        admission: std::sync::Arc<crate::NativeEditAdmission>,
        expected_revision: u64,
        page_id: String,
        edit_json: String,
    ) -> Result<bool, EngineError> {
        let edit = serde_json::from_str(&edit_json).map_err(failed)?;
        self.with_native_edit(&admission, |s| {
            s.edit_page_guide(&page_id, expected_revision, edit)
        })
    }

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

    /// Commit the transform from one pointer gesture to its original revision and History.
    pub fn art_transform_native(
        &self,
        admission: std::sync::Arc<crate::NativeEditAdmission>,
        expected_revision: u64,
        request_json: String,
    ) -> Result<bool, EngineError> {
        let request = serde_json::from_str(&request_json).map_err(failed)?;
        self.with_native_edit(&admission, |s| {
            s.check_revision(Some(expected_revision))?;
            s.art_transform(request)?;
            Ok(s.revision() != expected_revision)
        })
    }

    /// Transform nodes from a `TransformRequest` JSON object, as one undo
    /// step; their `ArtRecord`s as a JSON array.
    pub fn art_transform(&self, request_json: String) -> Result<String, EngineError> {
        let request: TransformRequest = serde_json::from_str(&request_json).map_err(failed)?;
        let records = self.with(|s| s.art_transform(request))?;
        serde_json::to_string(&records).map_err(failed)
    }

    /// Apply only to the inspected selection in its originating document.
    pub fn art_align_native(
        &self,
        admission: std::sync::Arc<crate::NativeEditAdmission>,
        expected_revision: u64,
        request_json: String,
    ) -> Result<bool, EngineError> {
        let request: AlignRequest = serde_json::from_str(&request_json).map_err(failed)?;
        self.with_native_edit(&admission, |s| {
            s.check_revision(Some(expected_revision))?;
            s.art_align(request)?;
            Ok(s.revision() != expected_revision)
        })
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
    #[test]
    fn native_guide_gestures_refuse_a_document_locked_after_admission() {
        let engine = Engine::new();
        let page: Value = serde_json::from_str(
            &engine
                .page_add(json!({"size_pt":[200,200]}).to_string())
                .unwrap(),
        )
        .unwrap();
        let page = page["id"].as_str().unwrap().to_owned();
        let path = json!({"at_pt":[20,20],"svg_d":"M0 0L20 20","stroke":"#112233"}).to_string();
        let art: Value =
            serde_json::from_str(&engine.art_add_path(page.clone(), path.clone()).unwrap())
                .unwrap();
        let history = engine.document_lifecycle_control();
        let admission = history.begin_native_edit().unwrap();
        if let Some(last) = admission.take_prior_receipts().last() {
            history.acknowledge_history_receipts(last.sequence);
        }
        assert!(history.take_history_receipts().is_empty());
        let revision = engine.revision();
        let project = engine.project_json().unwrap();
        engine.set_terrain_writable(false).unwrap();
        let guide =
            json!({"type":"add","guide":{"axis":"horizontal","position_pt":30}}).to_string();
        let movement =
            json!({"art_ids":[art["node"]["id"]],"op":{"type":"move","dx_pt":10,"dy_pt":0}});
        for error in [
            engine
                .edit_page_guide(admission.clone(), revision, page.clone(), guide)
                .unwrap_err(),
            engine
                .art_transform_native(admission.clone(), revision, movement.to_string())
                .unwrap_err(),
            engine
                .art_add_path_native(admission.clone(), revision, page, path)
                .unwrap_err(),
        ] {
            assert!(
                error.to_string().contains("document is read-only"),
                "{error}"
            );
        }
        admission.finish();
        assert_eq!(engine.revision(), revision);
        assert_eq!(engine.project_json().unwrap(), project);
        assert!(history.take_history_receipts().is_empty());
    }

    #[test]
    fn native_guide_commit_checks_revision_and_original_history() {
        let engine = Engine::new();
        let page: Value = serde_json::from_str(
            &engine
                .page_add(json!({"size_pt":[200.,200.]}).to_string())
                .unwrap(),
        )
        .unwrap();
        let id = page["id"].as_str().unwrap().to_string();
        let edit =
            json!({"type":"add","guide":{"axis":"horizontal","position_pt":85.}}).to_string();
        let origin = engine.document_lifecycle_control();
        let admission = origin.begin_native_edit().unwrap();
        let revision = engine.revision();
        assert!(
            engine
                .edit_page_guide(admission.clone(), revision, id.clone(), edit.clone())
                .unwrap()
        );
        admission.finish();
        let query = json!({"point_pt":[90.,86.]}).to_string();
        let result: Value =
            serde_json::from_str(&engine.art_snap(id.clone(), query).unwrap()).unwrap();
        assert_eq!(result["y"]["source"], json!({"type":"guide","index":0}));
        let admitted = origin.begin_native_edit().unwrap();
        assert!(
            engine
                .edit_page_guide(admitted.clone(), revision, id.clone(), edit.clone())
                .is_err()
        );
        let now = engine.revision();
        origin.invalidate();
        assert!(engine.edit_page_guide(admitted, now, id, edit).is_err());
        assert_eq!(engine.revision(), now);
    }
}
