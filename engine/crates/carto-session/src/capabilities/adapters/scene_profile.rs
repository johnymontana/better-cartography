use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{Session, SessionError};
use serde_json::json;

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("terrain.scene_profile.list", list),
    ("terrain.scene_profile.check", validate),
    ("terrain.scene_profile.set", set),
];
fn list(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    Ok(Reply::value(
        result_json(&s.scene_profiles(&a.str("scene_id")?)?)?,
        "Scene publishing profiles",
    ))
}
fn validate(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let result = s.resolve_scene_profile(
        &a.str("scene_id")?,
        &a.str("profile_id")?,
        a.u64("expected_revision")?,
    )?;
    Ok(Reply::value(
        result_json(&result)?,
        "Profile inputs reviewed",
    ))
}
fn set(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = s.edit_scene_profile(
        &a.str("scene_id")?,
        a.get("edit")?,
        a.u64("expected_revision")?,
    )?;
    Ok(Reply::value(
        json!({"revision":s.revision(),"profile_id":id}),
        "Edit scene publishing profile",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capabilities::conformance::assert_inspect_matches;
    use crate::invoke::{InvokeRequest, Outcome};
    use crate::terrain::test_support::terrain_session;
    #[test]
    fn profile_choices_are_reversible() {
        let (_dir, mut s, layer) = terrain_session();
        let scene = s
            .create_terrain_scene(&layer, "Guide", None, None, s.revision())
            .unwrap()
            .scene_id;
        let initial = s.scene_profiles(&scene).unwrap();
        let settings = json!({"version":1,"target":"model","units":"metres","clip":initial.clip,"height_factor":1.0,"pivot_m":0.0,"quality":"draft","byte_limit":1_000_000,"triangle_limit":4000,"layers":[{"layer_id":layer,"required":true,"mode":"preserve"}]});
        let control = s.begin_agent_run(&s.document_id().to_string()).unwrap();
        let add = InvokeRequest::new(
            "terrain.scene_profile.set",
            json!({"scene_id":scene,"expected_revision":s.revision(),"edit":{"action":"create","name":"Blender","settings":settings}}),
        );
        let result = s.invoke_agent_controlled(&control, add.clone());
        let Outcome::Success { result, .. } = result else {
            panic!("{result:?}")
        };
        let id = result["profile_id"].as_str().unwrap();
        s.take_change_events();
        assert!(matches!(s.invoke(add), Outcome::StaleRevision { .. }));
        let catalog = s.scene_profiles(&scene).unwrap();
        assert!(!catalog.profiles[0].stale);
        assert_inspect_matches(
            &mut s,
            "terrain.scene_profile.list",
            json!({"scene_id":scene}),
            result_json(&catalog).unwrap(),
        );
        let resolved = s
            .resolve_scene_profile(&scene, id, catalog.revision)
            .unwrap();
        assert_inspect_matches(
            &mut s,
            "terrain.scene_profile.check",
            json!({"scene_id":scene,"profile_id":id,"expected_revision":catalog.revision}),
            result_json(&resolved).unwrap(),
        );
        s.undo().unwrap();
        assert!(s.scene_profiles(&scene).unwrap().profiles.is_empty());
        s.redo().unwrap();
        assert_eq!(
            s.resolve_scene_profile(&scene, id, s.revision())
                .unwrap()
                .fingerprint,
            resolved.fingerprint
        );
    }
}
