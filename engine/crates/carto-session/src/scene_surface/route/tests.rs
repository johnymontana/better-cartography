use super::*;
use carto_core::{Color, scene_mesh::SceneCamera};

fn control() -> TerrainReadControl {
    TerrainReadControl::new(24 * 1024 * 1024).unwrap()
}

fn ground() -> SceneSurface {
    SceneSurface {
        incarnation_id: uuid::Uuid::nil(),
        data: None,
        scene_id: String::new(),
        revision: 1,
        generation: String::new(),
        grid_crs: "EPSG:26912".into(),
        datum: None,
        resolution_m: 1.,
        x: 0,
        y: 0,
        width: 17,
        height: 10,
        stride: 1,
        easting_m: 0.,
        northing_m: 0.,
        heights_m: vec![Some(0.); 170],
        rgba: vec![255; 170 * 4],
        valid_count: 170,
        textures: None,
        features: vec![],
        feature_version: None,
    }
}

fn feature() -> FeatureOverlay {
    FeatureOverlay {
        feature_id: uuid::Uuid::nil(),
        path: SourcePath::LineString(vec![[1., -2.], [15., -2.]]),
        height: SceneHeight::Ground,
        color: Color::BLACK,
        dash_pt: None,
    }
}

fn request<'a>(surface: &'a SceneSurface, feature: &'a FeatureOverlay) -> Request<'a> {
    Request {
        surface,
        feature,
        film: [512, 384],
        size_pt: [256., 192.],
        outer_width_pt: 3.,
        pose: ScenePose {
            camera: SceneCamera {
                target_e_m: 8.,
                target_n_m: -2.,
                target_h_m: 0.,
                heading_deg: 0.,
                depression_deg: 45.,
                width_m: 16.,
                pivot_m: 0.,
                exaggeration: 1.,
            },
            crop: None,
            show_colors: true,
        },
        segment_lengths_m: None,
    }
}

fn accounted(result: &RouteSolution, expected: f64) {
    let sum = result.hidden_m + result.visible_m + result.clipped_m + result.unknown_m;
    assert!((sum - expected).abs() < 1e-9, "{result:?}");
    assert!((result.total_m - expected).abs() < 1e-9);
    let drawn: f64 = result.runs.iter().map(|r| r.end_m - r.start_m).sum();
    assert!((result.visible_m - drawn).abs() < 1e-9);
}

// Independent analytic skyline. Each crest is 4 m closer than the level
// route and reaches 6 m above it. The 45° projection hides the centreline
// where z >= 4 m. Sweep a dense output reference over the entire casing
// by subtracting the perpendicular distance to each linear crest flank.
fn dense_transitions(radius_px: f64) -> Vec<f64> {
    let slope = 1.5 / 2_f64.sqrt();
    let mut last = false;
    let mut transitions = Vec::new();
    for i in 3200..=48000 {
        let x = f64::from(i) * 0.01;
        let distance_to_peak = (x - 128.).abs().min((x - 384.).abs());
        let clearance =
            (distance_to_peak - 32. * (6. - 4.) / 1.5) * slope / (1. + slope * slope).sqrt();
        let hidden = clearance <= radius_px;
        if hidden != last {
            transitions.push(x);
            last = hidden;
        }
    }
    transitions
}

#[test]
fn twin_ridges_match_dense_cased_transitions_across_two_tile_sizes() {
    let mut s = ground();
    for x in 0..17 {
        let dx = (x as f32 - 4.).abs().min((x as f32 - 12.).abs());
        s.heights_m[6 * 17 + x] = Some(6. - 1.5 * dx);
    }
    let route = feature();
    let original = route.clone();
    let q = request(&s, &route);
    let c = control();
    let a = solve_tiled(q, 8, &c).unwrap();
    let b = solve_tiled(q, 32, &c).unwrap();
    assert_eq!(a, b);
    assert_eq!(route, original);
    assert_eq!(c.used_bytes(), 0);
    accounted(&a, 14.);
    assert_eq!(a.runs.len(), 3, "{a:?}");
    assert!(a.hidden_m > 5. && a.visible_m > 7.);
    let reference = dense_transitions(3.);
    assert_eq!(reference.len(), 4);
    let actual: Vec<_> = a
        .runs
        .windows(2)
        .flat_map(|pair| {
            [
                pair[0].points_pt.last().unwrap()[0] * 2.,
                pair[1].points_pt[0][0] * 2.,
            ]
        })
        .collect();
    for (i, (&got, &target)) in actual.iter().zip(&reference).enumerate() {
        assert!(
            (got - target).abs() <= 1.,
            "{actual:?} versus {reference:?}"
        );
        // No portion of the swept casing reaches onto the near face.
        if i % 2 == 0 {
            assert!(got <= target);
        } else {
            assert!(got >= target - 0.01);
        }
    }
    for run in &a.runs {
        assert!((run.phase_pt - run.start_m * 16.).abs() < 1e-8);
        assert!(run.points_pt.iter().all(|p| (p[1] - 96.).abs() < 1e-8));
    }
    let thin = solve_tiled(
        Request {
            outer_width_pt: 0.25,
            ..q
        },
        32,
        &c,
    )
    .unwrap();
    assert!(thin.visible_m > a.visible_m);
    eprintln!("Cased twin ridge transitions px {actual:?}, dense {reference:?}, totals {a:?}");
}

