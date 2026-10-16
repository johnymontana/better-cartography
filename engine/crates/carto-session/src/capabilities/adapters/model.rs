//! Model data belongs to the configured local Swift runtime. Standalone engine
//! invocation validates/gates the same rows and truthfully requests that runtime.
use super::super::registry::{Arguments, Handler, Reply};
use crate::{Outcome, Session, SessionError};

fn catalog(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    a.opt_u64("offset")?;
    a.opt_u64("limit")?;
    runtime(s, a)
}
fn runtime(_: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    Ok(Reply::Outcome(Outcome::NeedsInput {
        field: "model_host_runtime".into(),
        question: "This operation requires the configured local model-management runtime".into(),
    }))
}
fn profile(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    a.str("profile_id")?;
    runtime(s, a)
}
fn verify(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    a.str("repo")?;
    runtime(s, a)
}
pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("model.catalog.list", catalog),
    ("model.profile.get", runtime),
    ("model.profile.set", profile),
    ("model.provider.list", runtime),
    ("model.weights.verify", verify),
];
