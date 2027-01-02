use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{Session, SessionError};
pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("terrain.scene_feature.get_match", review),
    ("terrain.scene_feature.set_link", apply),
];
fn review(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let proposal = s.review_scene_repair(&a.str("scene_id")?, a.get("request")?)?;
    Ok(Reply::value(
        result_json(&proposal)?,
        "Review scene feature",
    ))
}
fn apply(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let changed = s.apply_scene_repair(
        &a.str("scene_id")?,
        a.get("request")?,
        &a.str("signature")?,
        a.u64("expected_revision")?,
    )?;
    Ok(Reply::value(
        serde_json::json!({"changed":changed,"revision":s.revision()}),
        "Repair scene feature",
    ))
}
