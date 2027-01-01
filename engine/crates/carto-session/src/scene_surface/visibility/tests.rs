use super::*;
use carto_core::{
    Bbox, Color, feature_override::SourcePath, scene_feature::SceneHeight, scene_mesh::SceneCamera,
};
use std::path::PathBuf;

fn control() -> TerrainReadControl {
    TerrainReadControl::new(8 * 1024 * 1024).unwrap()
}

fn terrain(w: u32, h: u32) -> SceneSurface {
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
        width: w,
        height: h,
        stride: 1,
        easting_m: 0.,
        northing_m: 0.,
        heights_m: vec![Some(0.); (w * h) as usize],
        rgba: vec![255; (w * h * 4) as usize],
        valid_count: w * h,
        textures: None,
        features: vec![],
        feature_version: None,
    }
}

fn pose() -> ScenePose {
    ScenePose {
        camera: SceneCamera {
            target_e_m: 2.,
            target_n_m: -1.,
            target_h_m: 0.,
            pivot_m: 17.,
            heading_deg: 90.,
            depression_deg: 45.,
            width_m: 8.,
            exaggeration: 1.,
        },
        crop: None,
        show_colors: true,
    }
}

fn anchor(s: &SceneSurface, camera: ScenePose, point: [f64; 2]) -> Visibility {
    classify(s, camera, [400., 320.], &[point], &control()).unwrap()[0].status
}

#[test]
fn projection_agrees_with_analytic_controls_at_a_large_origin() {
    let mut s = terrain(3, 3);
    s.easting_m = 6_500_000.25;
    s.northing_m = 54_700_000.75;
    s.heights_m[4] = Some(2.);
    let mut p = pose();
    p.camera.target_e_m = s.easting_m;
    p.camera.target_n_m = s.northing_m;
    p.camera.depression_deg = 30.;
    p.camera.exaggeration = 2.;
    let points = [(0.75, 0.25), (0.25, 0.75)].map(|(x, y)| [s.easting_m + x, s.northing_m - y]);
    let samples = classify(&s, p, [400., 320.], &points, &control()).unwrap();
    // Both triangles give physical z=0.5. A 90 degree heading points
    // east with south on the right. Pivot cancels from both heights.
    for (sample, (east, south)) in samples.iter().zip([(0.75, 0.25), (0.25, 0.75)]) {
        let [x, y] = sample.frame_px.unwrap();
        assert!((x - (200. + 50. * south)).abs() < 1e-7);
        assert!((y - (160. - 50. * (0.5 * east + 3_f64.sqrt() * 0.5))).abs() < 1e-7);
    }
}

#[test]
fn thin_ridge_tie_missing_height_and_clipping_are_never_clear() {
    use Visibility::*;
    let mut s = terrain(5, 3);
    let mut p = pose();
    let q = [3., -0.5];
    assert_eq!(anchor(&s, p, q), Clear);
    for height in [3., 2.] {
        for row in s.heights_m.chunks_exact_mut(5) {
            row[1] = Some(height);
        }
        assert_eq!(
            anchor(&s, p, q),
            if height == 3. { Occluded } else { Borderline }
        );
        let mut reverse = p;
        reverse.camera.heading_deg = 270.;
        assert_eq!(anchor(&s, reverse, q), Clear);
    }
    s.heights_m[1] = None;
    assert_eq!(anchor(&s, p, q), Unknown);
    p.crop = Some(Bbox::new(1.1, -2., 4., 0.));
    assert_eq!(anchor(&s, p, q), Clear);
    assert_eq!(anchor(&s, p, [1.75, -0.5]), Outside);
    s.heights_m[9] = None;
    assert_eq!(anchor(&s, p, q), Unknown);
    s.heights_m[9] = Some(0.);
    p.camera.width_m = 0.5;
    assert_eq!(anchor(&s, p, q), Outside);
    p.camera.width_m = 8.;
    p.camera.depression_deg = 90.;
    s.rgba[3 * 4 + 3] = 0;
    s.rgba[8 * 4 + 3] = 0;
    assert_eq!(anchor(&s, p, q), Outside);
    s.rgba[8 * 4 + 3] = 255;
    assert_eq!(anchor(&s, p, q), Borderline);
    p.show_colors = false;
    assert_eq!(anchor(&s, p, q), Clear);
}

