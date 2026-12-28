use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{Outcome, Session, SessionError};
use std::path::Path;

fn describe(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let prepared = s.prepare_gpx(args.get("layer_id")?, args.get("mapping")?)?;
    let report = prepared.report();
    Ok(Reply::value(
        result_json(report)?,
        format!(
            "{} features, {} segments, {} positions. Review {} unmapped fields.",
            report.features,
            report.segments,
            report.positions,
            report.unmapped.len()
        ),
    ))
}

fn export(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let id = args.get("layer_id")?;
    let mapping = args.get("mapping")?;
    let review = args.str("review")?;
    let path = args.local_path("path")?;
    let prepared = s.prepare_gpx(id, mapping)?;
    let done = s.publish_gpx(prepared, &review, Path::new(&path))?;
    // File writes succeed without advancing the document revision.
    Ok(Reply::Outcome(Outcome::Success {
        revision: s.revision(),
        result: result_json(&done)?,
        summary: "Exported the reviewed GPX. The file is outside document Undo.".into(),
    }))
}
pub(super) const HANDLERS: &[(&str, Handler)] =
    &[("data.gpx.describe", describe), ("data.gpx.export", export)];
