//! Narrow native-host preparation (#629). Schema and policy remain in Rust;
//! no host-only operation is executed here and no user/file consent is invented.
use crate::Session;
use crate::capabilities::registry::{self, Registry};
use crate::capabilities::{self, Availability};
use crate::invoke::{InvokeRequest, Outcome};
use serde::Serialize;
use serde_json::Value;

/// Private native adapter receipt. The model receives only `outcome`; normalized
/// request fields remain in the app's typed pending request and are not authority.
#[derive(Debug, Clone, Serialize)]
pub struct NativeHostPreparation {
    pub document_id: String,
    pub revision: u64,
    pub request: InvokeRequest,
    pub outcome: Outcome,
}
impl Session {
    /// Freeze the document target before any policy state can be staged.
    pub fn prepare_native_host_request_for_document(
        &mut self,
        document_id: &str,
        request: InvokeRequest,
    ) -> NativeHostPreparation {
        if document_id != self.document_id().to_string() {
            let outcome = Outcome::Denied {
                diagnostic: None,
                reason_code: "host.document_closed_or_replaced".into(),
                scope: request.operation_id.clone(),
            };
            return NativeHostPreparation {
                document_id: self.document_id().to_string(),
                revision: self.revision(),
                request,
                outcome,
            };
        }
        self.prepare_native_host_request(request)
    }

    /// Trusted native selection publication, atomically bound to its captured
    /// document and revision. Regular host synchronization may carry stale refs;
    /// an admitted tool action cannot use those refs to retarget a selection.
    pub fn set_native_host_context(
        &mut self,
        context: crate::HostContext,
        expected_revision: u64,
    ) -> Outcome {
        if context.document_id != self.document_id().to_string() {
            return Outcome::Denied {
                diagnostic: None,
                reason_code: "host.document_closed_or_replaced".into(),
                scope: "host.selection.set".into(),
            };
        }
        if let Err(error) = self.check_revision(Some(expected_revision)) {
            return crate::invoke::outcome_of_error(
                capabilities::find("host.selection.set").expect("selection row"),
                &serde_json::json!({}),
                error,
            );
        }
        if context.revision != expected_revision {
            return Outcome::problem(
                "/revision",
                "revision_mismatch",
                "Native selection context must keep the admitted revision",
            );
        }
        if let Err(error) = self.set_host_context(context) {
            return Outcome::Failed {
                message: error.to_string(),
            };
        }
        self.invoke_for_document(
            &self.document_id().to_string(),
            InvokeRequest {
                expected_revision: Some(expected_revision),
                ..InvokeRequest::new("host.selection.get", serde_json::json!({}))
            },
        )
    }

