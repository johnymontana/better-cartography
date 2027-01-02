use super::*;
use crate::{
    PageSpec,
    invoke::{InvokeRequest, Outcome},
    scene_feature::SceneFeatureEdit,
    scene_view::SceneViewSummary,
    terrain::test_support::{read_control, terrain_session},
    terrain_frame::{TerrainFrameInfo, TerrainFrameSpec},
};
use carto_core::scene_feature::SceneHeight;
use carto_core::{Crs, Layer, LayerKind, VectorSource, VectorStyle, scene_view::ViewEdit};
use carto_data::Database;
use serde_json::json;

pub(crate) fn add_target(s: &mut Session, scene_id: &str) -> String {
    if s.db.is_none() {
        let db = Database::open_in_memory().unwrap();
        s.data.set(db.try_clone().unwrap());
        s.db = Some(db);
    }
    s.db.as_ref().unwrap().execute_batch(
        "CREATE TABLE comparison_features(code VARCHAR, geom GEOMETRY('EPSG:2056'));
         INSERT INTO comparison_features VALUES
         ('Lake', ST_GeomFromText('POLYGON ((2600040 1199880,2600120 1199880,2600120 1199960,2600040 1199960,2600040 1199880))')),
         ('Point', ST_Point(2600060,1199930));"
    ).unwrap();
    let source = Layer::new(
        "Comparison features",
        LayerKind::Vector {
            source: VectorSource::Table {
                table: "comparison_features".into(),
                geometry_column: "geom".into(),
                crs: Crs::Epsg { code: 2056 },
                derived: None,
            },
            style: VectorStyle::default(),
            label_overrides: Default::default(),
        },
    );
    let layer_id = source.id.to_string();
    s.project.layers.push(source);
    for key in ["Lake", "Point"] {
        s.edit_scene_feature(
            scene_id,
            SceneFeatureEdit::Add {
                layer_id: layer_id.clone(),
                key_column: "code".into(),
                key: key.into(),
                height: SceneHeight::Ground,
            },
            s.revision(),
        )
        .unwrap();
    }
    s.scene_features(scene_id).unwrap().features[0]
        .id
        .to_string()
}

pub(crate) fn fixture() -> (tempfile::TempDir, Session, TerrainFrameInfo, Vec<String>) {
    let (dir, mut s, layer) = terrain_session();
    let scene_id = s
        .create_terrain_scene(&layer, "Guide", None, None, s.revision())
        .unwrap()
        .scene_id;
    let area = add_target(&mut s, &scene_id);
    let point = s.scene_features(&scene_id).unwrap().features[1]
        .id
        .to_string();
    let pose = ScenePose {
        camera: SceneCamera {
            target_e_m: 2_600_080.,
            target_n_m: 1_199_920.,
            target_h_m: 77.5,
            heading_deg: 270.,
            depression_deg: 25.,
            width_m: 600.,
            pivot_m: 0.,
            exaggeration: 2.,
        },
        crop: None,
        show_colors: true,
    };
    let view_id = s
        .edit_scene_view(
            &scene_id,
            ViewEdit::Save {
                name: "East".into(),
                pose,
            },
            s.revision(),
        )
        .unwrap()
        .unwrap();
    let page = s
        .add_page(PageSpec {
            name: None,
            size_pt: [600., 800.],
            margins_pt: None,
            bleed_pt: None,
            index: None,
        })
        .unwrap()
        .id
        .to_string();
    let frame = s
        .add_terrain_frame(
            &page,
            TerrainFrameSpec {
                x: 60.,
                y: 90.,
                width: 240.,
                height: 160.,
                scene_id,
                view_id,
                copy_map_id: None,
            },
            s.revision(),
        )
        .unwrap();
    (dir, s, frame, vec![point, area])
}

