//! Explicit native acceptance; a model cannot manufacture edit admission.
use crate::{Engine, EngineError, NativeEditAdmission};
use std::sync::Arc;
#[uniffi::export]
impl Engine {
    pub fn apply_proposal(
        &self,
        admission: Arc<NativeEditAdmission>,
        operation_id: String,
    ) -> Result<String, EngineError> {
        self.with(|s| {
            let prior = s.change_origin();
            s.set_change_origin(carto_session::ChangeOrigin::Agent);
            let result = s.with_native_edit(&admission.document, &admission.commit, |s| {
                Ok(match s.apply_proposal(&operation_id) {
                    Ok(result) => result.into_outcome(),
                    Err(error) => error.into_outcome(),
                })
            });
            self.queue_events(s);
            s.set_change_origin(prior);
            Ok(result?.to_json())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn native_proposal_apply_publishes_one_agent_history_receipt() {
        let engine = Engine::new();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trail.geojson");
        std::fs::write(&path,r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},"geometry":{"type":"LineString","coordinates":[[0,0],[1,1]]}}]}"#).unwrap();
        let layer = engine
            .import_vector(path.to_string_lossy().into_owned(), Some("Trail".into()))
            .unwrap();
        let revision = engine.revision();
        let control = engine.document_lifecycle_control();
        let prior = control.take_history_receipts();
        if let Some(last) = prior.last() {
            control.acknowledge_history_receipts(last.sequence);
        }
        let other = Engine::new();
        let foreign = other
            .document_lifecycle_control()
            .begin_native_edit()
            .unwrap();
        assert!(
            engine
                .apply_proposal(foreign.clone(), "native-proposal".into())
                .is_err()
        );
        foreign.finish();
        let revoked = control.begin_native_edit().unwrap();
        revoked.finish();
        assert!(
            engine
                .apply_proposal(revoked, "native-proposal".into())
                .is_err()
        );
        assert_eq!(engine.revision(), revision);
        let args = json!({"operation_id":"native-proposal","title":"Emphasize trail","rationale":"Legible in print","base_revision":revision,"steps":[{"operation":"layer.opacity.set","arguments":{"layer_id":layer.id,"opacity":0.5}}]});
        let stage: serde_json::Value = serde_json::from_str(
            &engine
                .invoke(
                    "agent.proposal.begin".into(),
                    args.to_string(),
                    Some(revision),
                    None,
                )
                .unwrap(),
        )
        .unwrap();
        assert_eq!(stage["outcome"], "success");
        assert_eq!(engine.revision(), revision);
        assert!(control.take_history_receipts().is_empty());
        let preview = engine
            .invoke(
                "agent.proposal.preview".into(),
                json!({"operation_id":"native-proposal","width":32,"height":24}).to_string(),
                None,
                None,
            )
            .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&preview).unwrap()["outcome"],
            "success"
        );
        let admission = control.begin_native_edit().unwrap();
        let result = engine
            .apply_proposal(admission.clone(), "native-proposal".into())
            .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&result).unwrap()["outcome"],
            "success",
            "{result}"
        );
        let after = engine.project_json().unwrap();
        let agent = engine.begin_agent_run(engine.document_id()).unwrap();
        let blocked = engine
            .invoke_agent_controlled(
                agent.clone(),
                "layer.opacity.set".into(),
                json!({"layer_id":layer.id,"opacity":0.75}).to_string(),
                Some(engine.revision()),
                None,
            )
            .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&blocked).unwrap()["outcome"],
            "failed"
        );
        assert_eq!(engine.project_json().unwrap(), after);
        agent.stop();
        admission.finish();
        let receipts = control.take_history_receipts();
        assert_eq!(receipts.len(), 1);
        assert_eq!(receipts[0].origin, crate::ChangeOrigin::Agent);
        assert_eq!(receipts[0].label, "Assistant: Emphasize trail");
        let old = control.begin_native_edit().unwrap();
        let snapshot = engine.project_json().unwrap();
        engine.load_project_json(snapshot).unwrap();
        let replacement = engine.project_json().unwrap();
        assert!(
            engine
                .apply_proposal(old.clone(), "native-proposal".into())
                .is_err()
        );
        old.finish();
        assert_eq!(engine.project_json().unwrap(), replacement);
        let refused = engine
            .invoke(
                "agent.proposal.apply".into(),
                json!({"operation_id":"native-proposal"}).to_string(),
                None,
                None,
            )
            .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&refused).unwrap()["outcome"],
            "unavailable"
        );
    }
}
