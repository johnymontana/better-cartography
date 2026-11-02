//! Headless and controlled local intake use the native worker's exact preparation.
use crate::{
    Session, SessionError,
    capabilities::registry::{Arguments, Handler, Reply, result_json},
    local_intake::*,
};
use carto_terrain::TerrainReadControl;
use std::path::{Path, PathBuf};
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
fn capture(
    s: &Session,
    a: &mut Arguments,
    id: uuid::Uuid,
) -> Result<LocalIntakeCapture, SessionError> {
    let path = a.str("path")?;
    let scratch = a
        .opt_str("scratch_directory")?
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let control = TerrainReadControl::new(128 << 20)?;
    s.capture_local_intake_for(Path::new(&path), &scratch, id, control, true)
}
fn describe(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let source = capture(s, a, uuid::Uuid::new_v4())?
        .inspect()?
        .finish_inspection()?;
    Ok(Reply::value(
        result_json(&source)?,
        "Inspected original dataset and sidecars",
    ))
}
fn preview(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    run(s, a, false)
}
fn import(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    run(s, a, true)
}
fn run(s: &mut Session, a: &mut Arguments, apply: bool) -> Result<Reply, SessionError> {
    let id = a.get("operation_id")?;
    let selection: LocalSelection = a.get("selection")?;
    let digest = if apply {
        Some(a.str("preview_digest")?)
    } else {
        None
    };
    if let Some(accepted) = &digest {
        s.check_terrain_write_constraints(&[], crate::constraint_edits::EditIntent::Capability)?;
        if s.local_intake_applied(id, &selection, accepted)? {
            let _path = a.str("path")?;
            let _scratch = a.opt_str("scratch_directory")?;
            return Ok(Reply::value(
                id.to_string(),
                "Local intake was already published",
            ));
        }
    }
    let prepared = capture(s, a, id)?.inspect()?.prepare(selection)?;
    match digest {
        Some(digest) => Ok(Reply::value(
            s.commit_local_intake(prepared, &digest)?.to_string(),
            "Published local intake",
        )),
        None => Ok(Reply::value(
            result_json(&prepared.finish_review()?)?,
            "Prepared selected source outputs",
        )),
    }
}
pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("data.intake.get_matrix", matrix),
    ("data.intake.list", list),
    ("data.intake.describe", describe),
    ("data.intake.preview", preview),
    ("data.intake.import", import),
];
