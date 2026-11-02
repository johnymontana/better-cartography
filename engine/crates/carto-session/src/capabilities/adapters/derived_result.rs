use crate::{
    Session, SessionError,
    capabilities::registry::{Arguments, Handler, Reply, result_json},
    derived_result::*,
};
use carto_terrain::TerrainReadControl;

fn list(s: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    Ok(Reply::value(
        result_json(&s.result_summaries())?,
        "Saved analysis results",
    ))
}
fn get(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id: ResultId = a.get("result_id")?;
    let r = s
        .inspect_results()
        .into_iter()
        .find(|r| r.id == id)
        .ok_or_else(|| SessionError::Other("Unknown result ID".into()))?;
    Ok(Reply::value(
        result_json(r)?,
        "Saved recipe, inputs and outputs",
    ))
}
fn status(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let r = s
        .snapshot_result_status(a.get("result_id")?)?
        .read(&TerrainReadControl::new(256 << 20)?)?;
    Ok(Reply::value(
        result_json(&r)?,
        "Compared current inputs with the result",
    ))
}
fn estimate(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let (_, r) = s
        .snapshot_extract_inspection(a.get("source")?, a.str("key_column")?)?
        .estimate(&TerrainReadControl::new(256 << 20)?)?;
    Ok(Reply::value(
        result_json(&r)?,
        "Estimated features and source bytes",
    ))
}
fn preview(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    run(s, a, false)
}
fn apply(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    run(s, a, true)
}
fn run(s: &mut Session, args: &mut Arguments, apply: bool) -> Result<Reply, SessionError> {
    let call = invocation::ExtractCall::capture(s, args, apply, true)?;
    let (result, summary) = call.prepare()?.finish(s)?;
    Ok(Reply::value(result, summary))
}
fn sample_inspect(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let r = s
        .snapshot_point_samples(a.get("request")?)?
        .read(&TerrainReadControl::new(256 << 20)?)?;
    Ok(Reply::value(
        result_json(&r)?,
        "Read numeric raster samples",
    ))
}

fn sample_preview(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    sample(s, a, false)
}
fn sample_apply(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    sample(s, a, true)
}
fn sample(s: &mut Session, a: &mut Arguments, apply: bool) -> Result<Reply, SessionError> {
    let operation = invocation::ExtractCall::capture_samples(s, a, apply, true)?;
    let (result, summary) = operation.prepare()?.finish(s)?;
    Ok(Reply::value(result, summary))
}
pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("data.samples.query", sample_inspect),
    ("data.samples.preview", sample_preview),
    ("data.samples.apply", sample_apply),
    ("data.result.list", list),
    ("data.result.get", get),
    ("data.result.check", status),
    ("data.result.check_estimate", estimate),
    ("data.result.preview", preview),
    ("data.result.apply", apply),
];
