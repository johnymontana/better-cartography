use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::scene_view::SceneViewSummary;
use crate::{Session, SessionError};
use carto_core::scene_view::ViewEdit;

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("terrain.scene_view.list", list),
    ("terrain.scene_view.save", save),
    ("terrain.scene_view.add_copy", duplicate),
    ("terrain.scene_view.rename", rename),
    ("terrain.scene_view.set", update),
    ("terrain.scene_view.revert", reset),
    ("terrain.scene_view.set_default", make_default),
    ("terrain.scene_view.set_lock", lock),
];

fn list(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    Ok(Reply::value(
        result_json(&s.scene_views(&a.str("scene_id")?)?)?,
        "Saved 3D views",
    ))
}

fn apply(s: &mut Session, a: &mut Arguments, edit: ViewEdit) -> Result<Reply, SessionError> {
    let scene = a.str("scene_id")?;
    let label = edit.label();
    let changed = s.edit_scene_view(&scene, edit, a.u64("expected_revision")?)?;
    Ok(Reply::value(
        result_json(&s.scene_views(&scene)?)?,
        if changed.is_some() {
            label
        } else {
            "View unchanged"
        },
    ))
}

fn save(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let edit = ViewEdit::Save {
        name: a.str("name")?,
        pose: a.get("pose")?,
    };
    apply(s, a, edit)
}

fn duplicate(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let edit = ViewEdit::Duplicate {
        id: SceneViewSummary::parse_id(&a.str("view_id")?)?,
        name: a.str("name")?,
    };
    apply(s, a, edit)
}

fn rename(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let edit = ViewEdit::Rename {
        id: SceneViewSummary::parse_id(&a.str("view_id")?)?,
        name: a.str("name")?,
    };
    apply(s, a, edit)
}

fn update(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let edit = ViewEdit::Update {
        id: SceneViewSummary::parse_id(&a.str("view_id")?)?,
        pose: a.get("pose")?,
    };
    apply(s, a, edit)
}

fn reset(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let edit = ViewEdit::Reset {
        id: SceneViewSummary::parse_id(&a.str("view_id")?)?,
    };
    apply(s, a, edit)
}

fn make_default(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let edit = ViewEdit::MakeDefault {
        id: SceneViewSummary::parse_id(&a.str("view_id")?)?,
    };
    apply(s, a, edit)
}

fn lock(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let edit = ViewEdit::Lock {
        id: SceneViewSummary::parse_id(&a.str("view_id")?)?,
        locked: a.bool("locked")?,
    };
    apply(s, a, edit)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capabilities::conformance::assert_inspect_matches;
    use crate::invoke::{InvokeRequest, Outcome};
    use crate::terrain::test_support::terrain_session;
    use serde_json::{Value, json};

    fn pose(heading: f64) -> Value {
        json!({"camera":{"target_e_m":2_600_055.,"target_n_m":1_199_950.,"target_h_m":15.,
            "heading_deg":heading,"depression_deg":25.,"pivot_m":0.,"exaggeration":1.5,"width_m":300.},
            "show_colors":true})
    }

    #[test]
    fn saved_views_check_history_permissions_and_consumers() {
        let (_dir, mut s, layer) = terrain_session();
        let scene = s
            .create_terrain_scene(&layer, "Guide", None, None, s.revision())
            .unwrap()
            .scene_id;
        let control = s.begin_agent_run(&s.document_id().to_string()).unwrap();
        let request = |verb: &str, revision: u64, mut args: Value| {
            args["scene_id"] = json!(scene);
            args["expected_revision"] = json!(revision);
            InvokeRequest::new(format!("terrain.scene_view.{verb}"), args)
        };
        let start = s.revision();
        let save = request("save", start, json!({"name":"Valley","pose":pose(90.)}));
        assert!(matches!(
            s.invoke_agent_controlled(&control, save.clone()),
            Outcome::Success { .. }
        ));
        s.take_change_events();
        assert!(matches!(s.invoke(save), Outcome::StaleRevision { .. }));
        let c = s.scene_views(&scene).unwrap();
        assert_inspect_matches(
            &mut s,
            "terrain.scene_view.list",
            json!({"scene_id":scene}),
            result_json(&c).unwrap(),
        );
        assert!(c.views[0].is_default);
        assert_eq!(c.views[0].consumers[0].id, scene);
        let valley = &c.views[0].view_id;
        let mut action = |verb: &str, args: Value| {
            let result = s.invoke(request(verb, s.revision(), args));
            assert!(matches!(result, Outcome::Success { .. }), "{result:?}");
        };
        action("add_copy", json!({"view_id":valley,"name":"Opposite"}));
        action("rename", json!({"view_id":valley,"name":"East"}));
        action("set", json!({"view_id":valley,"pose":pose(270.)}));
        action("revert", json!({"view_id":valley}));
        let c = s.scene_views(&scene).unwrap();
        assert_eq!(c.views[0].pose, c.views[1].pose);
        assert_eq!(c.views[1].revision, 1);
        let other = &c.views[1].view_id;
        assert!(matches!(
            s.invoke(request(
                "set_default",
                s.revision(),
                json!({"view_id":other})
            )),
            Outcome::Success { .. }
        ));
        let changed = s.scene_views(&scene).unwrap();
        assert!(changed.views[0].consumers.is_empty() && changed.views[1].is_default);
        s.undo().unwrap();
        assert_eq!(s.scene_views(&scene).unwrap().views, c.views);
        s.redo().unwrap();
        assert!(matches!(
            s.invoke(request(
                "set_lock",
                s.revision(),
                json!({"view_id":valley,"locked":true})
            )),
            Outcome::Success { .. }
        ));
        let locked = s.scene_views(&scene).unwrap();
        for op in [
            request(
                "set_lock",
                locked.revision,
                json!({"view_id":valley,"locked":false}),
            ),
            request(
                "set",
                locked.revision,
                json!({"view_id":valley,"pose":pose(42.)}),
            ),
            request(
                "rename",
                locked.revision,
                json!({"view_id":valley,"name":"Late"}),
            ),
        ] {
            assert!(matches!(
                s.invoke_agent_controlled(&control, op),
                Outcome::ValidationError { .. }
            ));
        }
        assert_eq!(s.scene_views(&scene).unwrap(), locked);
        s.set_terrain_edit_permission(false);
        assert!(matches!(
            s.invoke(request("revert", s.revision(), json!({"view_id":other}))),
            Outcome::Denied { .. }
        ));
    }
}
