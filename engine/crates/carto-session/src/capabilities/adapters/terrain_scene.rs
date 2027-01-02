use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{Session, SessionError};

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("terrain.scene.list", list),
    ("terrain.scene.preview", preview),
    ("terrain.scene.get_surface", surface),
    ("terrain.scene.add", add),
    ("terrain.scene.rename", rename),
];

fn preview(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    use super::terrain::{existing, request_of};
    use crate::scene_surface::{PREVIEW_HEIGHT, PREVIEW_WIDTH, PreviewPose};
    let id = a.str("scene_id")?;
    let pixel = match (a.opt::<u32>("pick_x")?, a.opt::<u32>("pick_y")?) {
        (Some(x), Some(y)) => Some((x, y)),
        (None, None) => None,
        _ => {
            return Err(a.refuse(
                "pick_x",
                "missing_target",
                "Provide both pixel coordinates.".into(),
            ));
        }
    };
    let tilted = a.opt_bool("tilted")?;
    let camera = a.opt("camera")?;
    let pose = if let Some(view) = a.opt_str("view_id")? {
        if tilted.is_some() || camera.is_some() {
            return Err(a.refuse(
                "view_id",
                "conflict",
                "Choose a saved view without a camera or tilt preset.".into(),
            ));
        }
        PreviewPose::View(s.scene_views(&id)?.saved_pose(&view)?)
    } else if let Some(camera) = camera {
        if tilted.is_some() {
            return Err(a.refuse(
                "tilted",
                "conflict",
                "Choose either a camera or the tilt preset.".into(),
            ));
        }
        PreviewPose::Custom(camera)
    } else if tilted.unwrap_or(false) {
        PreviewPose::Tilted
    } else {
        PreviewPose::Overhead
    };
    let rev = a.u64("expected_revision")?;
    let (job, frame) = match s.preview_scene_job(&id, pose, rev, request_of(a))? {
        crate::Started::Existing(record) => return existing(&record),
        crate::Started::New(result) => result,
    };
    let image = &frame.image;
    Ok(Reply::value(
        serde_json::json!({
            "job_id":job.as_str(), "scene_id":id, "revision":rev,
            "width":PREVIEW_WIDTH,"height":PREVIEW_HEIGHT,"camera":frame.camera,
            "hit":pixel.and_then(|(x,y)|image.pick(x,y)),
            "spacing_m":image.spacing_m,"focus_spacing_m":image.focus_spacing_m,
            "render_micros":image.render_micros,
            "reserved_bytes":image.reserved_bytes,
            "triangles":image.triangles(),"backend":image.backend(),"warning":image.warning(),
        }),
        format!(
            "{} triangles at {}°",
            image.triangles(),
            frame.camera.depression_deg
        ),
    ))
}

fn surface(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    use super::terrain::{existing, request_of};
    use crate::scene_surface::SceneWindow;
    let id = a.str("scene_id")?;
    let window = match (a.opt::<u32>("x")?, a.opt::<u32>("y")?) {
        (Some(x), Some(y)) => Some(SceneWindow {
            x,
            y,
            width: 1,
            height: 1,
        }),
        (None, None) => None,
        _ => return Err(a.refuse("x", "missing_target", "Specify both grid indices.".into())),
    };
    let rev = a.u64("expected_revision")?;
    let (job, grid) = match s.inspect_scene_surface_job(&id, window, rev, request_of(a))? {
        crate::Started::Existing(record) => return existing(&record),
        crate::Started::New(result) => result,
    };
    let mut heights = grid.heights_m.iter().flatten().copied();
    let range = heights
        .next()
        .map(|h| heights.fold([h, h], |[lo, hi], v| [lo.min(v), hi.max(v)]));
    Ok(Reply::value(
        serde_json::json!({
            "job_id":job.as_str(), "scene_id":id, "revision":rev, "generation":grid.generation,
            "grid_crs":grid.grid_crs,"datum":grid.datum,"resolution_m":grid.resolution_m,
            "x":grid.x, "y":grid.y, "easting_m":grid.easting_m,"northing_m":grid.northing_m,
            "stride":grid.stride,"width":grid.width,"height":grid.height,"valid_count":grid.valid_count,
            "range_m":range,"elevation_m":if window.is_some(){grid.heights_m[0]}else{None}
        }),
        format!("{} valid elevation samples", grid.valid_count),
    ))
}

fn list(s: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    Ok(Reply::value(
        result_json(&s.terrain_scenes())?,
        "3D scenes and terrain sources",
    ))
}

fn add(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let scene = s.create_terrain_scene(
        &args.layer_id("layer_id")?,
        &args.str("name")?,
        args.opt("crop")?,
        args.opt_f64("style_scale_denominator")?,
        args.u64("expected_revision")?,
    )?;
    Ok(Reply::value(result_json(&scene)?, "3D scene created"))
}

