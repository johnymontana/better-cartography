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
fn range(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let request: RangeRequest = a.get("range")?;
    let source = capture(s, a, uuid::Uuid::new_v4())?.inspect()?;
    let data = source.preview_range(&request)?;
    source.finish_inspection()?;
    Ok(Reply::value(
        result_json(&data)?,
        "Reviewed source cells and column diagnostics",
    ))
}
fn preview(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    run(s, a, "data.intake.preview")
}
fn import(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    run(s, a, "data.intake.import")
}
fn reviewed_join(s: &mut Session, a: &mut Arguments, apply: bool) -> Result<Reply, SessionError> {
    let request: crate::joins::TableJoinRequest = a.get("request")?;
    let layer = a.str("layer_id")?;
    if layer != request.layer.to_string() {
        return Err(SessionError::Other(
            "The target layer differs from the reviewed request".into(),
        ));
    }
    // External file access must appear as its own typed path parameter in the
    // authorization surface, including for compound join requests.
    let path = a.opt_str("path")?;
    match (&request.source, path.as_deref()) {
        (crate::joins::JoinSource::File { path: source }, Some(path))
            if source == std::path::Path::new(path) => {}
        (crate::joins::JoinSource::Intake { .. }, None) => {}
        _ => {
            return Err(SessionError::Other(
                "Choose the same explicit file path or an admitted document table".into(),
            ));
        }
    }
    if apply {
        s.check_terrain_write_constraints(
            &[request.layer],
            crate::constraint_edits::EditIntent::Capability,
        )?;
    }
    let prepared = s.prepare_table_join_review(&request, TerrainReadControl::new(128 << 20)?)?;
    if apply {
        let accepted = a.str("preview_digest")?;
        let summary = s.commit_reviewed_table_join(prepared, &accepted)?;
        Ok(Reply::value(
            result_json(&summary)?,
            "Joined the reviewed source fields",
        ))
    } else {
        Ok(Reply::value(
            result_json(&prepared.review)?,
            "Audited key matches, duplicates and field names",
        ))
    }
}
fn review_join(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    reviewed_join(s, a, false)
}
fn apply_join(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    reviewed_join(s, a, true)
}
pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("data.join.preview_keys", review_join),
    ("data.join.apply_reviewed", apply_join),
    ("data.intake.get_matrix", matrix),
    ("data.intake.list", list),
    ("data.intake.describe", describe),
    ("data.intake.preview_range", range),
    ("data.intake.preview", preview),
    ("data.intake.import", import),
];
