use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{PrintReview, Session, SessionError, Started};
use std::path::PathBuf;

fn list(s: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    Ok(Reply::value(
        result_json(&s.export_preset_list())?,
        "Document export presets",
    ))
}
fn set(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let name = a.str("name")?;
    let revision = a.get("expected_revision")?;
    let preset = a.opt("preset")?;
    Ok(Reply::value(
        s.set_export_preset(revision, name, preset)?,
        "Updated document export presets",
    ))
}
fn review(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    Ok(Reply::value(
        result_json(&s.review_export_preset(&a.str("name")?)?)?,
        "Reviewed print settings, resources and output conditions",
    ))
}
fn run(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let name = a.str("name")?;
    let path = PathBuf::from(a.str("path")?);
    let manifest = PathBuf::from(a.str("manifest_path")?);
    let review: Option<PrintReview> = a.opt("review")?;
    let request = super::data::job_request(a);
    if !path.is_absolute() || manifest != crate::manifest_path(&path)? {
        return Err(a.refuse(
            "manifest_path",
            "destination",
            "Choose both the absolute output and its adjacent .manifest.json file.".into(),
        ));
    }
    if let Some(record) = s.existing_job(&request) {
        return Ok(Reply::Outcome(super::data::existing(s, &record)));
    }
    let prepared = s.prepare_reviewed_export(&name, review.as_ref())?;
    match prepared.run(&s.jobs(), request, &path, &mut |_| true, &|| false)? {
        Started::New(result) => Ok(Reply::value(
            result_json(&result)?,
            "Published the reviewed print export and its manifest",
        )),
        Started::Existing(record) => Ok(Reply::Outcome(super::data::existing(s, &record))),
    }
}
pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("export.preset.list", list),
    ("export.preset.set", set),
    ("export.preset.check", review),
    ("export.preset.run", run),
];
