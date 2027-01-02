use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{Session, SessionError};

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("terrain.scene.check_build", validate),
    ("terrain.scene.check_glb", check_glb),
];

fn check_glb(session: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let validation = session.validate_scene_glb(
        &args.str("scene_id")?,
        &args.str("profile_id")?,
        args.u64("expected_revision")?,
    )?;
    Ok(Reply::value(
        result_json(&validation)?,
        "Model settings checked. Review the full terrain clip before exporting.",
    ))
}

fn validate(session: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let validation = session.validate_scene_build(
        &args.str("scene_id")?,
        &args.str("profile_id")?,
        args.u64("expected_revision")?,
    )?;
    Ok(Reply::value(
        result_json(&validation)?,
        "Current profile. Verify sources with a private test build.",
    ))
}
