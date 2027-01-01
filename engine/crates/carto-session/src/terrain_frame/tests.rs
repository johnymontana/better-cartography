use super::*;
use crate::{
    FramePatch, PageSpec, TransformOp, TransformRequest,
    capabilities::conformance::assert_inspect_matches,
    invoke::{InvokeRequest, Outcome},
    scene_links::SceneLinkEdit,
    terrain::test_support::{gradient_geotiff, import_spec, read_control, terrain_session},
};
use carto_core::scene_view::ViewEdit;
use serde_json::{Value, json};

fn pose(heading_deg: f64) -> ScenePose {
    ScenePose {
        camera: SceneCamera {
            target_e_m: 2_600_080.,
            target_n_m: 1_199_920.,
            target_h_m: 75.,
            heading_deg,
            depression_deg: 35.,
            width_m: 225.,
            pivot_m: 0.,
            exaggeration: 1.,
        },
        crop: None,
        show_colors: true,
    }
}

fn scene_frame(s: &mut Session, layer: &str) -> TerrainFrameSpec {
    let scene_id = s
        .create_terrain_scene(layer, "Guide", None, None, s.revision())
        .unwrap()
        .scene_id;
    let view_id = s
        .edit_scene_view(
            &scene_id,
            ViewEdit::Save {
                name: "West".into(),
                pose: pose(0.),
            },
            s.revision(),
        )
        .unwrap()
        .unwrap();
    TerrainFrameSpec {
        x: 80.,
        y: 100.,
        width: 200.,
        height: 120.,
        scene_id,
        view_id,
        copy_map_id: None,
    }
}

fn page(s: &mut Session) -> String {
    s.add_page(PageSpec {
        name: None,
        size_pt: [600., 800.],
        margins_pt: None,
        bleed_pt: None,
        index: None,
    })
    .unwrap()
    .id
    .to_string()
}

fn insert_args(page: &str, frame: &TerrainFrameSpec, revision: u64) -> Value {
    json!({"page_id":page,"at_pt":[frame.x,frame.y],"size_pt":[frame.width,frame.height],
        "scene_id":frame.scene_id,"view_id":frame.view_id,"expected_revision":revision})
}

fn edit_args(frame: &TerrainFrameInfo, revision: u64) -> Value {
    json!({"art_id":frame.art_id,"scene_id":frame.scene_id,"view_id":frame.view_id,
        "camera_override":pose(135.).camera,"expected_revision":revision})
}

/// Add real, resolvable scene/view IDs to the shared page context fixture.
pub(crate) fn context_args(s: &mut Session, page: &str, dir: &std::path::Path, row: &str) -> Value {
    let path = dir.join("frame.tif");
    gradient_geotiff(&path);
    let prepared = s
        .snapshot_terrain_import(import_spec(&path), read_control())
        .unwrap()
        .prepare()
        .unwrap();
    let layer = s.commit_terrain_import(prepared, "Surface").unwrap();
    if row == "page.terrain_proof.export_png" {
        // The fixture is an authored synthetic gradient with no outside data.
        let id = s.existing_layer(&layer.id).unwrap();
        let carto_core::LayerKind::Terrain { document } =
            &mut s.project.layer_mut(id).unwrap().kind
        else {
            unreachable!()
        };
        document.sources[0].provenance.license = "CC0".into();
        document.sources[0].provenance.attribution = "Survey team".into();
    }
    let spec = scene_frame(s, &layer.id);
    if row == "art.terrain_frame.add" {
        return insert_args(page, &spec, s.revision());
    }
    // The shared poster also contains a live plan inset. Keep it intact
    // and select a separate terrain sheet for the bounded proof actions.
    let proof_page = row
        .starts_with("page.terrain_proof.")
        .then(|| self::page(s));
    let page = proof_page.as_deref().unwrap_or(page);
    let frame = s.add_terrain_frame(page, spec, s.revision()).unwrap();
    if proof_page.is_some() {
        let mut context = s.host_context().unwrap().clone();
        context.revision = s.revision();
        context.active_page_id = Some(page.to_owned());
        context.selected_art_ids = vec![frame.art_id.clone()];
        context.selected_text_range = None;
        s.set_host_context(context).unwrap();
    }
    if row == "page.terrain_proof.export_png" {
        return json!({"page_id":page,"expected_revision":s.revision(),"path":dir.join("proof.png"),"draft":true});
    }
    if row == "page.terrain_proof.preview" {
        return json!({"page_id":page,"expected_revision":s.revision(),"dpi":72,"tile_side":256});
    }
    if matches!(
        row,
        "art.terrain_frame.check_labels" | "art.terrain_frame.set_label"
    ) {
        return crate::scene_labels::tests::context_args(s, &frame, row);
    }
    if row == "art.terrain_frame.check_routes" {
        let feature = crate::scene_routes::tests::add_route(s, &frame.scene_id);
        return json!({"art_id":frame.art_id, "feature_ids":[feature], "expected_revision":s.revision()});
    }
    if matches!(
        row,
        "art.terrain_frame.preview_cameras" | "art.terrain_frame.set_requirements"
    ) {
        let feature = crate::scene_compare::tests::add_target(s, &frame.scene_id);
        return json!({"art_id":frame.art_id, "feature_ids":[feature], "expected_revision":s.revision()});
    }
    if row == "art.terrain_frame.get" {
        json!({"art_id":frame.art_id})
    } else {
        edit_args(&frame, s.revision())
    }
}