#[test]
fn ground_markers_need_the_same_cell_as_the_cropped_preview() {
    let s = terrain(5, 5);
    let mut p = pose();
    p.camera.depression_deg = 90.;
    p.crop = Some(Bbox::new(0., -3., 3., 0.));
    let mut cropped = s.heights_m.clone();
    for (i, z) in cropped.iter_mut().enumerate() {
        if i % 5 > 3 || i / 5 > 3 {
            *z = None;
        }
    }
    let grid = SurfaceGrid {
        width: s.width,
        height: s.height,
        west_m: s.easting_m,
        north_m: s.northing_m,
        step_m: 1.,
        elevations_m: &cropped,
        rgba: &s.rgba,
        baked: true,
    };
    for point in [[3., -0.5], [0.5, -3.], [3., -3.]] {
        assert_eq!(grid.feature_height(point, SceneHeight::Ground), None);
        assert_eq!(anchor(&s, p, point), Visibility::Unknown);
    }
    assert_eq!(anchor(&s, p, [2.9, -2.9]), Visibility::Clear);
    p.crop = None;
    assert_eq!(anchor(&s, p, [4., -4.]), Visibility::Clear);
}

#[test]
fn cardinal_profiles_do_not_count_an_isolated_height_as_a_ridge() {
    let c = control();
    for (heading, target, peak, lateral) in [
        (90., 13, 11, 5),
        (270., 11, 13, 5),
        (180., 17, 7, 1),
        (0., 7, 17, 1),
    ] {
        let mut s = terrain(5, 5);
        s.heights_m[peak] = Some(3.);
        let mut p = pose();
        p.camera.heading_deg = heading;
        let point = [(target % 5) as f64, -((target / 5) as f64)];
        let mut mask = [0; 25];
        mask[target] = 255;
        let area = |surface: &SceneSurface| {
            View::new(surface, p, [400., 320.])
                .unwrap()
                .area(&mask, &c)
                .unwrap()
        };
        assert_eq!(anchor(&s, p, point), Visibility::Occluded);
        assert_eq!(area(&s).occluded, 1);
        // All elevations directly along the sightline remain valid.
        // Erasing the two lateral vertices removes every face of the peak.
        s.heights_m[peak - lateral] = None;
        s.heights_m[peak + lateral] = None;
        assert_eq!(anchor(&s, p, point), Visibility::Unknown);
        assert_eq!(area(&s).unknown, 1);
    }
}

#[test]
fn diagonal_crossing_hides_anchor_even_when_both_grid_edges_are_low() {
    let mut s = terrain(3, 3);
    s.heights_m[0] = Some(2.);
    s.heights_m[4] = Some(2.);
    let mut p = pose();
    p.camera.heading_deg = 45.;
    let q = [1., 0.];
    assert_eq!(anchor(&s, p, q), Visibility::Occluded);
    let view = View::new(&s, p, [400., 320.]).unwrap();
    let mut selected = [0; 9];
    selected[1] = 255;
    assert_eq!(view.area(&selected, &control()).unwrap().occluded, 1);
    p.camera.depression_deg = 90.;
    assert_eq!(anchor(&s, p, q), Visibility::Clear);
}

