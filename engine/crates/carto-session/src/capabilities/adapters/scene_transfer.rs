use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{Session, SessionError};

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("terrain.scene_transfer.list", list),
    ("terrain.scene_transfer.list_material", list_material),
];

fn list_material(session: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let plan = session.scene_material_plan(
        &args.str("scene_id")?,
        &args.str("profile_id")?,
        args.u64("expected_revision")?,
        super::scene_build::material(args)?,
    )?;
    Ok(Reply::value(
        result_json(&plan)?,
        "Private GLB material review",
    ))
}

fn list(session: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let plan = session.scene_transfer_plan(
        &args.str("scene_id")?,
        &args.str("profile_id")?,
        args.u64("expected_revision")?,
    )?;
    Ok(Reply::value(
        result_json(&plan)?,
        "Private scene transfer review",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        capabilities::conformance::assert_inspect_matches, scene_profile::ProfileEdit,
        terrain::test_support::terrain_session,
    };
    use serde_json::json;

    #[test]
    fn transfer_review_is_local_and_requires_author_consent() {
        let (_dir, mut session, layer) = terrain_session();
        let scene = session
            .create_terrain_scene(&layer, "Guide", None, None, session.revision())
            .unwrap()
            .scene_id;
        let initial = session.scene_profiles(&scene).unwrap();
        let settings = serde_json::from_value(json!({
            "version":1,"target":"model","units":"metres","clip":initial.clip,
            "height_factor":1.0,"pivot_m":0.0,"quality":"draft","byte_limit":1_000_000,
            "triangle_limit":4000,"layers":[{"layer_id":layer,"required":true,"mode":"preserve"}]
        }))
        .unwrap();
        let id = session
            .edit_scene_profile(
                &scene,
                ProfileEdit::Create {
                    name: "Render".into(),
                    settings,
                },
                session.revision(),
            )
            .unwrap()
            .unwrap();
        let id = id.to_string();
        session.take_change_events();
        let revision = session.revision();
        let plan = session.scene_transfer_plan(&scene, &id, revision).unwrap();
        let args = json!({"scene_id":scene,"profile_id":id,"expected_revision":revision});
        assert_inspect_matches(
            &mut session,
            "terrain.scene_transfer.list",
            args,
            result_json(&plan).unwrap(),
        );
        assert!(
            session
                .authorize_scene_transfer(&scene, &id, revision, &plan.template)
                .is_err()
        );
        assert_eq!(session.revision(), revision);
        session.undo().unwrap();
        assert!(session.scene_transfer_plan(&scene, &id, revision).is_err());
    }
}