#[test]
fn terrain_frame_rows_share_views_and_undo_one_gesture() {
    let (_dir, mut s, layer) = terrain_session();
    let page = page(&mut s);
    let mut spec = scene_frame(&mut s, &layer);
    let run = s.begin_agent_run(&s.document_id().to_string()).unwrap();
    let request = InvokeRequest::new(
        "art.terrain_frame.add",
        insert_args(&page, &spec, s.revision()),
    );
    let outcome = s.invoke_agent_controlled(&run, request.clone());
    let Outcome::Success { result, .. } = outcome else {
        panic!("{outcome:?}")
    };
    let art = result["art_id"].as_str().unwrap();
    let first = s.terrain_frame(art).unwrap();
    assert_eq!(json!(first), result);
    assert!(matches!(s.invoke(request), Outcome::StaleRevision { .. }));
    s.take_change_events();
    assert_inspect_matches(
        &mut s,
        "art.terrain_frame.get",
        json!({"art_id":art}),
        json!(first),
    );
    spec.x += 250.;
    let second = s
        .add_terrain_frame(&page, spec.clone(), s.revision())
        .unwrap();
    let update = InvokeRequest::new("art.terrain_frame.set", edit_args(&first, s.revision()));
    let mut before = s.project().clone();
    let changed = s.invoke_agent_controlled(&run, update);
    assert!(matches!(changed, Outcome::Success { .. }), "{changed:?}");
    assert_eq!(s.terrain_frame(art).unwrap().pose, Some(pose(135.)));
    s.undo().unwrap();
    // Both applying and undoing the camera change invalidate older drafts.
    before.revision += 2;
    assert_eq!(s.project(), &before);
    s.redo().unwrap();
    let mut next = pose(45.);
    next.show_colors = false;
    let id = SceneViewSummary::parse_id(&spec.view_id).unwrap();
    s.edit_scene_view(
        &spec.scene_id,
        ViewEdit::Update { id, pose: next },
        s.revision(),
    )
    .unwrap();
    assert_eq!(s.terrain_frame(&second.art_id).unwrap().pose, Some(next));
    let fork = s.terrain_frame(art).unwrap();
    assert_eq!(
        fork.pose,
        Some(ScenePose {
            camera: pose(135.).camera,
            ..next
        })
    );
    assert!(fork.local_camera);
    let linked = s.scene_views(&spec.scene_id).unwrap();
    assert!(linked.views[0].consumers.iter().any(|c| c.id == art));
    assert!(
        linked.views[0]
            .consumers
            .iter()
            .any(|c| c.id == second.art_id)
    );
    assert_eq!(s.scene_references(&spec.scene_id).unwrap().frames.len(), 2);
    let reset = s
        .set_terrain_frame(art, &spec.scene_id, &spec.view_id, None, s.revision())
        .unwrap();
    assert_eq!(reset.pose, Some(next));
    assert!(!reset.local_camera);
    let again = s
        .set_terrain_frame(art, &spec.scene_id, &spec.view_id, None, s.revision())
        .unwrap();
    assert_eq!(reset, again);
    s.undo().unwrap();
    assert!(s.terrain_frame(art).unwrap().local_camera);
}

