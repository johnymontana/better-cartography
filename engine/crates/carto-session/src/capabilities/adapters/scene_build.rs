use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{Session, SessionError};

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("terrain.scene.check_build", validate),
    ("terrain.scene.check_glb", check_glb),
    ("terrain.scene.check_material", check_material),
];

pub(super) fn material(
    args: &mut Arguments,
) -> Result<crate::scene_glb::GlbMaterial, SessionError> {
    args.str("material")?
        .parse()
        .map_err(|e| crate::terrain_source::problem("/material", "invalid", e))
}

fn check_material(session: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let validation = session.validate_scene_material(
        &args.str("scene_id")?,
        &args.str("profile_id")?,
        args.u64("expected_revision")?,
        material(args)?,
    )?;
    Ok(Reply::value(
        result_json(&validation)?,
        "Material settings checked. No author approval granted.",
    ))
}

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
