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
fn geometry_inspect(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let table = s.snapshot_extract_table(a.get("source")?)?;
    let report = table.inspect_geometry(
        &a.str("key_column")?,
        a.opt_f64("coverage_gap_width")?,
        &TerrainReadControl::new(256 << 20)?,
    )?;
    Ok(Reply::value(
        result_json(&report)?,
        "Inspected individual geometries and requested coverage",
    ))
}
fn locate(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    s.locate_geometry_finding(a.get("source")?, a.get("revision")?, a.get("location")?)?;
    Ok(Reply::value(
        serde_json::Value::Null,
        "Framed the diagnostic location",
    ))
}
fn preview(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    run(s, a, "data.result.preview")
}
fn apply(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    run(s, a, "data.result.apply")
}
fn repair_preview(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    run(s, a, "data.geometry.preview_repair")
}
fn repair_apply(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    run(s, a, "data.geometry.apply_repair")
}
fn run(s: &mut Session, args: &mut Arguments, operation: &str) -> Result<Reply, SessionError> {
    let call = invocation::ExtractCall::capture(s, args, operation, true)?;
    let (result, label) = call.prepare()?.finish(s)?;
    Ok(Reply::value(result, label))
}
fn geographic_list(s: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    Ok(Reply::value(
        result_json(&s.geographic_forks())?,
        "Editable geographic layers",
    ))
}
fn geographic(s: &mut Session, a: &mut Arguments, row: &str) -> Result<Reply, SessionError> {
    let (value, label) = crate::geographic_fork::invocation::Call::capture(s, a, row)?
        .prepare()?
        .finish(s)?;
    Ok(Reply::value(value, label))
}
fn geographic_inspect(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    geographic(s, a, "data.geographic.get")
}
fn geographic_preview(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    geographic(s, a, "data.geographic.preview")
}
fn geographic_apply(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    geographic(s, a, "data.geographic.apply")
}
pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("data.geographic.list", geographic_list),
    ("data.geographic.get", geographic_inspect),
    ("data.geographic.preview", geographic_preview),
    ("data.geographic.apply", geographic_apply),
    ("data.geometry.check", geometry_inspect),
    ("data.geometry.set_view", locate),
    ("data.geometry.preview_repair", repair_preview),
    ("data.geometry.apply_repair", repair_apply),
    ("data.result.list", list),
    ("data.result.get", get),
    ("data.result.check", status),
    ("data.result.check_estimate", estimate),
    ("data.result.preview", preview),
    ("data.result.apply", apply),
];