#[test]
fn terrain_frame_rejects_stale_locked_and_missing_links() {
    let (_dir, mut s, layer) = terrain_session();
    let page = page(&mut s);
    let spec = scene_frame(&mut s, &layer);
    let frame = s
        .add_terrain_frame(&page, spec.clone(), s.revision())
        .unwrap();
    let id = &frame.art_id;
    let set = |s: &mut Session, revision| {
        s.set_terrain_frame(
            id,
            &spec.scene_id,
            &spec.view_id,
            Some(pose(45.).camera),
            revision,
        )
    };
    assert!(set(&mut s, frame.revision - 1).is_err());
    s.set_terrain_edit_permission(false);
    assert!(set(&mut s, frame.revision).is_err());
    s.set_terrain_edit_permission(true);
    s.set_art_locked(id, true).unwrap();
    let locked = s.revision();
    assert!(set(&mut s, locked).is_err());
    s.set_art_locked(id, false).unwrap();
    let saved = SceneViewSummary::parse_id(&spec.view_id).unwrap();
    let other = s
        .edit_scene_view(
            &spec.scene_id,
            ViewEdit::Duplicate {
                id: saved,
                name: "East".into(),
            },
            s.revision(),
        )
        .unwrap()
        .unwrap();
    for edit in [
        SceneLinkEdit::Delete,
        SceneLinkEdit::RemoveView {
            view_id: spec.view_id.clone(),
            replacement: Some(other.clone()),
        },
    ] {
        assert!(
            s.change_scene_links(&spec.scene_id, edit, s.revision())
                .is_err()
        );
    }
    s.edit_scene_view(
        &spec.scene_id,
        ViewEdit::Lock {
            id: saved,
            locked: true,
        },
        s.revision(),
    )
    .unwrap();
    let locked = s.revision();
    assert!(s.terrain_frame(id).unwrap().view_locked);
    assert!(set(&mut s, locked).is_err());
    assert!(s.add_terrain_frame(&page, spec.clone(), locked).is_err());
    assert!(s.duplicate_page(&page, None).is_err());
    assert_eq!(s.revision(), locked);
    s.set_terrain_frame(id, &spec.scene_id, &other, None, s.revision())
        .unwrap();
    // Simulate an unresolved link in a document opened for repair.
    let raw = s.project.art_mut(id.parse().unwrap()).unwrap();
    let ArtKind::TerrainFrame { view_id, .. } = &mut raw.kind else {
        unreachable!()
    };
    *view_id = SceneViewId(uuid::Uuid::new_v4());
    let broken = s.terrain_frame(id).unwrap();
    assert!(broken.pose.is_none() && broken.problem.is_some());
    let repaired = s
        .set_terrain_frame(id, &spec.scene_id, &other, None, s.revision())
        .unwrap();
    assert!(repaired.problem.is_none());
    s.undo().unwrap();
    assert_eq!(s.terrain_frame(id).unwrap().view_id, broken.view_id);
}