#[test]
fn an_oblique_route_follows_the_displayed_diagonal_not_the_endpoint_chord() {
    let mut s = ground();
    s.heights_m[3 * 17 + 5] = Some(0.25);
    let mut f = feature();
    f.path = SourcePath::LineString(vec![[4.1, -2.5], [4.9, -2.5]]);
    let mut q = request(&s, &f);
    q.pose.camera.heading_deg = 27.;
    let result = solve_tiled(q, 32, &control()).unwrap();
    accounted(&result, 0.8);
    assert_eq!(result.runs.len(), 1);
    let points = &result.runs[0].points_pt;
    assert_eq!(points.len(), 3);
    // At the NW–SE split, NW (0 m) and SE (0.25 m) weigh equally.
    let [x, y, _] =
        carto_core::scene_mesh::Projection::for_film(q.pose.camera, q.film.map(f64::from))
            .unwrap()
            .frame_point([4.5, -2.5, 0.125])
            .unwrap();
    assert!(distance(points[1], [x * 0.5, y * 0.5]) < 1e-8);
    assert!(distance(points[1], lerp(points[0], points[2], 0.5)) > 0.5);
}

#[test]
fn clipped_and_unknown_spans_keep_original_policy_lengths_and_phase() {
    let mut s = ground();
    s.heights_m[2 * 17 + 8] = None;
    let mut f = feature();
    f.path = SourcePath::LineString(vec![[1., -2.], [7., -2.], [15., -2.]]);
    let mut q = request(&s, &f);
    q.pose.camera.width_m = 8.;
    q.pose.camera.depression_deg = 90.;
    q.segment_lengths_m = Some(&[12., 16.]);
    let a = solve_tiled(q, 16, &control()).unwrap();
    accounted(&a, 28.);
    assert!((a.clipped_m - 12.).abs() < 1e-8);
    assert_eq!(a.hidden_m, 0.);
    assert!(a.unknown_m >= 4.);
    assert_eq!(a.runs.len(), 2);
    assert!((a.runs[0].phase_pt - 96.).abs() < 1e-8);
    for run in a.runs {
        assert!((run.phase_pt - run.start_m * 16.).abs() < 1e-8);
        assert!(run.end_m <= 12. || run.start_m >= 16.);
        assert!(run.points_pt.iter().all(|p| (0.0..=256.).contains(&p[0])));
    }
}

#[test]
fn joins_merge_at_grid_knots_but_never_across_multipart_boundaries() {
    let s = ground();
    let mut f = feature();
    f.path = SourcePath::MultiLineString(vec![
        vec![[2., -2.], [2., -2.], [4., -2.], [4., -4.]],
        vec![[4., -4.], [6., -4.]],
    ]);
    let mut q = request(&s, &f);
    q.pose.camera.depression_deg = 90.;
    q.segment_lengths_m = Some(&[0., 3., 4., 5.]);
    let a = solve_tiled(q, 32, &control()).unwrap();
    accounted(&a, 12.);
    assert_eq!(a.runs.len(), 2);
    assert_eq!((a.runs[0].end_m, a.runs[1].start_m), (7., 7.));
    assert_eq!(a.runs[1].phase_pt, 0.);
    assert!(a.runs[0].points_pt.contains(&[64., 96.]));
    assert!(a.runs[0].points_pt.contains(&[48., 96.]));
}

#[test]
fn masked_cells_crop_stops_and_unsupported_routes_do_not_synthesize_links() {
    let mut s = ground();
    s.rgba[(2 * 17 + 8) * 4 + 3] = 0;
    let mut f = feature();
    let mut q = request(&s, &f);
    q.pose.crop = Some(carto_core::Bbox::new(3., -9., 13., 0.));
    let c = control();
    let a = solve_tiled(q, 32, &c).unwrap();
    accounted(&a, 14.);
    assert!(a.clipped_m >= 4.);
    assert!(a.unknown_m >= 2. - 1e-8);
    assert!(
        a.runs
            .iter()
            .all(|run| run.end_m <= 6. || run.start_m >= 8.)
    );
    assert!(
        solve_tiled(
            Request {
                segment_lengths_m: Some(&[]),
                ..q
            },
            32,
            &c
        )
        .is_err()
    );
    assert!(solve_tiled(q, 32, &TerrainReadControl::new(1024).unwrap()).is_err());
    c.cancel();
    assert!(solve_tiled(q, 32, &c).is_err());
    for height in [
        SceneHeight::Absolute { metres: 12. },
        SceneHeight::Relative { metres: 1. },
    ] {
        f.height = height;
        assert!(solve_tiled(request(&s, &f), 32, &control()).is_err());
    }
}
