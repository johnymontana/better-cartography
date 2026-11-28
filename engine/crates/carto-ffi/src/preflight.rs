//! Capture the live model under the engine lock, then inspect detached bytes.
use crate::{Engine, EngineError, NativeEditAdmission};
use carto_session::{
    AgentDocumentControl, FindingCode, FindingTarget, InvokeRequest, PreflightBasis,
    PreflightReport, PreflightRequest, PreflightSnapshot, SessionError,
};
use std::sync::Arc;

/// An opaque engine-verified correction, tied to one live document session.
#[derive(uniffi::Object)]
pub struct PreparedPreflightRemedy {
    document: AgentDocumentControl,
    basis: PreflightBasis,
    request: InvokeRequest,
}

impl PreparedPreflightRemedy {
    pub(crate) fn prepare(
        engine: &Engine,
        snapshot: PreflightSnapshot,
        document: AgentDocumentControl,
        resolve: impl FnOnce(PreflightSnapshot) -> Result<InvokeRequest, SessionError>,
    ) -> Result<Arc<Self>, EngineError> {
        let basis = snapshot.basis();
        let request = resolve(snapshot)?;
        engine.with(|s| basis.verify(s))?;
        Ok(Arc::new(Self {
            document,
            request,
            basis,
        }))
    }
}

#[uniffi::export]
impl Engine {
    /// A PreflightReport JSON value for a PreflightRequest.
    pub fn preflight_run(&self, request_json: String) -> Result<String, EngineError> {
        self.preflight_refresh(request_json, None)
    }
    /// Refresh a report and carry only receipts which still match the evidence.
    pub fn preflight_refresh(
        &self,
        request_json: String,
        previous_json: Option<String>,
    ) -> Result<String, EngineError> {
        let request: PreflightRequest =
            serde_json::from_str(&request_json).map_err(SessionError::from)?;
        let snapshot = self.with(|s| Ok(s.preflight_snapshot()))?;
        let basis = snapshot.basis();
        let mut report = snapshot.run(&request)?;
        if let Some(previous) = previous_json {
            let reviewed: PreflightReport =
                serde_json::from_str(&previous).map_err(SessionError::from)?;
            report.retain_acceptances(&reviewed.accepted_warnings)?;
        }
        self.with(|s| basis.verify(s))?;
        serde_json::to_string(&report).map_err(|e| EngineError::from(SessionError::from(e)))
    }

    pub fn preflight_prepare_remedy(
        &self,
        report_json: String,
        row: u32,
        choice: u32,
    ) -> Result<Arc<PreparedPreflightRemedy>, EngineError> {
        let reviewed: PreflightReport =
            serde_json::from_str(&report_json).map_err(SessionError::from)?;
        let (snapshot, document) =
            self.with(|s| Ok((s.preflight_snapshot(), s.agent_document_control())))?;
        PreparedPreflightRemedy::prepare(self, snapshot, document, |snapshot| {
            snapshot
                .run(&reviewed.request)?
                .reviewed_remedy(&reviewed, row, choice)
        })
    }

    pub fn preflight_apply_remedy(
        &self,
        admission: Arc<NativeEditAdmission>,
        remedy: Arc<PreparedPreflightRemedy>,
    ) -> Result<bool, EngineError> {
        self.with_native_edit(&admission, |s| {
            remedy.basis.verify(s)?;
            s.apply_preflight_remedy(&remedy.document, remedy.request.clone())
        })
    }

