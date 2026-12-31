use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{Session, SessionError};

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("terrain.scene.check_kit", validate),
    ("terrain.scene_transfer.list_kit", plan),
];

fn validate(session: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let result = session.validate_scene_kit(
        &args.str("scene_id")?,
        &args.str("profile_id")?,
        args.u64("expected_revision")?,
        args.get("options")?,
    )?;
    Ok(Reply::value(
        result_json(&result)?,
        "Kit settings checked. No author approval granted.",
    ))
}

fn plan(session: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let plan = session.scene_kit_plan(
        &args.str("scene_id")?,
        &args.str("profile_id")?,
        args.u64("expected_revision")?,
        args.get("options")?,
    )?;
    Ok(Reply::value(
        result_json(&plan)?,
        "Private artist kit review",
    ))
}