#[test]
fn exact_rays_never_clear_a_hidden_film_centre_across_headings() {
    // Place each control exactly at pixel (16.5, 16.5) and compare the
    // continuous ray to independent triangle rasterization and depth.
    let mut s = terrain(7, 6);
    for (i, z) in s.heights_m.iter_mut().enumerate() {
        *z = Some(((i * 37 + i * i * 7) % 19) as f32 * 0.25);
    }
    let grid = SurfaceGrid {
        width: s.width,
        height: s.height,
        west_m: s.easting_m,
        north_m: s.northing_m,
        step_m: 1.,
        elevations_m: &s.heights_m,
        rgba: &s.rgba,
        baked: true,
    };
    let c = control();
    let mut hidden = 0;
    let mut clear = 0;
    for heading in [0., 19., 45., 90., 132., 241., 270., 316.] {
        for point in [
            [1.35, -1.4],
            [2.8, -2.1],
            [3.67, -3.3],
            [4.6, -0.75],
            [4.3, -3.41],
        ] {
            let mut p = pose();
            p.camera.heading_deg = heading;
            p.camera.target_e_m = point[0];
            p.camera.target_n_m = point[1];
            p.camera.target_h_m = grid.feature_height(point, SceneHeight::Ground).unwrap();
            let test = classify(&s, p, [33., 33.], &[point], &c).unwrap()[0];
            let film =
                carto_core::scene_mesh::resolve_surface(grid, p.camera, 33, 33, || false).unwrap();
            let hit = film.pick(16, 16).unwrap();
            if hit.depth_m < -1e-7 {
                assert_ne!(test.status, Visibility::Clear, "{heading} {point:?}");
                hidden += 1;
            } else {
                assert_ne!(test.status, Visibility::Occluded, "{heading} {point:?}");
                clear += usize::from(test.status == Visibility::Clear);
            }
        }
    }
    assert!(hidden > 0 && clear > 0);
}

#[test]
fn area_samples_respect_polygon_holes_gaps_mask_size_and_stop() {
    let mut s = terrain(5, 5);
    let mut p = pose();
    p.camera.depression_deg = 90.;
    p.camera.target_n_m = -2.;
    let square = |a: f64, b: f64| vec![[a, -a], [b, -a], [b, -b], [a, -b], [a, -a]];
    let feature = FeatureOverlay {
        dash_pt: None,
        feature_id: uuid::Uuid::nil(),
        color: Color::BLACK,
        height: SceneHeight::Ground,
        path: SourcePath::Polygon(vec![square(0.5, 3.5), square(1.5, 2.5)]),
    };
    let c = control();
    let film = [400., 320.];
    assert_eq!(polygon_samples(&s, p, film, &feature, &c).unwrap().clear, 8);
    s.heights_m[24] = None;
    let area = polygon_samples(&s, p, film, &feature, &c).unwrap();
    assert_eq!((area.clear, area.unknown), (7, 1));
    assert_eq!(
        water_samples(&s, p, film, &c).unwrap(),
        VisibilityCounts::default()
    );
    assert!(View::new(&s, p, film).unwrap().area(&[0; 24], &c).is_err());
    assert!(classify(&s, p, film, &[[1., 0.]; 1025], &c).is_err());
    c.cancel();
    assert!(polygon_samples(&s, p, film, &feature, &c).is_err());
    assert!(water_samples(&s, p, film, &c).is_err());
    assert!(classify(&s, p, film, &[[1., 0.]], &c).is_err());
}

// Independent reference.py row sweep on the exact same input files.
// The pinned percentages are rounded historical measurements, whereas
// matching the local reference requires the identical integer count.
fn reference_hidden(dem: &[u8], lakes: &[u8], from_east: bool) -> u32 {
    let angle = 25_f64.to_radians();
    let mut hidden = 0;
    for (row, mask) in dem.chunks_exact(4096).zip(lakes.chunks_exact(1024)) {
        let mut high = f64::NEG_INFINITY;
        for d in 0..1024 {
            let col = if from_east { 1023 - d } else { d };
            let z = f32::from_le_bytes(row[4 * col..4 * col + 4].try_into().unwrap());
            let up = 25. * d as f64 * angle.sin() + (f64::from(z) - 1900.) * 2. * angle.cos();
            high = high.max(up);
            if mask[col] != 0 && up < high - 0.000025 {
                hidden += 1;
            }
        }
    }
    hidden
}

