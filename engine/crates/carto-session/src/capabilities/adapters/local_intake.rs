//! Headless and controlled local intake use the native worker's exact preparation.
use crate::local_intake::invocation::IntakeCall;
use crate::{
    Session, SessionError,
    capabilities::registry::{Arguments, Handler, Reply, result_json},
    local_intake::*,
};
fn matrix(_: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    Ok(Reply::value(
        result_json(&intake_matrix())?,
        "Installed local intake adapters",
    ))
}
fn list(s: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    Ok(Reply::value(
        result_json(&s.inspect_local_intakes())?,
        "Original local data in this document",
    ))
}
fn run(s: &mut Session, a: &mut Arguments, operation: &'static str) -> Result<Reply, SessionError> {
    let completion = IntakeCall::capture(s, a, operation, true)?.prepare()?;
    let (value, summary) = completion.finish(s)?;
    Ok(Reply::value(value, summary))
}
fn describe(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    run(s, a, "data.intake.describe")
}
fn preview(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    run(s, a, "data.intake.preview")
}
fn import(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    run(s, a, "data.intake.import")
}
pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("data.intake.get_matrix", matrix),
    ("data.intake.list", list),
    ("data.intake.describe", describe),
    ("data.intake.preview", preview),
    ("data.intake.import", import),
];