    /// Record an explicit user decision in the returned report. Recompute the
    /// evidence and validate the live document identity before recording it.
    pub fn preflight_accept_warning(
        &self,
        report_json: String,
        code: String,
        target_json: String,
    ) -> Result<String, EngineError> {
        let old: PreflightReport =
            serde_json::from_str(&report_json).map_err(SessionError::from)?;
        let target: FindingTarget =
            serde_json::from_str(&target_json).map_err(SessionError::from)?;
        let code: FindingCode =
            serde_json::from_value(serde_json::Value::String(code)).map_err(SessionError::from)?;
        let snapshot = self.with(|s| Ok(s.preflight_snapshot()))?;
        let basis = snapshot.basis();
        let mut report = snapshot.run(&old.request)?;
        // A receipt for the selected row is derived independently on each side,
        // catching changes to available fonts or assets even at an equal revision.
        let mut reviewed = old;
        reviewed.accept_warning(report.document_id, report.revision, code, target)?;
        report.retain_acceptances(&reviewed.accepted_warnings)?;
        if !report
            .accepted_warnings
            .iter()
            .any(|r| r.code == code && r.target == target)
        {
            return Err(SessionError::Other(
                "The warning evidence changed. Run preflight again.".into(),
            )
            .into());
        }
        self.with(|s| {
            basis.verify(s)?;
            report.accept_warning(s.document_id(), s.revision(), code, target)
        })?;
        serde_json::to_string(&report).map_err(|e| EngineError::from(SessionError::from(e)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn reviewed_preflight_button_refuses_tampering_document_lock_and_stale_revision() {
        let engine = Engine::new();
        let page: Value = serde_json::from_str(
            &engine
                .page_add(json!({"size_pt":[200,200]}).to_string())
                .unwrap(),
        )
        .unwrap();
        engine.art_add_text(page["id"].as_str().unwrap().into(), json!({
            "at_pt":[60,60],"content":"First line\nSecond line\nThird line","font":{"family":"Helvetica","size_pt":12},
            "frame":{"type":"area","w":160,"h":15}
        }).to_string()).unwrap();
        let report = engine
            .preflight_run(r#"{"profile":"proof"}"#.into())
            .unwrap();
        let mut tampered: Value = serde_json::from_str(&report).unwrap();
        let row = tampered["findings"]
            .as_array()
            .unwrap()
            .iter()
            .position(|f| f["code"] == "TXT-01")
            .unwrap();
        tampered["findings"][row]["remedies"][0]["arguments"]["frame"]["h"] = json!(100.0);
        assert!(
            engine
                .preflight_prepare_remedy(tampered.to_string(), row as u32, 0)
                .is_err()
        );
        let remedy = engine
            .preflight_prepare_remedy(report, row as u32, 0)
            .unwrap();
        let admission = engine
            .document_lifecycle_control()
            .begin_native_edit()
            .unwrap();
        let before = engine.revision();
        engine.set_terrain_writable(false).unwrap();
        assert!(
            engine
                .preflight_apply_remedy(admission.clone(), remedy.clone())
                .is_err()
        );
        assert_eq!(before, engine.revision());
        engine.set_terrain_writable(true).unwrap();
        assert!(
            engine
                .preflight_apply_remedy(admission.clone(), remedy.clone())
                .unwrap()
        );
        assert!(engine.preflight_apply_remedy(admission, remedy).is_err());
        assert_eq!(before + 1, engine.revision());
    }

    #[test]
    fn reviewed_preflight_button_rechecks_link_observations_at_the_same_revision() {
        let engine = Engine::new();
        let page: Value = serde_json::from_str(
            &engine
                .page_add(json!({"size_pt":[200,200]}).to_string())
                .unwrap(),
        )
        .unwrap();
        let page_id = page["id"].as_str().unwrap();
        let admission = engine
            .document_lifecycle_control()
            .begin_native_edit()
            .unwrap();
        let token = uuid::Uuid::new_v4().to_string();
        let png = carto_data::placed_image::test_images::quadrants("PNG", 8, 4, &[]);
        engine
            .art_add_linked_image(
                admission.clone(),
                engine.document_id(),
                engine.revision(),
                page_id.into(),
                json!({"path":"","at_pt":[10,10]}).to_string(),
                token.clone(),
                "Lookout.png".into(),
                png,
                "permitted".into(),
            )
            .unwrap();
        engine.art_add_text(page_id.into(), json!({
            "at_pt":[60,60],"content":"First line\nSecond line\nThird line","font":{"family":"Helvetica","size_pt":12},
            "frame":{"type":"area","w":140,"h":15}
        }).to_string()).unwrap();
        let r = engine
            .preflight_run(r#"{"profile":"proof"}"#.into())
            .unwrap();
        let report: PreflightReport = serde_json::from_str(&r).unwrap();
        let row = report
            .findings
            .iter()
            .position(|f| f.code == FindingCode::Text)
            .unwrap();
        let prepared = engine
            .preflight_prepare_remedy(r.clone(), row as u32, 0)
            .unwrap();
        let inventory: Value = serde_json::from_str(&engine.asset_links().unwrap()).unwrap();
        let revision = engine.revision();
        engine
            .asset_link_observe(
                engine.document_id(),
                inventory["instance"].as_u64().unwrap(),
                revision,
                token,
                inventory["links"][0]["last_hash"].as_str().unwrap().into(),
                None,
            )
            .unwrap();
        assert_eq!(engine.revision(), revision);
        assert!(engine.preflight_apply_remedy(admission, prepared).is_err());
        assert_eq!(engine.revision(), revision);
        let refreshed: PreflightReport = serde_json::from_str(
            &engine
                .preflight_refresh(r#"{"profile":"proof"}"#.into(), Some(r))
                .unwrap(),
        )
        .unwrap();
        assert!(
            refreshed
                .findings
                .iter()
                .any(|f| f.code == FindingCode::Asset && f.evidence["reason"] == "missing")
        );
    }

    #[test]
    fn preflight_ffi_rechecks_warning_receipts_and_rejects_a_stale_target() {
        let e = Engine::new();
        let page: Value = serde_json::from_str(
            &e.page_add(json!({"size_pt":[200,200]}).to_string())
                .unwrap(),
        )
        .unwrap();
        let node:Value=serde_json::from_str(&e.art_add_text(page["id"].as_str().unwrap().into(), json!({"at_pt":[20,20],"content":"A title","font":{"family":"Aventa Next","size_pt":12}}).to_string()).unwrap()).unwrap();
        let original = e
            .preflight_run(json!({"profile":"proof"}).to_string())
            .unwrap();
        let report: PreflightReport = serde_json::from_str(&original).unwrap();
        let finding = report
            .findings
            .iter()
            .find(|f| f.code == FindingCode::Font)
            .unwrap();
        let target = serde_json::to_string(&finding.target).unwrap();
        let updated = e
            .preflight_accept_warning(original.clone(), "FONT-01".into(), target.clone())
            .unwrap();
        let accepted: PreflightReport = serde_json::from_str(&updated).unwrap();
        assert_eq!(accepted.accepted_warnings.len(), 1);
        assert_eq!(accepted.revision, report.revision);
        let mut tampered: Value = serde_json::from_str(&original).unwrap();
        tampered["findings"][0]["evidence"]["requested"] = json!("Changed after inspection");
        assert!(
            e.preflight_accept_warning(tampered.to_string(), "FONT-01".into(), target.clone())
                .is_err()
        );
        e.art_text_set(
            node["node"]["id"].as_str().unwrap().into(),
            json!({"font":{"family":"Helvetica"}}).to_string(),
        )
        .unwrap();
        assert!(
            e.preflight_accept_warning(updated, "FONT-01".into(), target)
                .is_err()
        );
    }
}
