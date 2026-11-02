//! Capture the live model under the engine lock, then inspect detached bytes.
use crate::{Engine, EngineError};
use carto_session::{FindingCode, FindingTarget, PreflightReport, PreflightRequest, SessionError};

#[uniffi::export]
impl Engine {
    /// A PreflightReport JSON value for a PreflightRequest.
    pub fn preflight_run(&self, request_json: String) -> Result<String, EngineError> {
        let request: PreflightRequest =
            serde_json::from_str(&request_json).map_err(SessionError::from)?;
        let snapshot = self.with(|s| Ok(s.preflight_snapshot()))?;
        serde_json::to_string(&snapshot.run(&request)?)
            .map_err(|e| EngineError::from(SessionError::from(e)))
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
        self.with(|s| report.accept_warning(s.document_id(), s.revision(), code, target))?;
        serde_json::to_string(&report).map_err(|e| EngineError::from(SessionError::from(e)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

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