#[test]
fn comparison_is_provisional_and_shares_the_agent_result() {
    let (_dir, mut s, frame, targets) = fixture();
    let revision = s.revision();
    let mut before = s.project().clone();
    s.take_change_events();
    let result = s
        .compare_terrain_frame(&frame.art_id, &targets, revision, read_control())
        .unwrap();
    assert_eq!(
        (result.width, result.height, result.spacing_m),
        (480, 320, 10.)
    );
    assert_eq!(result.candidates.len(), 3);
    let current = &result.candidates[0];
    assert_eq!(current.camera, frame.pose.unwrap().camera);
    assert_eq!(result.candidates[1].camera.depression_deg, 40.);
    assert_eq!(result.candidates[2].camera.heading_deg, 90.);
    for candidate in &result.candidates {
        assert_eq!(candidate.camera.exaggeration, 2.);
        assert_eq!(candidate.rgba.len(), 480 * 320 * 4);
        assert!(candidate.water.is_none());
        assert_eq!(candidate.anchors[0].feature_id, targets[0]);
        assert!(!candidate.anchors[0].derived);
        assert!(candidate.anchors[0].area.is_none());
        let lake = &candidate.anchors[1];
        assert_eq!(lake.feature_id, targets[1]);
        assert!(lake.derived);
        assert_eq!([lake.easting_m, lake.northing_m], [2_600_080., 1_199_920.]);
        let area = lake.area.unwrap();
        assert_eq!(
            area.clear + area.occluded + area.unknown + area.outside + area.borderline,
            64
        );
        assert!((lake.x.unwrap() - 240.).abs() < 0.25);
        assert!((lake.y.unwrap() - 160.).abs() < 0.25);
    }
    let run = s.begin_agent_run(&s.document_id().to_string()).unwrap();
    let request = InvokeRequest::new(
        "art.terrain_frame.preview_cameras",
        json!({"art_id":frame.art_id,"feature_ids":targets,"expected_revision":revision}),
    );
    let answer = s.invoke_agent_controlled(&run, request);
    let Outcome::Success { result: reply, .. } = answer else {
        panic!("{answer:?}")
    };
    assert!(reply["job_id"].is_string());
    assert_eq!(reply["comparison"], json!(result));
    assert!(reply["comparison"]["candidates"][0].get("rgba").is_none());
    assert_eq!(s.revision(), revision);
    assert_eq!(s.project(), &before);
    let applied = s
        .set_terrain_frame(
            &frame.art_id,
            &frame.scene_id,
            &frame.view_id,
            Some(result.candidates[2].camera),
            revision,
        )
        .unwrap();
    assert!(applied.local_camera);
    assert_eq!(applied.pose.unwrap().camera.heading_deg, 90.);
    s.undo().unwrap();
    before.revision += 2; // Apply and Undo invalidate earlier comparisons.
    assert_eq!(s.project(), &before);
}

#[test]
fn reject_changed_view_and_stopped_comparison_before_publication() {
    let (_dir, mut s, frame, targets) = fixture();
    let snapshot = |s: &Session, control| {
        s.snapshot_scene_comparison(&frame.art_id, &targets, frame.revision, control)
            .unwrap()
    };
    let stopped = read_control();
    let prepared = snapshot(&s, stopped.clone()).prepare().unwrap();
    stopped.cancel();
    assert!(matches!(
        s.finish_scene_comparison(prepared),
        Err(SessionError::Cancelled)
    ));
    let prepared = snapshot(&s, read_control()).prepare().unwrap();
    let mut pose = frame.pose.unwrap();
    pose.camera.heading_deg = 30.;
    let id = SceneViewSummary::parse_id(&frame.view_id).unwrap();
    s.edit_scene_view(
        &frame.scene_id,
        ViewEdit::Update { id, pose },
        frame.revision,
    )
    .unwrap();
    assert!(s.finish_scene_comparison(prepared).is_err());
    assert!(
        s.set_terrain_frame(
            &frame.art_id,
            &frame.scene_id,
            &frame.view_id,
            frame.pose.map(|p| p.camera),
            frame.revision
        )
        .is_err()
    );
    assert_eq!(s.terrain_frame(&frame.art_id).unwrap().pose, Some(pose));
}

#[test]
fn only_verified_visible_bindings_can_be_required() {
    let (_dir, mut s, frame, targets) = fixture();
    let compare = |s: &Session, ids: &[String]| {
        s.compare_terrain_frame(&frame.art_id, ids, s.revision(), read_control())
    };
    assert!(compare(&s, &[]).is_err());
    assert!(compare(&s, &[targets[0].clone(), targets[0].to_uppercase()]).is_err());
    assert!(compare(&s, &[Uuid::new_v4().to_string()]).is_err());
    s.edit_scene_feature(
        &frame.scene_id,
        SceneFeatureEdit::Visible {
            feature_id: targets[0].clone(),
            visible: false,
        },
        s.revision(),
    )
    .unwrap();
    assert!(compare(&s, &targets).is_err());
    s.db.as_ref()
        .unwrap()
        .execute_batch(
            "UPDATE comparison_features SET geom = ST_Point(2600050,1199920) WHERE code='Lake'",
        )
        .unwrap();
    assert!(compare(&s, &targets[1..]).is_err());
}

#[test]
fn area_suggestion_avoids_holes_and_selects_the_widest_part() {
    let outer = vec![[0., 0.], [10., 0.], [10., 10.], [0., 10.], [0., 0.]];
    let hole = vec![[2., 2.], [6., 2.], [6., 8.], [2., 8.], [2., 2.]];
    let island = vec![[12., 0.], [13., 0.], [13., 1.], [12., 1.], [12., 0.]];
    let path = SourcePath::MultiPolygon(vec![vec![island], vec![outer, hole]]);
    assert_eq!(area_anchor(&path), Some([8., 5.]));
}
