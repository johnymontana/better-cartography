//! Narrow native-host preparation (#629). Schema and policy remain in Rust;
//! no host-only operation is executed here and no user/file consent is invented.
use serde::Serialize;
use serde_json::Value;
use crate::capabilities::{self, Availability};
use crate::capabilities::registry::{self, Registry};
use crate::invoke::{InvokeRequest, Outcome};
use crate::Session;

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
    /// Check one native-only row without weakening its ordinary availability.
    /// Trusted Swift dispatch owns the actual user decision and AppKit action.
    /// This entry is excluded from manifest tools.
    pub fn prepare_native_host_request(&mut self, mut request: InvokeRequest) -> NativeHostPreparation {
        let outcome = self.check_native_host_request(&mut request);
        NativeHostPreparation { document_id: self.document_id().to_string(), revision: self.revision(), request, outcome }
    }
    fn check_native_host_request(&mut self, request: &mut InvokeRequest) -> Outcome {
        let Some(row) = capabilities::find(&request.operation_id) else {
            return Outcome::problem("/operation_id", "unknown_operation", "No native host operation has that ID");
        };
        if row.availability != Availability::HostOnly {
            return Outcome::Denied { reason_code: "native.not_host_only".into(), scope: row.id.into() };
        }
        // These are internal host synchronization/render entry points. Model
        // requests cannot impersonate native package locations or OS write state.
        if matches!(row.id, "host.canvas.render" | "host.settings.set_package_location" | "host.terrain_authoring.set" | "host.terrain_authoring.close") {
            return Outcome::Unavailable { state: "host-only".into(), owner: None, milestone: None };
        }
        let mut arguments = match registry::validate_in(row, &request.arguments, Registry::PRODUCTION) {
            Ok(arguments) => arguments,
            Err(problems) => return Outcome::validation(problems),
        };
        arguments.set_idempotency_key(request.idempotency_key.clone());
        arguments.set_approval_id(request.approval_id.clone());
        request.arguments = Value::Object(arguments.values().clone());
        if let Some(outcome) = crate::policy::gate(self, row, request, &arguments) { return outcome; }
        if let Err(error) = self.check_revision(request.expected_revision) {
            return crate::invoke::outcome_of_error(row, &request.arguments, error);
        }
        if request.idempotency_key.as_deref().is_none_or(str::is_empty) {
            return Outcome::NeedsInput { field: "operation_id".into(), question: "A native host action needs a stable operation key before it can be prepared".into() };
        }
        Outcome::NeedsInput { field: "native_host_action".into(), question: format!("{} Target document {}.", row.summary, self.document_id()) }
    }
}
