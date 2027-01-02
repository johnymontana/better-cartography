use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::scene_links::SceneLinkEdit;
use crate::{Session, SessionError};
use serde_json::json;

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("terrain.scene.list_references", list),
    ("terrain.scene.add_copy", duplicate),
    ("terrain.scene.remove", delete),
    ("terrain.scene.set_surface", rebind),
    ("terrain.scene_view.remove", remove_view),
];

fn list(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    Ok(Reply::value(
        result_json(&s.scene_references(&a.str("scene_id")?)?)?,
        "Scene references",
    ))
}

fn apply(
    s: &mut Session,
    a: &mut Arguments,
    edit: SceneLinkEdit,
    label: &str,
) -> Result<Reply, SessionError> {
    let result = s.change_scene_links(&a.str("scene_id")?, edit, a.u64("expected_revision")?)?;
    Ok(Reply::value(
        json!({"scene_id":result,"revision":s.revision()}),
        label,
    ))
}

fn duplicate(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let edit = SceneLinkEdit::Duplicate {
        name: a.str("name")?,
    };
    apply(s, a, edit, "Duplicate 3D Scene")
}
fn delete(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    apply(s, a, SceneLinkEdit::Delete, "Delete 3D Scene")
}
fn rebind(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let edit = SceneLinkEdit::Rebind {
        layer_id: a.str("layer_id")?,
    };
    apply(s, a, edit, "Rebind Scene Terrain")
}
fn remove_view(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let edit = SceneLinkEdit::RemoveView {
        view_id: a.str("view_id")?,
        replacement: a.opt_str("replacement")?,
    };
    apply(s, a, edit, "Delete Saved View")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capabilities::conformance::assert_inspect_matches;
    use crate::invoke::{InvokeRequest, Outcome};
    use crate::terrain::test_support::{import_spec, read_control, terrain_session};

    #[test]
    fn scene_links_guard_selected_consumers_and_undo() {
        let (dir, mut s, layer) = terrain_session();
        let data = s
            .snapshot_terrain_import(import_spec(&dir.path().join("dem.tif")), read_control())
            .unwrap()
            .prepare()
            .unwrap();
        let next = s.commit_terrain_import(data, "Other").unwrap().id;
        let id = s
            .create_terrain_scene(&layer, "Guide", None, None, s.revision())
            .unwrap()
            .scene_id;
        let control = s.begin_agent_run(&s.document_id().to_string()).unwrap();
        let duplicate = InvokeRequest::new(
            "terrain.scene.add_copy",
            json!({"scene_id":id,"name":"Copy","expected_revision":s.revision()}),
        );
        let outcome = s.invoke_agent_controlled(&control, duplicate.clone());
        let Outcome::Success { result, .. } = outcome else {
            panic!("{outcome:?}")
        };
        let copy = result["scene_id"].as_str().unwrap();
        assert_ne!(id, copy);
        s.take_change_events();
        assert!(matches!(s.invoke(duplicate), Outcome::StaleRevision { .. }));
        let references = s.scene_references(copy).unwrap();
        assert_eq!(references.users.len(), 2);
        assert_eq!(references.replacements[0].id, next);
        assert_inspect_matches(
            &mut s,
            "terrain.scene.list_references",
            json!({"scene_id":copy}),
            result_json(&references).unwrap(),
        );
        let rebind = InvokeRequest::new(
            "terrain.scene.set_surface",
            json!({"scene_id":copy,"layer_id":next,"expected_revision":s.revision()}),
        );
        let result = s.invoke_agent_controlled(&control, rebind);
        assert!(matches!(result, Outcome::Success { .. }), "{result:?}");
        assert_eq!(s.scene_references(&id).unwrap().layer_id, layer);
        assert_eq!(s.scene_references(copy).unwrap().layer_id, next);
        s.undo().unwrap();
        assert_eq!(s.scene_references(copy).unwrap().layer_id, layer);
        let remove = InvokeRequest::new(
            "terrain.scene.remove",
            json!({"scene_id":copy,"expected_revision":s.revision()}),
        );
        assert!(matches!(s.invoke(remove), Outcome::Success { .. }));
        assert!(s.scene_references(copy).is_err());
        assert!(s.terrain_scenes().scenes[0].source_current);
        s.undo().unwrap();
        assert_eq!(s.scene_references(copy).unwrap().users.len(), 2);
        s.set_terrain_edit_permission(false);
        assert!(
            s.change_scene_links(copy, SceneLinkEdit::Delete, s.revision())
                .is_err()
        );
    }
}
