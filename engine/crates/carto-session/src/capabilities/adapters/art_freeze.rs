use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{Session, SessionError};

fn preview(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let report = s.freeze_prepare(a.get("request")?)?;
    let summary = format!(
        "{} feature(s), {} label(s), {} blocker(s)",
        report.feature_count,
        report.labels,
        report.unavailable.len()
    );
    Ok(Reply::value(result_json(&report)?, summary))
}

fn apply(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let result = s.freeze_apply(&a.get("report")?)?;
    Ok(Reply::value(
        result_json(&result)?,
        format!("Added frozen artwork group {}", result.group),
    ))
}

pub(super) const HANDLERS: &[(&str, Handler)] =
    &[("art.freeze.preview", preview), ("art.freeze.apply", apply)];
