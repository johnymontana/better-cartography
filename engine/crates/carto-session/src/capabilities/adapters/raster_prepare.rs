//! One typed request for native and agent. The export path is a separate
//! file-write argument, never embedded in a recipe or preview.
use super::derived::controlled;
use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{Outcome, Session, SessionError};
use std::path::Path;

fn info(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let input = s.raster_input(args.get("layer_id")?)?;
    Ok(Reply::value(
        result_json(&input)?,
        format!("{} bands in EPSG:{}", input.bands.len(), input.epsg),
    ))
}
fn list(s: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    let rows = controlled(s, |s, stop| s.raster_review().inspect(&stop))?;
    Ok(Reply::value(
        result_json(&rows)?,
        format!("{} prepared rasters", rows.len()),
    ))
}
fn describe(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let estimate = s.raster_estimate(args.get("request")?)?;
    Ok(Reply::value(
        result_json(&estimate)?,
        format!("Estimated {} temporary bytes", estimate.temporary_bytes),
    ))
}
fn preview(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let report = controlled(s, |s, stop| s.raster_preview(args.get("request")?, stop))?;
    Ok(Reply::value(
        result_json(&report)?,
        format!(
            "{} valid cells, {} rounded samples",
            report.recipe.valid_pixels, report.recipe.rounded_samples
        ),
    ))
}
fn apply(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let id = controlled(s, |s, stop| s.raster_apply(args.get("report")?, stop))?;
    Ok(Reply::value(
        result_json(&id)?,
        format!("Added raster {id}"),
    ))
}
fn export(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let id = args.get("layer_id")?;
    let path = args.local_path("path")?;
    let done = s.export_prepared_raster(id, Path::new(&path))?;
    // File writes succeed without advancing the document revision.
    Ok(Reply::Outcome(Outcome::Success {
        revision: s.revision(),
        result: result_json(&done)?,
        summary: "Exported the reviewed GeoTIFF. The file is outside document Undo.".into(),
    }))
}
pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("data.raster.get", info),
    ("data.raster.list", list),
    ("data.raster.describe", describe),
    ("data.raster.preview", preview),
    ("data.raster.apply", apply),
    ("data.raster.export", export),
];