    /// Check one native-only row without weakening its ordinary availability.
    /// Trusted Swift dispatch owns the actual user decision and AppKit action.
    /// This entry is excluded from manifest tools.
    pub fn prepare_native_host_request(
        &mut self,
        mut request: InvokeRequest,
    ) -> NativeHostPreparation {
        // The generic tool may dispatch a native row through the same registry
        // wrapper used for domain operations. Normalize that wrapper in Rust.
        if request.operation_id == "capability.registry.run" {
            let row = capabilities::find("capability.registry.run").expect("registry row");
            match registry::validate_in(row, &request.arguments, Registry::PRODUCTION) {
                Ok(mut args) => {
                    if let Err(outcome) =
                        self.guard_agent_scope_request(row, &request, args.values())
                    {
                        return NativeHostPreparation {
                            document_id: self.document_id().to_string(),
                            revision: self.revision(),
                            request,
                            outcome,
                        };
                    }
                    if let Err(error) = self.check_revision(request.expected_revision) {
                        return NativeHostPreparation {
                            document_id: self.document_id().to_string(),
                            revision: self.revision(),
                            request: request.clone(),
                            outcome: crate::invoke::outcome_of_error(
                                row,
                                &request.arguments,
                                error,
                            ),
                        };
                    }
                    match (args.str("id"), args.opt_u64("expected_revision")) {
                        (Ok(id), Ok(expected)) if id != "capability.registry.run" => {
                            request.operation_id = id;
                            request.arguments = args
                                .json("arguments")
                                .unwrap_or_else(|| serde_json::json!({}));
                            request.expected_revision = expected;
                        }
                        _ => {
                            return NativeHostPreparation {
                                document_id: self.document_id().to_string(),
                                revision: self.revision(),
                                request,
                                outcome: Outcome::problem(
                                    "",
                                    "invalid_request",
                                    "Invalid registry wrapper",
                                ),
                            };
                        }
                    }
                }
                Err(problems) => {
                    return NativeHostPreparation {
                        document_id: self.document_id().to_string(),
                        revision: self.revision(),
                        request,
                        outcome: Outcome::validation(problems),
                    };
                }
            }
        }
        let outcome = self.check_native_host_request(&mut request);
        NativeHostPreparation {
            document_id: self.document_id().to_string(),
            revision: self.revision(),
            request,
            outcome,
        }
    }
    fn check_native_host_request(&mut self, request: &mut InvokeRequest) -> Outcome {
        let Some(row) = capabilities::find(&request.operation_id) else {
            return Outcome::problem(
                "/operation_id",
                "unknown_operation",
                "No native host operation has that ID",
            );
        };
        if row.availability != Availability::HostOnly
            && !matches!(
                row.id,
                "document.package.open"
                    | "document.package.save"
                    | "document.project.open_blank"
                    | "model.catalog.list"
                    | "model.provider.list"
                    | "model.profile.get"
                    | "model.profile.set"
                    | "model.weights.verify"

                    | "agent.history.list"
                    | "agent.history.export"
                    | "agent.history.remove"
                    | "agent.diagnostics.export"
                    | "agent.retention.set"
            )
        {
            return Outcome::Denied {
                diagnostic: None,
                reason_code: "native.not_host_only".into(),
                scope: row.id.into(),
            };
        }
        // These are internal host synchronization/render entry points. Model
        // requests cannot impersonate native package locations or OS write state.
        if matches!(
            row.id,
            "host.canvas.render"
                | "host.settings.set_package_location"
                | "host.terrain_authoring.set"
                | "host.terrain_authoring.close"
        ) {
            return Outcome::Unavailable {
                state: "host-only".into(),
                owner: None,
                milestone: None,
            };
        }
        let mut arguments =
            match registry::validate_in(row, &request.arguments, Registry::PRODUCTION) {
                Ok(arguments) => arguments,
                Err(problems) => return Outcome::validation(problems),
            };
        if let Err(outcome) = self.guard_agent_scope_request(row, request, arguments.values()) {
            return outcome;
        }
        if row.id == "host.selection.set" {
            let mut values = arguments.values().clone();
            let features: Vec<i64> = serde_json::from_value(
                values
                    .get("feature_ids")
                    .cloned()
                    .unwrap_or_else(|| serde_json::json!([])),
            )
            .unwrap_or_default();
            if features.len() > 500 {
                return Outcome::problem(
                    "/feature_ids",
                    "range",
                    "Native tool selection accepts at most 500 feature IDs",
                );
            }
            if !features.is_empty() && !values.contains_key("layer_ids") {
                let Some(context) = self
                    .host_context()
                    .filter(|c| c.revision == self.revision() && c.selected_layer_ids.len() == 1)
                else {
                    return Outcome::NeedsInput {
                        field: "layer_ids".into(),
                        question: "Choose one current vector layer for this feature selection"
                            .into(),
                    };
                };
                values.insert(
                    "layer_ids".into(),
                    serde_json::json!(context.selected_layer_ids),
                );
            }
            let layers: Vec<String> = serde_json::from_value(
                values
                    .get("layer_ids")
                    .cloned()
                    .unwrap_or_else(|| serde_json::json!([])),
            )
            .unwrap_or_default();
            for layer in &layers {
                if let Err(error) = self.layer_revision(layer) {
                    return crate::invoke::outcome_of_error(
                        row,
                        &Value::Object(values.clone()),
                        error,
                    );
                }
            }
            if !features.is_empty() {
                if layers.len() != 1 {
                    return Outcome::NeedsInput {
                        field: "layer_ids".into(),
                        question: "Feature selection needs one explicitly pinned vector layer"
                            .into(),
                    };
                }
                let ids: std::collections::BTreeSet<i64> = features.into_iter().collect();
                let filter = ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
                let query = carto_data::TableQuery {
                    limit: 1,
                    filter: Some(format!("rowid IN ({filter})")),
                    ..Default::default()
                };
                match self.query_table(&layers[0], &query) {
                    Ok(page) if page.total == ids.len() as i64 => {}
                    Ok(_) => {
                        return Outcome::problem(
                            "/feature_ids",
                            "missing_target",
                            "One or more requested features do not exist in the pinned layer",
                        );
                    }
                    Err(error) => {
                        return crate::invoke::outcome_of_error(
                            row,
                            &Value::Object(values.clone()),
                            error,
                        );
                    }
                }
            }
            request.arguments = Value::Object(values);
            arguments = match registry::validate_in(row, &request.arguments, Registry::PRODUCTION) {
                Ok(args) => args,
                Err(problems) => return Outcome::validation(problems),
            };
        }
        arguments.set_idempotency_key(request.idempotency_key.clone());
        arguments.set_approval_id(request.approval_id.clone());
        request.arguments = Value::Object(arguments.values().clone());
        if let Err(error) = self.check_revision(request.expected_revision) {
            return crate::invoke::outcome_of_error(row, &request.arguments, error);
        }
        if let Some(outcome) = crate::policy::gate(self, row, request, &arguments) {
            return outcome;
        }
        if request.idempotency_key.as_deref().is_none_or(str::is_empty) {
            return Outcome::NeedsInput {
                field: "operation_id".into(),
                question:
                    "A native host action needs a stable operation key before it can be prepared"
                        .into(),
            };
        }
        Outcome::NeedsInput {
            field: "native_host_action".into(),
            question: format!("{} Target document {}.", row.summary, self.document_id()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn native_selection_pins_current_layer_and_checks_real_rowids() {
        let (mut s, _dir, layer) = crate::capabilities::conformance::session_with_layer();
        let request = |args: Value| InvokeRequest {
            idempotency_key: Some("selection-key".into()),
            ..InvokeRequest::new("host.selection.set", args)
        };
        assert!(
            matches!(s.prepare_native_host_request(request(serde_json::json!({"feature_ids":[0]}))).outcome,Outcome::NeedsInput {ref field,..} if field=="layer_ids")
        );
        s.set_host_context(crate::HostContext {
            document_id: s.document_id().to_string(),
            revision: s.revision(),
            selected_layer_ids: vec![layer.clone()],
            selected_feature_ids: vec![],
            selected_label_ids: vec![],
            view_extent: crate::Bbox::new(-1., -1., 2., 2.),
            canvas_size: (800, 600),
        })
        .unwrap();
        let prepared =
            s.prepare_native_host_request(request(serde_json::json!({"feature_ids":[0,0]})));
        assert_eq!(
            prepared.request.arguments["layer_ids"],
            serde_json::json!([layer])
        );
        assert!(
            matches!(prepared.outcome,Outcome::NeedsInput {ref field,..} if field=="native_host_action")
        );
        assert!(matches!(
            s.prepare_native_host_request(request(
                serde_json::json!({"layer_ids":[layer],"feature_ids":[9999]})
            ))
            .outcome,
            Outcome::ValidationError { .. }
        ));
        assert!(matches!(
            s.prepare_native_host_request(request(
                serde_json::json!({"layer_ids":[layer],"feature_ids":vec![0;501]})
            ))
            .outcome,
            Outcome::ValidationError { .. }
        ));
        s.rename_layer(&layer, "Manual revision change").unwrap();
        assert!(
            matches!(s.prepare_native_host_request(request(serde_json::json!({"feature_ids":[0]}))).outcome,Outcome::NeedsInput {ref field,..} if field=="layer_ids")
        );
    }

    #[test]
    fn native_preparation_uses_schema_policy_revision_and_exact_wrapper() {
        let mut s = Session::new("native target");
        let keyed = |id: &str, args: Value| InvokeRequest {
            expected_revision: Some(0),
            idempotency_key: Some("run:tool:1".into()),
            ..InvokeRequest::new(id, args)
        };
        let r = s.prepare_native_host_request(keyed("host.file.pick_import", json!({})));
        assert!(
            matches!(r.outcome,Outcome::NeedsInput { ref field,.. } if field=="native_host_action")
        );
        assert_eq!(r.document_id, s.document_id().to_string());
        assert_eq!(r.revision, 0);
        assert_eq!(r.request.idempotency_key.as_deref(), Some("run:tool:1"));
        assert!(
            matches!(s.invoke(r.request.clone()),Outcome::Unavailable {ref state,..} if state=="host-only")
        );
        let wrapped = s.prepare_native_host_request(keyed(
            "capability.registry.run",
            json!({"id":"host.file.pick_import","arguments":{},"expected_revision":0}),
        ));
        assert_eq!(wrapped.request, r.request);
        assert_eq!(wrapped.outcome, r.outcome);
        assert!(matches!(
            s.prepare_native_host_request(keyed(
                "host.file.pick_import",
                json!({"path":"/tmp/model-invented"})
            ))
            .outcome,
            Outcome::ValidationError { .. }
        ));
        for id in [
            "host.canvas.render",
            "host.settings.set_package_location",
            "host.terrain_authoring.set",
            "host.terrain_authoring.close",
        ] {
            assert!(
                matches!(
                    s.prepare_native_host_request(keyed(id, json!({}))).outcome,
                    Outcome::Unavailable { .. }
                ),
                "{id}"
            );
        }
        assert!(
            matches!(s.prepare_native_host_request(InvokeRequest::new("host.file.pick_import",json!({}))).outcome,Outcome::NeedsInput {ref field,..} if field=="operation_id")
        );
        assert!(matches!(
            s.prepare_native_host_request(keyed(
                "document.project.open_blank",
                json!({"name":"Discard"})
            ))
            .outcome,
            Outcome::NeedsApproval { .. }
        ));
        assert_eq!(s.document_info().name, "native target");
        assert_eq!(s.revision(), 0);
        let stale = InvokeRequest {
            expected_revision: Some(1),
            ..keyed("host.file.pick_import", json!({}))
        };
        assert!(matches!(
            s.prepare_native_host_request(stale).outcome,
            Outcome::StaleRevision {
                expected: 1,
                actual: 0
            }
        ));
        assert!(matches!(
            s.prepare_native_host_request(keyed(
                "capability.registry.run",
                json!({"id":"capability.registry.run","arguments":{}})
            ))
            .outcome,
            Outcome::ValidationError { .. }
        ));
        assert!(
            matches!(s.prepare_native_host_request(keyed("layer.tree.list",json!({}))).outcome,Outcome::Denied {ref reason_code,..} if reason_code=="native.not_host_only")
        );
        assert!(s.take_change_events().is_empty());
    }
}
