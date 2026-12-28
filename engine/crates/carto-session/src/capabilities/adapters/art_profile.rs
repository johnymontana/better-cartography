use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{Session, SessionError};
fn preview(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let r = s.profile_preview(a.get("request")?)?;
    Ok(Reply::value(
        result_json(&r)?,
        format!(
            "{:.1} m, {} parts, {} missing samples",
            r.metrics.length_m, r.metrics.segments, r.metrics.missing
        ),
    ))
}
fn describe(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let r = s.profile_describe(a.get("art_id")?)?;
    Ok(Reply::value(
        result_json(&r)?,
        format!("Saved profile of {:.1} m", r.metrics.length_m),
    ))
}
fn apply(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = s.profile_apply(a.get("report")?)?;
    Ok(Reply::value(
        result_json(&id)?,
        format!("Linked profile group {id}"),
    ))
}
fn detach(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let done = s.detach_profile(a.get("art_id")?, a.u64("revision")?)?;
    Ok(Reply::value(
        result_json(&done)?,
        "Kept the editable group and detached its route profile",
    ))
}
pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("art.route_profile.describe", describe),
    ("art.route_profile.preview", preview),
    ("art.route_profile.apply", apply),
    ("art.route_profile.remove_binding", detach),
];
