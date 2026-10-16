//! Private history data belongs to the configured local Swift runtime, shared
//! by native and headless hosts. Standalone Rust/CLI never invents that data.
use super::super::registry::{Arguments, Handler, Reply};
use crate::{Outcome, Session, SessionError};

fn runtime(_: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    Ok(Reply::Outcome(Outcome::NeedsInput {
        field: "history_host_runtime".into(),
        question: "This operation requires the bound document's private local conversation runtime"
            .into(),
    }))
}
fn list(session: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    args.opt_u64("offset")?;
    args.opt_u64("limit")?;
    runtime(session, args)
}
fn export(session: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    args.str("conversation_id")?;
    args.str("path")?;
    runtime(session, args)
}
fn remove(session: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    args.opt_str("conversation_id")?;
    runtime(session, args)
}
fn diagnostics(session: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    args.str("path")?;
    runtime(session, args)
}
fn retention(session: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    args.opt_u64("days")?;
    runtime(session, args)
}
pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("agent.history.list", list),
    ("agent.history.export", export),
    ("agent.history.remove", remove),
    ("agent.diagnostics.export", diagnostics),
    ("agent.retention.set", retention),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::InvokeRequest;
    use serde_json::json;

    #[test]
    fn history_typed_adapters_validate_and_refuse_standalone_runtime() {
        let mut session = Session::new("History host");
        assert!(
            matches!(session.invoke(InvokeRequest::new("agent.history.list", json!({}))),
            Outcome::NeedsInput { ref field, .. } if field == "history_host_runtime")
        );
        for (id, arguments) in [
            ("agent.history.list", json!({"offset":-1})),
            ("agent.history.list", json!({"limit":0})),
            ("agent.history.list", json!({"limit":51})),
            ("agent.retention.set", json!({"days":-1})),
            ("agent.retention.set", json!({"days":u64::MAX})),
            ("agent.history.export", json!({"path":"/tmp/owned.json"})),
            ("agent.diagnostics.export", json!({"path":42})),
            (
                "agent.history.remove",
                json!({"document_id":uuid::Uuid::new_v4()}),
            ),
        ] {
            let outcome = session.invoke(InvokeRequest::new(id, arguments));
            assert!(
                matches!(outcome, Outcome::ValidationError { .. }),
                "{id}: {}",
                outcome.to_json()
            );
        }
    }
}