fn rename(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let changed = s.rename_terrain_scene(
        &args.str("scene_id")?,
        &args.str("name")?,
        args.u64("expected_revision")?,
    )?;
    Ok(Reply::value(
        changed,
        if changed {
            "3D scene renamed"
        } else {
            "3D scene name unchanged"
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capabilities::conformance::assert_inspect_matches;
    use crate::invoke::{InvokeRequest, Outcome};
    use crate::terrain::test_support::terrain_session;
    use serde_json::{Value, json};

    #[test]
    fn controlled_scene_surface_reads_a_cell_without_editing() {
        let (_dir, mut s, layer) = terrain_session();
        let scene = s
            .create_terrain_scene(&layer, "Range", None, None, s.revision())
            .unwrap();
        let rev = s.revision();
        let control = s.begin_agent_run(&s.document_id().to_string()).unwrap();
        let request = InvokeRequest::new(
            "terrain.scene.get_surface",
            json!({"scene_id":scene.scene_id, "expected_revision":rev,"x":4,"y":5}),
        );
        let outcome = s.invoke_agent_controlled(&control, request);
        let Outcome::Success { result, .. } = outcome else {
            panic!("{outcome:?}")
        };
        assert_eq!(result["valid_count"], 1);
        assert!((result["elevation_m"].as_f64().unwrap() - 34.).abs() < 0.01);
        assert_eq!(s.revision(), rev);
    }

    #[test]
    fn preview_presets_keep_the_project_and_map_unchanged() {
        let (_dir, mut s, layer) = terrain_session();
        let scene = s
            .create_terrain_scene(&layer, "Valley", None, None, s.revision())
            .unwrap();
        let before = s.project().clone();
        let control = s.begin_agent_run(&s.document_id().to_string()).unwrap();
        for (tilted, angle) in [(true, 25.), (false, 90.)] {
            let request = InvokeRequest::new(
                "terrain.scene.preview",
                json!({"scene_id":scene.scene_id, "expected_revision":s.revision(),"tilted":tilted}),
            );
            let outcome = s.invoke_agent_controlled(&control, request);
            let Outcome::Success { result, .. } = outcome else {
                panic!("{outcome:?}")
            };
            assert_eq!(result["camera"]["depression_deg"], angle);
            assert!(result["triangles"].as_u64().unwrap() > 0);
            assert_eq!(s.project(), &before);
        }
    }

    #[test]
    fn a_saved_preview_resolves_the_selected_composition_only() {
        use crate::scene_surface::PreviewPose;
        use carto_core::scene_view::{ScenePose, ViewEdit};
        let (_dir, mut s, layer) = terrain_session();
        let id = s
            .create_terrain_scene(&layer, "Guide", None, None, s.revision())
            .unwrap()
            .scene_id;
        let mut camera = s
            .preview_terrain_scene(&id, PreviewPose::Tilted, s.revision())
            .unwrap()
            .camera;
        camera.heading_deg = 270.;
        let pose = ScenePose {
            camera,
            crop: None,
            show_colors: false,
        };
        let view = s
            .edit_scene_view(
                &id,
                ViewEdit::Save {
                    name: "Valley".into(),
                    pose,
                },
                s.revision(),
            )
            .unwrap()
            .unwrap();
        let catalog = s.scene_views(&id).unwrap();
        assert_eq!(catalog.saved_pose(&view).unwrap(), pose);
        assert!(catalog.saved_pose(&id).is_err());
        let before = s.project().clone();
        let control = s.begin_agent_run(&s.document_id().to_string()).unwrap();
        let mut args = json!({"scene_id": id, "expected_revision": s.revision(), "view_id": view});
        let request = InvokeRequest::new("terrain.scene.preview", args.clone());
        let outcome = s.invoke_agent_controlled(&control, request);
        let Outcome::Success { result, .. } = outcome else {
            panic!("{outcome:?}")
        };
        assert_eq!(result["camera"]["heading_deg"], 270.);
        assert!(result["spacing_m"].as_f64().unwrap() > 0.);
        assert_eq!(result.get("focus_spacing_m"), Some(&json!(null)));
        args["tilted"] = json!(true);
        let conflict = InvokeRequest::new("terrain.scene.preview", args);
        assert!(!matches!(
            s.invoke_agent_controlled(&control, conflict),
            Outcome::Success { .. }
        ));
        assert_eq!(s.project(), &before);
    }

    fn add_request(layer: &str, revision: u64) -> InvokeRequest {
        InvokeRequest::new(
            "terrain.scene.add",
            json!({
                "layer_id":layer, "name":"East face", "expected_revision":revision,
                "style_scale_denominator":50_000.,
                "crop":{"min_x":2_600_010., "max_x":2_600_090.,
                        "min_y":1_199_900., "max_y":1_199_990.}
            }),
        )
    }

    fn rename_request(id: &str, revision: u64) -> InvokeRequest {
        InvokeRequest::new(
            "terrain.scene.rename",
            json!({"scene_id":id, "name":"Valley approach", "expected_revision":revision}),
        )
    }

    #[test]
    fn controlled_scene_edits_preserve_identity() {
        let (_dir, mut s, layer) = terrain_session();
        let control = s.begin_agent_run(&s.document_id().to_string()).unwrap();
        let before = s.terrain_scenes();
        s.take_change_events();
        assert_inspect_matches(
            &mut s,
            "terrain.scene.list",
            json!({}),
            result_json(&before).unwrap(),
        );

        let add = add_request(&layer, s.revision());
        let outcome = s.invoke_agent_controlled(&control, add.clone());
        let Outcome::Success { result, .. } = outcome else {
            panic!("{outcome:?}")
        };
        let created = s.terrain_scenes();
        assert_eq!(created.revision, before.revision + 1);
        assert_eq!(result, result_json(&created.scenes[0]).unwrap());
        assert_eq!(result["crop"], add.arguments["crop"]);
        assert_eq!(result["style_scale_denominator"], 50_000.);
        let id = &created.scenes[0].scene_id;
        let rename = s.invoke_agent_controlled(&control, rename_request(id, created.revision));
        assert!(
            matches!(
                rename,
                Outcome::Success {
                    result: Value::Bool(true),
                    ..
                }
            ),
            "{rename:?}"
        );
        let renamed = s.terrain_scenes();
        assert_eq!(renamed.revision, created.revision + 1);
        assert_eq!(&renamed.scenes[0].scene_id, id);
        assert_eq!(renamed.scenes[0].name, "Valley approach");
        assert!(matches!(
            s.invoke_agent_controlled(&control, rename_request(id, renamed.revision)),
            Outcome::Unchanged { .. }
        ));
        s.undo().unwrap();
        assert_eq!(result_json(&s.terrain_scenes().scenes[0]).unwrap(), result);
        s.undo().unwrap();
        assert!(s.terrain_scenes().scenes.is_empty());
        s.redo().unwrap();
        s.redo().unwrap();
        assert_eq!(
            result_json(&s.terrain_scenes().scenes).unwrap(),
            result_json(&renamed.scenes).unwrap()
        );
        let revision = s.revision();
        control.stop();
        assert!(matches!(
            s.invoke_agent_controlled(&control, add_request(&layer, revision)),
            Outcome::Cancelled { .. }
        ));
        assert_eq!(s.revision(), revision);
    }

    #[test]
    fn scene_actions_reject_invalid_locked_and_stale_edits() {
        let (_dir, mut s, layer) = terrain_session();
        let start = s.revision();
        let mut bad = add_request(&layer, start);
        bad.arguments["crop"]["min_x"] = json!(2_600_100.);
        assert!(matches!(s.invoke(bad), Outcome::ValidationError { .. }));
        let mut unnamed = add_request(&layer, start);
        unnamed.arguments["name"] = json!("  ");
        let mut bad_scale = add_request(&layer, start);
        bad_scale.arguments["style_scale_denominator"] = json!(0);
        for (request, path) in [
            (unnamed, "/name"),
            (bad_scale, "/style_scale_denominator"),
            (rename_request(&layer, start), "/scene_id"),
        ] {
            let outcome = s.invoke(request);
            assert!(
                matches!(outcome, Outcome::ValidationError { ref errors } if errors.iter().any(|e| e.path == path)),
                "{outcome:?}"
            );
        }
        assert_eq!(s.revision(), start);
        assert!(s.terrain_scenes().scenes.is_empty());
        let scene = s
            .create_terrain_scene(&layer, "Guide", None, None, start)
            .unwrap();
        for stale in [
            add_request(&layer, start),
            rename_request(&scene.scene_id, start),
        ] {
            assert!(matches!(s.invoke(stale), Outcome::StaleRevision { .. }));
        }
        s.set_layer_locked(&layer, true).unwrap();
        let revision = s.revision();
        let locked = s.terrain_scenes();
        assert!(locked.sources.is_empty());
        assert!(locked.scenes[0].source_current);
        let outcome = s.invoke(add_request(&layer, revision));
        assert!(
            matches!(outcome, Outcome::Denied { ref reason_code,.. } if reason_code == "prerequisite.unlocked"),
            "{outcome:?}"
        );
        s.set_terrain_edit_permission(false);
        let outcome = s.invoke(rename_request(&scene.scene_id, revision));
        assert!(
            matches!(outcome, Outcome::Denied { ref reason_code,.. } if reason_code == "prerequisite.terrain_writable"),
            "{outcome:?}"
        );
        assert_eq!(s.revision(), revision);
        assert_eq!(s.terrain_scenes().scenes[0].name, "Guide");
    }
}