// Optional output of design/3d-scenes-v2/reference.py's prepare().
// area.f32 is raw little-endian elevation, lakes.u8 the 0/1 mask.
// Both are 1024 x 1536, row-major and north first. No data is fetched.
#[test]
fn tetons_reference() {
    let Some(folder) = std::env::var_os("CARTO_TETONS_COMPARISON_DIR").map(PathBuf::from) else {
        eprintln!(
            "skipped tetons_reference: set CARTO_TETONS_COMPARISON_DIR to the prepared reference grid"
        );
        return;
    };
    let dem = std::fs::read(folder.join("area.f32")).unwrap();
    let lakes = std::fs::read(folder.join("lakes.u8")).unwrap();
    assert_eq!(dem.len(), 1024 * 1536 * 4);
    assert_eq!(lakes.len(), 1024 * 1536);
    // ST_PointOnSurface after reprojection of the four fixture polygons
    // to EPSG:26912. The terrain and mask use the identical projected grid.
    let anchors = [
        [524909.380791542, 4858301.88990657], // Jackson
        [521704.216307886, 4845629.49167788], // Jenny
        [521255.220069612, 4851043.69777553], // Leigh
        [516433.672925422, 4832238.98987072], // Phelps
    ];
    for stride in [1usize, 6] {
        let mut s = terrain(
            1024usize.div_ceil(stride) as u32,
            1536usize.div_ceil(stride) as u32,
        );
        s.resolution_m = 25.;
        s.stride = stride as u32;
        s.easting_m = 502412.5;
        s.northing_m = 4865387.5;
        let mut mask = Vec::new();
        for (i, height) in s.heights_m.iter_mut().enumerate() {
            let j = (i / s.width as usize * 1024 + i % s.width as usize) * stride;
            let z = f32::from_le_bytes(dem[j * 4..j * 4 + 4].try_into().unwrap());
            assert!(z.is_finite() && z > 1900.);
            *height = Some(z);
            mask.push(if lakes[j] != 0 { 255 } else { 0 });
        }
        let mut p = pose();
        p.camera = SceneCamera {
            target_e_m: 515200.,
            target_n_m: 4846200.,
            target_h_m: 1900.,
            width_m: 40000.,
            pivot_m: 1900.,
            exaggeration: 2.,
            depression_deg: 25.,
            ..p.camera
        };
        let film = [1024., 768.];
        let mut rates = [0.; 2];
        for (index, (side, heading)) in [("east", 270.), ("west", 90.)].into_iter().enumerate() {
            p.camera.heading_deg = heading;
            let samples = classify(&s, p, film, &anchors, &control()).unwrap();
            let area = View::new(&s, p, film)
                .unwrap()
                .area(&mask, &control())
                .unwrap();
            let total = mask.iter().filter(|&&v| v != 0).count() as u32;
            assert_eq!(
                area.clear + area.occluded + area.unknown + area.borderline + area.outside,
                total
            );
            rates[index] = 100. * f64::from(area.occluded) / f64::from(total);
            eprintln!(
                "Tetons {side} stride {stride}: {area:?}, {total} mapped cells, {:.5}% hidden. Jackson, Jenny, Leigh, Phelps {samples:?}",
                rates[index]
            );
            assert_eq!((area.unknown, area.outside), (0, 0));
            if stride == 1 {
                assert_eq!(
                    area.occluded,
                    reference_hidden(&dem, &lakes, side == "east")
                );
                let drift = rates[index] - [0.60, 23.05][index];
                eprintln!("Difference from historical plan, percentage points: {drift:+.5}");
            }
            if side == "west" {
                assert_eq!(samples[2].status, Visibility::Occluded);
                assert_eq!(samples[3].status, Visibility::Occluded);
            }
        }
        assert!(rates[0] < rates[1]);
    }
}
