//! Thin native UI selection forwarding; the captured token is never model data.

use crate::{DocumentLifecycleControl, Engine, EngineError};
use std::sync::Arc;

#[uniffi::export]
impl Engine {
    /// Off MainActor: publish only into the exact captured lifecycle/revision.
    pub fn set_native_host_context_for_lifecycle(
        &self,
        control: Arc<DocumentLifecycleControl>,
        json: String,
        expected_revision: u64,
    ) -> Result<(), EngineError> {
        let context = serde_json::from_str(&json)
            .map_err(|error| EngineError::Failed(format!("not a host context: {error}")))?;
        self.with(|session| {
            session.set_native_host_context_for_lifecycle(
                &control.control,
                context,
                expected_revision,
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn bound_native_context_refuses_same_uuid_reopen_and_accepts_current_token() {
        let engine = Engine::new();
        let old = engine.document_lifecycle_control();
        let source = engine.project_json().unwrap();
        let mut context = json!({
            "document_id": old.document_id(), "revision": 0,
            "selected_layer_ids": [], "selected_feature_ids": [], "selected_label_ids": [],
            "view_extent": {"min_x": 0, "min_y": 0, "max_x": 1, "max_y": 1},
            "canvas_size": [640, 480]
        });
        engine.load_project_json(source).unwrap();
        assert_eq!(engine.document_id(), old.document_id());
        let revision = engine.revision();
        context["revision"] = json!(revision);
        assert!(
            engine
                .set_native_host_context_for_lifecycle(old, context.to_string(), revision)
                .is_err()
        );
        assert!(engine.host_context_json().is_none());
        let current = engine.document_lifecycle_control();
        engine
            .set_native_host_context_for_lifecycle(current.clone(), context.to_string(), revision)
            .unwrap();
        assert!(engine.host_context_json().is_some());
        current.invalidate();
        assert!(
            engine
                .set_native_host_context_for_lifecycle(current, context.to_string(), revision)
                .is_err()
        );
    }
}
