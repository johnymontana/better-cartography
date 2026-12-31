use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{Session, SessionError};

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("terrain.scene.get_appearance", get),
    ("terrain.scene.set_appearance", set),
];

fn get(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let info = s.scene_appearance(&args.str("scene_id")?)?;
    Ok(Reply::value(
        result_json(&info)?,
        "Scene appearance and water sources",
    ))
}

fn set(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let changed = s.set_scene_appearance(
        &args.str("scene_id")?,
        &args.str("palette")?,
        args.bool("shaded")?,
        args.opt_layer_id("water_layer_id")?.as_deref(),
        args.bool("water_visible")?,
        args.u64("expected_revision")?,
    )?;
    Ok(Reply::value(
        changed,
        if changed {
            "Scene appearance changed"
        } else {
            "Scene appearance unchanged"
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capabilities::conformance::assert_inspect_matches;
    use crate::invoke::{InvokeRequest, Outcome};
    use crate::terrain::test_support::terrain_session;
    use serde_json::json;

    #[test]
    fn scene_appearance_controls_are_reversible() {
        let (_dir, mut s, layer) = terrain_session();
        let id = s
            .create_terrain_scene(&layer, "Guide", None, None, s.revision())
            .unwrap()
            .scene_id;
        s.take_change_events();
        let run = s.begin_agent_run(&s.document_id().to_string()).unwrap();
        let before = s.scene_appearance(&id).unwrap();
        assert_inspect_matches(
            &mut s,
            "terrain.scene.get_appearance",
            json!({"scene_id":id}),
            result_json(&before).unwrap(),
        );
        let request = |rev| {
            InvokeRequest::new(
                "terrain.scene.set_appearance",
                json!({
                    "scene_id":id,"palette":"alpine","shaded":false,"water_visible":false,"expected_revision":rev
                }),
            )
        };
        let result = s.invoke_agent_controlled(&run, request(before.revision));
        assert!(matches!(result, Outcome::Success { .. }), "{result:?}");
        assert!(matches!(
            s.invoke_agent_controlled(&run, request(before.revision)),
            Outcome::StaleRevision { .. }
        ));
        assert!(matches!(
            s.invoke_agent_controlled(&run, request(s.revision())),
            Outcome::Unchanged { .. }
        ));
        assert_eq!(s.scene_appearance(&id).unwrap().palette, "alpine");
        s.undo().unwrap();
        assert_eq!(s.scene_appearance(&id).unwrap().palette, "original");
        s.redo().unwrap();
        assert!(!s.scene_appearance(&id).unwrap().shaded);
    }
}
