use super::*;
use crate::{
    invoke::{InvokeRequest, Outcome},
    scene_feature::SceneFeatureEdit,
    scene_surface::scene_compare::tests::fixture,
};
use carto_core::{Crs, Layer, LayerKind, VectorSource, VectorStyle};
use carto_data::Database;
use serde_json::json;

const TRACK: &str = "LINESTRING(2599980 1199920,2600080 1199920,2600180 1199920)";

fn control() -> TerrainReadControl {
    TerrainReadControl::new(128 * 1024 * 1024).unwrap()
}

pub(crate) fn add_route(s: &mut Session, scene_id: &str) -> String {
    if s.db.is_none() {
        let db = Database::open_in_memory().unwrap();
        s.data.set(db.try_clone().unwrap());
        s.db = Some(db);
    }
    s.db.as_ref().unwrap().execute_batch(&format!(
        "CREATE TABLE trail_routes(code VARCHAR, bridge BOOLEAN, tunnel BOOLEAN, geom GEOMETRY('EPSG:2056'));
        INSERT INTO trail_routes VALUES ('Trail',false,false,ST_GeomFromText('{TRACK}'));"
    )).unwrap();
    let source = Layer::new(
        "Trail routes",
        LayerKind::Vector {
            source: VectorSource::Table {
                table: "trail_routes".into(),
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
    s.edit_scene_feature(
        scene_id,
        SceneFeatureEdit::Add {
            layer_id,
            key_column: "code".into(),
            key: "Trail".into(),
            height: SceneHeight::Ground,
        },
        s.revision(),
    )
    .unwrap();
    s.scene_features(scene_id)
        .unwrap()
        .features
        .last()
        .unwrap()
        .id
        .to_string()
}

#[test]
fn route_inspection_preserves_original_lengths_and_reports_clipped_required_gaps() {
    let (_dir, mut s, frame, anchors) = fixture();
    let ids = [add_route(&mut s, &frame.scene_id)];
    let mut camera = frame.pose.unwrap().camera;
    camera.heading_deg = 0.;
    camera.depression_deg = 90.;
    s.set_terrain_frame(
        &frame.art_id,
        &frame.scene_id,
        &frame.view_id,
        Some(camera),
        s.revision(),
    )
    .unwrap();
    let revision = s.revision();
    let before = s.project().clone();
    let report = s
        .inspect_terrain_routes(&frame.art_id, &ids, revision, control())
        .unwrap();
    let expected =
        carto_data::measurement::measure(TRACK, "EPSG:2056", MeasurementPolicy::default()).unwrap();
    assert_eq!(report.measurement_method, MeasurementMethod::Ellipsoidal);
    let line = &report.routes[0];
    assert_eq!(line.feature_id, ids[0]);
    assert!(line.required_gap && line.visible_m > 0. && line.clipped_m > 0.);
    let sum = line.visible_m + line.hidden_m + line.unknown_m + line.clipped_m;
    assert!((sum - expected.length_m).abs() < 1e-6);
    assert_eq!(line.run_count as usize, line.runs.len());
    assert!(!line.runs.is_empty());
    for run in &line.runs {
        assert!(run.start_m < run.end_m && run.end_m <= line.total_m);
        assert!((0.0..=240.).contains(&run.mid_x_pt));
        assert!((0.0..=160.).contains(&run.mid_y_pt));
    }
    let control_run = s.begin_agent_run(&s.document_id().to_string()).unwrap();
    let result = s.invoke_agent_controlled(
        &control_run,
        InvokeRequest::new(
            "art.terrain_frame.check_routes",
            json!({"art_id":frame.art_id,"feature_ids":ids,"expected_revision":revision}),
        ),
    );
    let Outcome::Success { result: reply, .. } = result else {
        panic!("{result:?}")
    };
    assert!(reply["job_id"].is_string());
    assert_eq!(reply["report"], json!(report));
    let compare = s
        .compare_terrain_frame(&frame.art_id, &anchors, revision, control())
        .unwrap();
    assert!(compare.routes_omitted);
    assert_eq!(s.project(), &before);
}

#[test]
fn route_inspection_uses_the_reviewed_frames_lettering_lattice() {
    use crate::{
        PageSpec, scene_compare::tests::add_target, scene_labels::TerrainLabelEdit,
        terrain::test_support::import_spec, terrain_frame::TerrainFrameSpec,
    };
    use carto_core::{scene_mesh::SceneCamera, scene_view::ViewEdit};
    use carto_data::raster::{crs_wkt, write_float32_geotiff};

    // A one-row ridge 15 m in front of the trail hides its eastern section.
    // The stride-two overview samples only even rows and misses it entirely.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ridge.tif");
    let mut z = vec![77.5; 260 * 20];
    z[9 * 260 + 22..9 * 260 + 26].fill(117.5);
    write_float32_geotiff(
        &path,
        260,
        20,
        [2_599_900., 10., 0., 1_200_000., 0., -10.],
        &crs_wkt("EPSG:2056").unwrap(),
        &z,
        -9999.,
    )
    .unwrap();
    let mut s = Session::new("Route review");
    let import = s
        .snapshot_terrain_import(import_spec(&path), control())
        .unwrap()
        .prepare()
        .unwrap();
    let layer = s.commit_terrain_import(import, "Relief").unwrap();
    let scene_id = s
        .create_terrain_scene(&layer.id, "Guide", None, None, s.revision())
        .unwrap()
        .scene_id;
    let feature_id = add_target(&mut s, &scene_id);
    let ids = [add_route(&mut s, &scene_id)];
    let pose = ScenePose {
        camera: SceneCamera {
            target_e_m: 2_600_080.,
            target_n_m: 1_199_920.,
            target_h_m: 77.5,
            heading_deg: 0.,
            depression_deg: 45.,
            width_m: 300.,
            pivot_m: 0.,
            exaggeration: 1.,
        },
        crop: None,
        show_colors: false,
    };
    let view_id = s
        .edit_scene_view(
            &scene_id,
            ViewEdit::Save {
                name: "Trail".into(),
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
    let mut place = |y| {
        s.add_terrain_frame(
            &page,
            TerrainFrameSpec {
                x: 60.,
                y,
                width: 240.,
                height: 160.,
                scene_id: scene_id.clone(),
                view_id: view_id.clone(),
                copy_map_id: None,
            },
            s.revision(),
        )
        .unwrap()
        .art_id
    };
    let lettered = place(90.);
    let plain = place(300.);
    s.set_terrain_label(
        &lettered,
        TerrainLabelEdit::Pin {
            id: None,
            feature_id,
            text: "Lake".into(),
            priority: 5,
            baseline_pt: [145., 50.],
            bend_pt: None,
            leader: false,
        },
        s.revision(),
    )
    .unwrap();
    let inspect = |id: &str| {
        s.inspect_terrain_routes(id, &ids, s.revision(), control())
            .unwrap()
    };
    let native = inspect(&lettered);
    let draft = inspect(&plain);
    assert_eq!((native.spacing_m, draft.spacing_m), (10., 20.));
    assert!(native.routes[0].required_gap && native.routes[0].hidden_m > 0.);
    assert!(!draft.routes[0].required_gap, "{draft:?}");
}

#[test]
fn refused_routes_never_publish_stale_stopped_or_unsupported_runs() {
    let (_dir, mut s, frame, anchors) = fixture();
    let ids = [add_route(&mut s, &frame.scene_id)];
    let revision = s.revision();
    let capture = |s: &Session, control| {
        s.snapshot_scene_routes(&frame.art_id, &ids, revision, control)
            .unwrap()
    };
    let cancelled = control();
    let prepared = capture(&s, cancelled.clone()).prepare().unwrap();
    cancelled.cancel();
    assert!(matches!(
        s.finish_scene_routes(prepared),
        Err(SessionError::Cancelled)
    ));
    assert!(
        s.inspect_terrain_routes(&frame.art_id, &anchors, revision, control())
            .is_err()
    );
    assert!(
        s.inspect_terrain_routes(
            &frame.art_id,
            &[ids[0].clone(), ids[0].clone()],
            revision,
            control()
        )
        .is_err()
    );
    let stale = capture(&s, control()).prepare().unwrap();
    let policy = MeasurementPolicy {
        method: MeasurementMethod::Planar,
        processing_crs: Some("EPSG:2056".into()),
        ..Default::default()
    };
    s.set_measurement_policy(revision, policy).unwrap();
    assert!(s.finish_scene_routes(stale).is_err());
    let planar = s
        .inspect_terrain_routes(&frame.art_id, &ids, s.revision(), control())
        .unwrap();
    assert_eq!(planar.measurement_method, MeasurementMethod::Planar);
    assert!((planar.routes[0].total_m - 200.).abs() < 1e-6);
    for update in [
        "bridge=true",
        "bridge=false,tunnel=true",
        "tunnel=false,geom=ST_GeomFromText('LINESTRING(2600050 1199920,2600150 1199920)')",
    ] {
        s.db.as_ref()
            .unwrap()
            .execute_batch(&format!("UPDATE trail_routes SET {update}"))
            .unwrap();
        assert!(
            s.inspect_terrain_routes(&frame.art_id, &ids, s.revision(), control())
                .is_err()
        );
    }
}

#[test]
fn run_location_interpolates_screen_distance() {
    let run = route::RouteRun {
        start_m: 5.,
        end_m: 9.,
        phase_pt: 1.,
        points_pt: vec![[2., 2.], [2., 3.], [5., 3.]],
    };
    let item = summarize(&run).unwrap();
    assert_eq!([item.mid_x_pt, item.mid_y_pt], [3., 3.]);
}
