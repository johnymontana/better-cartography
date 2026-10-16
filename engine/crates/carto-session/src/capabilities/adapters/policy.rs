//! `capability.policy.check` (#322): "preview this" for one call.

use serde_json::json;

use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::invoke::InvokeRequest;
use crate::policy::Decision;
use crate::{Session, SessionError};

/// The policy's decision for the call, which is never staged or run;
/// an unknown, unavailable or invalid call is its
/// `invoke` outcome.
fn check(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let id = args.str("id")?;
    let arguments = args.json("arguments").unwrap_or_else(|| json!({}));
    let expected_revision = args.opt_u64("expected_revision")?;
    let request = InvokeRequest {
        expected_revision,
        ..InvokeRequest::new(id, arguments)
    };
    Ok(match s.policy_check_in(&request, args.registry) {
        Ok(decision) => {
            let summary = match &decision {
                Decision::Allow => "Allowed".to_string(),
                Decision::NeedsApproval { reason_code, .. } => {
                    format!("Needs the user's approval ({reason_code})")
                }
                Decision::Deny { reason_code } => format!("Refused ({reason_code})"),
            };
            Reply::value(result_json(&decision)?, summary)
        }
        Err(outcome) => Reply::Outcome(outcome),
    })
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[("capability.policy.check", check)];

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::capabilities::conformance::{self, assert_inspect_matches};
    use crate::capabilities::registry::result_json;
    use crate::invoke::{InvokeRequest, Outcome};
    use crate::policy::{ApprovalBinding, Decision};

    /// The check answers what `invoke` would do, without staging approval
    /// or running the operation.
    #[test]
    fn capability_policy_check_previews_without_running() {
        let (mut s, _dir, layer) = conformance::session_with_layer();
        let lock = json!({"layer_id": layer, "locked": true});
        let args = json!({"id": "layer.lock.set", "arguments": lock, "expected_revision": 1});
        let mut request = InvokeRequest::new("layer.lock.set", lock.clone());
        request.expected_revision = Some(1);
        let id = ApprovalBinding::of(
            crate::capabilities::find("layer.lock.set").unwrap(),
            &request,
        )
        .id();
        let direct = result_json(&Decision::NeedsApproval {
            approval_id: id.clone(),
            effect: crate::capabilities::Effect::ReversibleEdit,
            reason_code: "policy.protection_change".into(),
            targets: vec![layer.clone()],
            destination: None,
            estimated_bytes: None,
        })
        .unwrap();
        assert_inspect_matches(&mut s, "capability.policy.check", args.clone(), direct);
        assert!(!s.list_layers()[0].locked, "nothing ran");
        assert!(
            s.pending_approvals().is_empty(),
            "inspection grants no pending decision"
        );
        assert!(s.grant_approval(&id).is_err());
        // A read is allowed as asked.
        assert_inspect_matches(
            &mut s,
            "capability.policy.check",
            json!({"id": "layer.tree.list", "arguments": {}}),
            json!({"decision": "allow"}),
        );
        // An invalid call is its invoke outcome.
        let outcome = s.invoke(InvokeRequest::new(
            "capability.policy.check",
            json!({"id": "layer.lock.set", "arguments": {"layer_id": layer}}),
        ));
        assert_eq!(outcome.name(), "validation_error", "{}", outcome.to_json());
        let outcome = s.invoke(InvokeRequest::new(
            "capability.policy.check",
            json!({"id": "nope.nope.get", "arguments": {}}),
        ));
        assert_eq!(outcome.name(), "validation_error", "{}", outcome.to_json());
        conformance::assert_reads_every_argument(&mut s, "capability.policy.check", args);
        assert!(matches!(
            s.invoke(InvokeRequest::new("layer.tree.list", json!({}))),
            Outcome::Success { .. }
        ));
    }
}