#[test]
fn terrain_frame_copies_plan_extent_once_and_keeps_camera_across_reopen() {
    let (dir, mut s, layer) = terrain_session();
    s.project.crs = carto_core::Crs::Epsg { code: 2056 };
    let sheet = page(&mut s);
    let other_page = page(&mut s);
    let mut spec = scene_frame(&mut s, &layer);
    let plan = serde_json::from_value(json!({
        "at_pt":[250.,400.],"size_pt":[120.,80.],
        "center":[2_600_050.,1_199_910.],"scale_denominator":2000.
    }))
    .unwrap();
    let map = s.add_frame(&sheet, plan).unwrap().node.id.to_string();
    spec.copy_map_id = Some(map.clone());
    let before = s.revision();
    assert!(
        s.add_terrain_frame(&other_page, spec.clone(), before)
            .is_err()
    );
    assert_eq!(s.revision(), before);
    let frame = s.add_terrain_frame(&sheet, spec.clone(), before).unwrap();
    let camera = frame.pose.unwrap().camera;
    assert!(frame.local_camera);
    assert_eq!(
        [camera.target_e_m, camera.target_n_m],
        [2_600_050., 1_199_910.]
    );
    let plan = s.frame_get(&map).unwrap();
    assert_eq!(camera.width_m, plan.extent[2] - plan.extent[0]);
    s.set_frame(
        &map,
        FramePatch {
            center: Some([2_600_100., 1_199_930.]),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(s.terrain_frame(&frame.art_id).unwrap().pose, frame.pose);
    let request = |op| TransformRequest {
        art_ids: vec![frame.art_id.clone()],
        origin_pt: Some([spec.x, spec.y]),
        op,
    };
    s.art_transform(request(TransformOp::Scale {
        sx: 1.5,
        sy: 2.,
        keep_stroke_width: false,
    }))
    .unwrap();
    s.art_transform(request(TransformOp::Rotate { angle_deg: 90. }))
        .unwrap();
    let changed = s.terrain_frame(&frame.art_id).unwrap();
    assert_eq!((changed.width, changed.height), (300., 240.));
    assert_eq!(changed.pose, frame.pose);
    assert!(
        s.art_hit(&sheet, [50., 150.], 0.)
            .unwrap()
            .hits
            .iter()
            .any(|hit| hit.art_id.to_string() == frame.art_id)
    );
    let matrix = s.art_get(&frame.art_id).unwrap().node.transform;
    let package = dir.path().join("Layout.bcarto");
    s.save_package(&package).unwrap();
    drop(s);
    let mut s = Session::open_package(&package).unwrap();
    let opened = s.terrain_frame(&frame.art_id).unwrap();
    assert_eq!(opened.pose, frame.pose);
    assert!(opened.local_camera);
    let restored = s.art_get(&frame.art_id).unwrap().node.transform;
    assert!(
        restored
            .into_iter()
            .zip(matrix)
            .all(|(a, b)| (a - b).abs() < 1e-10)
    );
    let reset = s
        .set_terrain_frame(
            &frame.art_id,
            &spec.scene_id,
            &spec.view_id,
            None,
            s.revision(),
        )
        .unwrap();
    assert_eq!(reset.pose, Some(pose(0.)));
    s.undo().unwrap();
    assert_eq!(s.terrain_frame(&frame.art_id).unwrap().pose, frame.pose);
}

#[test]
fn terrain_frame_copies_retain_scene_links_in_the_source_document_only() {
    let (_dir, mut s, layer) = terrain_session();
    let sheet = page(&mut s);
    let spec = scene_frame(&mut s, &layer);
    let source = s
        .add_terrain_frame(&sheet, spec.clone(), s.revision())
        .unwrap();
    let payload = serde_json::to_string(
        &s.art_clipboard_copy(std::slice::from_ref(&source.art_id))
            .unwrap(),
    )
    .unwrap();
    let copied = s.art_clipboard_paste(&sheet, &payload, true).unwrap();
    let target = s.terrain_frame(&copied[0].to_string()).unwrap();
    assert_ne!(target.art_id, source.art_id);
    assert_eq!(target.view_id, source.view_id);
    s.duplicate_page(&sheet, None).unwrap();
    assert_eq!(s.scene_references(&spec.scene_id).unwrap().frames.len(), 4);
    let mut other = Session::new("Other");
    let dest = page(&mut other);
    let before = other.revision();
    assert!(other.art_clipboard_paste(&dest, &payload, true).is_err());
    assert_eq!(other.revision(), before);
}

#[test]
fn mixed_terrain_sheets_only_register_an_independent_plan_frame() {
    let (_dir, mut s, layer) = terrain_session();
    s.project.crs = carto_core::Crs::Epsg { code: 2056 };
    let sheet = page(&mut s);
    let spec = scene_frame(&mut s, &layer);
    let frame = s.add_terrain_frame(&sheet, spec, s.revision()).unwrap();
    let plan = serde_json::from_value(json!({
        "at_pt":[300.,400.],"size_pt":[120.,80.],
        "center":[2_600_050.,1_199_910.],"scale_denominator":2000.
    }))
    .unwrap();
    let plan = s.add_frame(&sheet, plan).unwrap().node.id;
    let rev = s.revision();
    let furniture = json!({"frame":frame.art_id,"at_pt":[60.,70.]});
    assert!(
        s.add_scale_bar(&sheet, serde_json::from_value(furniture.clone()).unwrap())
            .is_err()
    );
    assert!(
        s.add_north_arrow(&sheet, serde_json::from_value(furniture).unwrap())
            .is_err()
    );
    assert!(s.frame_grids(&frame.art_id).is_err());
    let mut opts = crate::FrameRasterOptions {
        basis: None,
        page_id: Some(serde_json::from_value(json!(sheet)).unwrap()),
        frame_id: Some(serde_json::from_value(json!(frame.art_id)).unwrap()),
        format: crate::FrameRasterFormat::Tiff,
        dpi: 144.,
        world_file: true,
        include_bleed: false,
    };
    assert!(s.prepare_frame_raster(&opts).is_err());
    opts.frame_id = None;
    assert!(s.prepare_frame_raster(&opts).is_err());
    opts.frame_id = Some(plan);
    s.prepare_frame_raster(&opts).unwrap();
    assert_eq!(s.revision(), rev);
}

#[test]
fn proof_reads_stay_in_bounds_and_stale_pages_cannot_publish() {
    let (_dir, mut s, layer) = terrain_session();
    let sheet = page(&mut s);
    let spec = scene_frame(&mut s, &layer);
    let frame = s
        .add_terrain_frame(&sheet, spec.clone(), s.revision())
        .unwrap();
    let control =
        carto_terrain::TerrainReadControl::new(crate::terrain_proof::PROOF_MEMORY_BYTES).unwrap();
    let snapshot = s
        .snapshot_terrain_proof(&sheet, s.revision(), 300, 256, control.clone())
        .unwrap();
    let proof = s.finish_terrain_proof(snapshot.prepare().unwrap()).unwrap();
    let stats = proof.usage();
    assert_eq!((stats.width, stats.height), (2500, 3333));
    assert_eq!(stats.frames, 1);
    assert!(stats.tiles > 1 && stats.disk_bytes > 0);
    assert!(proof.read_png([1, 2, u32::MAX, 10], [4, 5]).is_err());
    assert!(proof.read_png([0, 0, 4, 4], [5, 4]).is_err());
    assert!(proof.read_png([0, 0, 2048, 2048], [2048, 2048]).is_err());
    let receipt = proof.check_crop(&s, Some([504, 454, 128, 128])).unwrap();
    assert_eq!(receipt["draft"], true);
    assert_eq!(receipt["png_sha256"].as_str().unwrap().len(), 64);
    s.set_terrain_frame(
        &frame.art_id,
        &spec.scene_id,
        &spec.view_id,
        Some(pose(45.).camera),
        s.revision(),
    )
    .unwrap();
    assert!(proof.verify(&s).is_err());
    assert!(proof.check_crop(&s, None).is_err());
    control.cancel();
    assert!(proof.read_png([0, 0, 5, 5], [5, 5]).is_err());
    drop(proof);
    assert_eq!(control.used_bytes(), 0);
}

/// `page.terrain_proof.preview` through dispatch reports the usage of the
/// session's own proof, as one inspection job that publishes nothing.
#[test]
fn proof_preview_row_reports_the_session_usage_without_publishing() {
    use crate::terrain_proof::PROOF_MEMORY_BYTES;
    let (dir, mut s, layer) = terrain_session();
    let sheet = page(&mut s);
    let spec = scene_frame(&mut s, &layer);
    s.add_terrain_frame(&sheet, spec, s.revision()).unwrap();
    let revision = s.revision();
    let before = s.project().clone();
    let control = carto_terrain::TerrainReadControl::new(PROOF_MEMORY_BYTES).unwrap();
    let snapshot = s
        .snapshot_terrain_proof(&sheet, revision, 72, 256, control)
        .unwrap();
    let direct = s
        .finish_terrain_proof(snapshot.prepare().unwrap())
        .unwrap()
        .usage();
    assert_eq!((direct.width, direct.height), (600, 800));
    assert_eq!((direct.dpi, direct.tile_side, direct.frames), (72, 256, 1));
    let files = || std::fs::read_dir(dir.path()).unwrap().count();
    let listed = files();
    s.take_change_events();
    let run = s.begin_agent_run(&s.document_id().to_string()).unwrap();
    let call = |dpi: u32, tile_side: u32, expected: u64| {
        InvokeRequest::new(
            "page.terrain_proof.preview",
            json!({"page_id":sheet,"expected_revision":expected,"dpi":dpi,"tile_side":tile_side}),
        )
    };
    let answer = s.invoke_agent_controlled(&run, call(72, 256, revision));
    let Outcome::Success {
        result,
        revision: after,
        ..
    } = answer
    else {
        panic!("{answer:?}")
    };
    assert_eq!(after, revision);
    let job = result["job_id"].as_str().unwrap();
    assert_eq!(s.job_record(job).unwrap().state, crate::JobState::Completed);
    // Peak memory is measured per run. Everything else is the same proof.
    let mut usage = result["usage"].clone();
    let mut expected = json!(direct);
    for side in [&mut usage, &mut expected] {
        let peak = side["peak_memory_bytes"].take();
        assert!((1..=PROOF_MEMORY_BYTES).contains(&peak.as_u64().unwrap()));
    }
    assert_eq!(usage, expected);
    // Out-of-range resolution, an unsupported tile side and a spent
    // revision are refused before any plate is built.
    for (dpi, tile_side) in [(71, 256), (451, 256), (72, 300)] {
        let refused = s.invoke_agent_controlled(&run, call(dpi, tile_side, revision));
        assert!(
            matches!(&refused, Outcome::Failed { message } if message.contains("72–450 ppi")),
            "{refused:?}"
        );
    }
    let stale = s.invoke_agent_controlled(&run, call(72, 256, revision - 1));
    assert!(matches!(stale, Outcome::StaleRevision { .. }), "{stale:?}");
    assert_eq!(s.revision(), revision);
    assert_eq!(s.project(), &before);
    assert_eq!(files(), listed);
}
