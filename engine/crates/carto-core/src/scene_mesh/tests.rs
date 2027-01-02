use super::*;

const RAMP: [Option<f32>; 9] = [
    Some(3.),
    Some(4.),
    Some(5.),
    Some(2.),
    Some(3.),
    Some(4.),
    Some(1.),
    Some(2.),
    Some(3.),
];
fn ramp() -> SurfaceGrid<'static> {
    SurfaceGrid {
        baked: true,
        width: 3,
        height: 3,
        west_m: 100.,
        north_m: 202.,
        step_m: 1.,
        elevations_m: &RAMP,
        rgba: &[255; 36],
    }
}
fn camera() -> SceneCamera {
    SceneCamera {
        target_e_m: 101.,
        target_n_m: 201.,
        target_h_m: 3.,
        width_m: 2.,
        heading_deg: 0.,
        depression_deg: 90.,
        pivot_m: 0.,
        exaggeration: 1.,
    }
}

fn close(actual: f64, expected: f64) {
    assert!((actual - expected).abs() < 1e-8, "{actual} != {expected}");
}

#[test]
fn projection_matches_plan_cardinals_and_forward_foreshortening() {
    for (heading, east, north) in [
        (0., [1., 0.], [0., -1.]),
        (90., [0., -1.], [-1., 0.]),
        (180., [-1., 0.], [0., 1.]),
        (270., [0., 1.], [1., 0.]),
    ] {
        let p = Projection::new(
            SceneCamera {
                heading_deg: heading,
                ..camera()
            },
            200,
            150,
        )
        .unwrap();
        for (v, offset) in [
            (p.project(1., 0., 35.).unwrap(), east),
            (p.project(0., 1., 0.).unwrap(), north),
        ] {
            close(v.x, 100. + 100. * offset[0]);
            close(v.y, 75. + 100. * offset[1]);
        }
    }
    let p = Projection::new(
        SceneCamera {
            depression_deg: 25.,
            ..camera()
        },
        200,
        150,
    )
    .unwrap();
    let lateral = p.project(1., 0., 3.).unwrap().x - 100.;
    let forward = 75. - p.project(0., 1., 3.).unwrap().y;
    close(forward / lateral, 25f64.to_radians().sin());
}

#[test]
fn shared_edges_are_closed_and_equal_depth_keeps_the_first_primitive() {
    let result = resolve_surface(ramp(), camera(), 101, 101, || false).unwrap();
    assert_eq!(result.triangles, 8);
    assert_eq!(result.pick(50, 50).unwrap().triangle_id, 0);
    assert_eq!(result.pick(101, 101), None);
    for y in 0..101 {
        for x in 0..101 {
            let hit = result.pick(x, y).unwrap();
            close(hit.east_m, 100. + (f64::from(x) + 0.5) * 2. / 101.);
            close(hit.north_m, 202. - (f64::from(y) + 0.5) * 2. / 101.);
            close(hit.height_m, 3. + hit.east_m - 101. + hit.north_m - 201.);
        }
    }
    assert!(result.rgba.iter().all(|&v| v == 255));
}

#[test]
fn large_origins_and_exaggeration_preserve_physical_samples() {
    let offset = 1_000_000_000.;
    for exaggeration in [1., 2., 4.] {
        let cam = SceneCamera {
            depression_deg: 25.,
            heading_deg: 27.,
            exaggeration,
            pivot_m: 2.4,
            ..camera()
        };
        let near = resolve_surface(ramp(), cam, 123, 97, || false).unwrap();
        let shifted = SurfaceGrid {
            west_m: 100. + offset,
            north_m: 202. + offset,
            ..ramp()
        };
        let far = resolve_surface(
            shifted,
            SceneCamera {
                target_e_m: 101. + offset,
                target_n_m: 201. + offset,
                ..cam
            },
            123,
            97,
            || false,
        )
        .unwrap();
        assert_eq!(near.rgba, far.rgba);
        assert_eq!(near.ids, far.ids);
        assert_eq!(near.depth, far.depth);
        let hit = near.pick(60, 41).unwrap();
        close(hit.height_m, 3. + hit.east_m - 101. + hit.north_m - 201.);
        close(far.pick(60, 41).unwrap().height_m, hit.height_m);
    }
}

#[test]
fn gap_removes_whole_cell_and_reveals_sky() {
    let mut dem = RAMP;
    dem[0] = None;
    let grid = SurfaceGrid {
        elevations_m: &dem,
        ..ramp()
    };
    let result = resolve_surface(grid, camera(), 100, 100, || false).unwrap();
    assert_eq!(result.triangles, 6);
    assert_eq!(result.pick(30, 15), None);
    assert_eq!(&result.rgba[(15 * 100 + 30) * 4..][..4], &[0; 4]);
    assert_eq!(result.pick(15, 30), None);
    assert!(result.pick(52, 30).is_some());
}

#[test]
fn nearer_strip_wins_a_fold_with_original_height_and_appearance() {
    let dem = [Some(0.), Some(0.), Some(0.), Some(0.), Some(2.), Some(2.)];
    let colors = [
        0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255, 255, 255, 0, 0, 255, 255, 0, 0,
        255,
    ];
    let grid = SurfaceGrid {
        width: 2,
        elevations_m: &dem,
        rgba: &colors,
        ..ramp()
    };
    let cam = SceneCamera {
        target_e_m: 100.5,
        target_n_m: 201.5,
        target_h_m: 0.,
        depression_deg: 45.,
        ..camera()
    };
    let result = resolve_surface(grid, cam, 101, 101, || false).unwrap();
    let hit = result.pick(50, 50).unwrap();
    assert!(hit.triangle_id >= 2);
    close(hit.north_m, 200.5);
    close(hit.height_m, 1.);
    assert!(result.rgba[(50 * 101 + 50) * 4] >= 127);
    assert!(result.pick(0, 0).is_none());
}

#[test]
fn bad_dimensions_values_and_cancellation_are_refused() {
    assert!(resolve_surface(ramp(), camera(), 0, 1, || false).is_err());
    assert!(resolve_surface(ramp(), camera(), 2048, 2048, || false).is_err());
    assert!(resolve_surface(ramp(), camera(), 8, 8, || true).is_err());
    assert!(
        resolve_surface(
            SurfaceGrid {
                rgba: &[0; 4],
                ..ramp()
            },
            camera(),
            8,
            8,
            || false
        )
        .is_err()
    );
    assert!(
        resolve_surface(
            SurfaceGrid {
                elevations_m: &[None; 9],
                ..ramp()
            },
            camera(),
            8,
            8,
            || false
        )
        .is_err()
    );
    assert!(ramp().fit_camera(800, 600, 25.).unwrap().validate().is_ok());
    for bad in [
        SceneCamera {
            target_n_m: f64::NAN,
            ..camera()
        },
        SceneCamera {
            pivot_m: f64::INFINITY,
            ..camera()
        },
        SceneCamera {
            width_m: 0.,
            ..camera()
        },
        SceneCamera {
            heading_deg: 360.,
            ..camera()
        },
        SceneCamera {
            depression_deg: 9.,
            ..camera()
        },
        SceneCamera {
            exaggeration: 4.01,
            ..camera()
        },
    ] {
        assert!(resolve_surface(ramp(), bad, 8, 8, || false).is_err());
    }
}

#[test]
fn grid_light_changes_only_unlit_color_and_stays_fixed_when_heading_or_height_changes() {
    let grid = SurfaceGrid {
        baked: false,
        ..ramp()
    };
    let unlit = resolve_surface(ramp(), camera(), 101, 101, || false).unwrap();
    let lit = resolve_surface(grid, camera(), 101, 101, || false).unwrap();
    assert_eq!(unlit.ids, lit.ids);
    assert_eq!(unlit.depth, lit.depth);
    assert_ne!(unlit.rgba, lit.rgba);
    let other = resolve_surface(
        grid,
        SceneCamera {
            heading_deg: 90.,
            exaggeration: 2.,
            ..camera()
        },
        101,
        101,
        || false,
    )
    .unwrap();
    assert_eq!(other.rgba, lit.rgba);
    assert_eq!(other.pick(50, 50).unwrap().height_m, 3.);
    let flat = SurfaceGrid {
        elevations_m: &[Some(50.); 9],
        ..grid
    };
    assert_eq!(&*flat.colors(|| false).unwrap(), flat.rgba);
}

#[test]
fn transient_navigation_preserves_heading_and_reverses_ground_pan() {
    let initial = camera();
    let overhead = initial.navigate(0., 0., -90., 20., 1.).unwrap();
    close(overhead.heading_deg, 270.);
    close(overhead.depression_deg, 90.);
    let tilted = overhead.navigate(0., 0., 0., -65., 2.).unwrap();
    close(tilted.width_m, 1.);
    let moved = tilted.navigate(0.5, 0.25, 0., 0., 1.).unwrap();
    close(
        moved.target_e_m,
        tilted.target_e_m - 0.25 / 25f64.to_radians().sin(),
    );
    close(moved.target_n_m, tilted.target_n_m - 0.5);
    let back = moved.navigate(-0.5, -0.25, 90., 65., 0.5).unwrap();
    close(back.target_e_m, initial.target_e_m);
    close(back.target_n_m, initial.target_n_m);
    close(back.heading_deg, initial.heading_deg);
    assert!(back.navigate(0., 0., 0., 0., 0.).is_err());
    assert!(back.navigate(f64::NAN, 0., 0., 0., 1.).is_err());
}

#[test]
fn moving_native_windows_match_dense_reference_across_shared_edges_and_holes() {
    // Windows move by four cells. Both include a halo so the shared
    // boundary at x=8 gets the same incident geometry and normals.
    let render = |lo: u32, hi: u32| {
        let heights: Vec<_> = (0..17)
            .flat_map(|y| {
                (lo..=hi).map(move |x| {
                    (!(x == 8 && y == 9)).then_some(((x * x + y * x + y * y) % 19) as f32)
                })
            })
            .collect();
        let pixels = [96, 175, 153, 255].repeat(heights.len());
        let grid = SurfaceGrid {
            baked: false,
            west_m: f64::from(lo),
            north_m: 16.,
            step_m: 1.,
            width: hi - lo + 1,
            height: 17,
            elevations_m: &heights,
            rgba: &pixels,
        };
        let pose = SceneCamera {
            target_e_m: 8.,
            target_n_m: 8.,
            width_m: 4.,
            ..camera()
        };
        resolve_surface(grid, pose, 128, 128, || false).unwrap()
    };
    let dense = render(0, 16);
    for subset in [render(0, 12), render(4, 16)] {
        assert_eq!(subset.rgba, dense.rgba);
        assert_eq!(subset.depth, dense.depth);
        assert!(subset.pick(64, 96).is_none());
    }
}

#[test]
fn stop_is_polled_inside_large_triangles_and_staging_is_budgeted() {
    let polls = std::cell::Cell::new(0);
    let view = SceneCamera {
        width_m: 0.25,
        target_e_m: 100.5,
        target_n_m: 201.5,
        ..camera()
    };
    let result = resolve_surface(ramp(), view, 1920, 1080, || {
        polls.set(polls.get() + 1);
        polls.get() == 8
    });
    assert!(result.unwrap_err().contains("cancelled"));
    assert!(ramp().preview_bytes(1920, 1080).unwrap() >= 1920 * 1080 * 48);
}

#[test]
fn features_follow_the_selected_triangle_and_preserve_terrain_picking() {
    use crate::feature_override::SourcePath;
    use crate::scene_feature::SceneHeight::*;
    use features::FeatureOverlay;
    let grid = ramp();
    let point = [100.75, 201.5];
    assert_eq!(grid.feature_height(point, Ground), Some(3.25));
    assert_eq!(
        grid.feature_height(point, Relative { metres: 10. }),
        Some(13.25)
    );
    assert_eq!(
        grid.feature_height(point, Absolute { metres: 1200. }),
        Some(1200.)
    );
    let mut gap = RAMP;
    gap[4] = None;
    let hole = SurfaceGrid {
        elevations_m: &gap,
        ..grid
    };
    assert_eq!(hole.feature_height(point, Relative { metres: 10. }), None);
    assert_eq!(
        hole.feature_height(point, Absolute { metres: 12. }),
        Some(12.)
    );
    let mut image = resolve_surface(grid, camera(), 100, 100, || false).unwrap();
    let before = image.pick(50, 50);
    let item = FeatureOverlay {
        dash_pt: None,
        feature_id: uuid::Uuid::new_v4(),
        path: SourcePath::LineString(vec![[100., 201.], [102., 201.]]),
        height: Ground,
        color: crate::Color::BLACK,
    };
    image.draw_features(grid, &[item], None, &|| false).unwrap();
    assert_eq!(before, image.pick(50, 50));
    assert_eq!(image.rgba[(50 * 100 + 50) * 4], 0);
}

#[test]
fn saved_crop_clips_absolute_markers_and_routes_but_keeps_interior_gaps_crossable() {
    use crate::{Bbox, Color, feature_override::SourcePath, scene_feature::SceneHeight};
    use features::FeatureOverlay;

    // The NW cell is a real DEM gap. The crop's west edge crosses that gap.
    let mut dem = RAMP;
    dem[0] = None;
    let grid = SurfaceGrid {
        elevations_m: &dem,
        ..ramp()
    };
    let crop = Bbox::new(100.5, 200.5, 101.5, 201.5);
    let west = [100.25, 201.5];
    let edge = [100.5, 201.5];
    let east = [101.75, 201.5];
    let north = [100.5, 201.75];
    let south = [100.5, 200.25];
    for path in [
        SourcePath::MultiPoint(vec![west, edge, east, north, south]),
        SourcePath::MultiLineString(vec![vec![west, east], vec![north, south]]),
    ] {
        let item = FeatureOverlay {
            dash_pt: None,
            feature_id: uuid::Uuid::new_v4(),
            path,
            height: SceneHeight::Absolute { metres: 12. },
            color: Color::BLACK,
        };
        let mut image = resolve_surface(grid, camera(), 100, 100, || false).unwrap();
        let original = image.rgba.clone();
        image
            .draw_features(grid, &[item], Some(crop), &|| false)
            .unwrap();
        // At this scale 100.5 E and 201.5 N project exactly to (25, 25).
        let pixel = |x: usize, y: usize| (y * 100 + x) * 4;
        for (x, y) in [(12, 25), (87, 25), (25, 12), (25, 87)] {
            let i = pixel(x, y);
            assert_eq!(&image.rgba[i..i + 4], &original[i..i + 4]);
        }
        let i = pixel(25, 25);
        assert_eq!(&original[i..i + 4], &[0; 4]);
        assert_eq!(&image.rgba[i..i + 4], &[0, 0, 0, 255]);
        assert!(image.pick(25, 25).is_none());
    }
}

#[test]
fn polygon_drape_preserves_an_interior_ring() {
    use crate::feature_override::SourcePath;
    let ring = |r: f64| {
        vec![
            [101. - r, 201. - r],
            [101. + r, 201. - r],
            [101. + r, 201. + r],
            [101. - r, 201. + r],
            [101. - r, 201. - r],
        ]
    };
    let area = features::FeatureOverlay {
        dash_pt: None,
        feature_id: uuid::Uuid::new_v4(),
        path: SourcePath::Polygon(vec![ring(1.5), ring(0.25)]),
        height: crate::scene_feature::SceneHeight::Ground,
        color: crate::Color::BLACK,
    };
    let rgba = ramp().drape_areas(&[area], &|| false).unwrap();
    assert_eq!(rgba[0], 0);
    assert_eq!(rgba[16], 255);
}

#[test]
fn tiles_reproduce_one_plate_across_seams_gaps_and_oblique_ridges() {
    // Put a missing sample across both seams. Uneven ridges make the near
    // face occlude the back at low pitch. Vary alpha as well as RGB.
    let heights: Vec<_> = (0..35)
        .map(|i| (i != 17).then_some(((i * 13 + i * i) % 17) as f32 * 0.25))
        .collect();
    let colors: Vec<_> = (0..35_u8)
        .flat_map(|i| [7 * i, 250 - 6 * i, 110 + i, 32 + 5 * i])
        .collect();
    let grid = SurfaceGrid {
        width: 7,
        height: 5,
        elevations_m: &heights,
        rgba: &colors,
        ..ramp()
    };
    let [width, height] = [155, 103];
    for (heading_deg, depression_deg, exaggeration) in
        [(0., 90., 1.), (37.25, 28.5, 2.), (203., 50., 1.25)]
    {
        let view = SceneCamera {
            target_e_m: 103.,
            target_n_m: 200.,
            target_h_m: 2.,
            width_m: 7.,
            heading_deg,
            depression_deg,
            exaggeration,
            ..camera()
        };
        let whole = resolve_surface(grid, view, width, height, || false).unwrap();
        assert_eq!(whole.triangles, 40);
        if depression_deg == 90. {
            assert!(whole.pick(77, 51).is_none());
            assert!(whole.pick(78, 52).is_none());
            assert!(whole.pick(102, 52).is_some());
        }
        let mut covered = 0;
        for y0 in (0..height).step_by(26) {
            for x0 in (0..width).step_by(39) {
                let cols = (width - x0).min(39);
                let rows = (height - y0).min(26);
                let tile =
                    resolve_scene_tile(grid, view, [width, height], [x0, y0, cols, rows], || false)
                        .unwrap();
                assert_eq!(tile.pick(cols, 0), None);
                assert_eq!(tile.pick(0, rows), None);
                for y in 0..rows {
                    for x in 0..cols {
                        let (px, py) = (x0 + x, y0 + y);
                        let dst = ((py * width + px) * 4) as usize;
                        let src = ((y * cols + x) * 4) as usize;
                        assert_eq!(
                            &tile.rgba[src..src + 4],
                            &whole.rgba[dst..dst + 4],
                            "heading {heading_deg}, pixel ({px}, {py})"
                        );
                        let actual = tile.pick(x, y);
                        let expected = whole.pick(px, py);
                        assert_eq!(
                            actual, expected,
                            "heading {heading_deg}, pixel ({px}, {py})"
                        );
                        if actual.is_some() {
                            covered += 1;
                        }
                    }
                }
            }
        }
        assert!(covered > 0 && covered < width * height);
    }
}

#[test]
fn guide_page_crops_preserve_the_camera_scale_at_band_and_film_edges() {
    // 12 × 8 in at 300 ppi exceeds the preview pixel budget. Check both
    // sides of regular tile boundaries and the short final band analytically.
    let plate = [3600, 2400];
    for crop in [
        [0, 0, 1, 1],
        [896, 252, 8, 8],
        [1800, 1200, 1, 1],
        [2700, 2304, 900, 96],
    ] {
        let [x0, y0, width, height] = crop;
        let tile = resolve_scene_tile(ramp(), camera(), plate, crop, || false).unwrap();
        for y in [0, height - 1] {
            for x in [0, width - 1] {
                let hit = tile.pick(x, y).unwrap();
                let east = (f64::from(x0 + x) + 0.5 - 1800.) / 1800.;
                let north = (1200. - f64::from(y0 + y) - 0.5) / 1800.;
                close(hit.east_m, 101. + east);
                close(hit.north_m, 201. + north);
                close(hit.height_m, 3. + east + north);
                close(hit.depth_m, -east - north);
            }
        }
    }
}

#[test]
fn invalid_or_cancelled_tiles_never_return_a_partial_plate() {
    for (plate, crop) in [
        ([8, 6], [0, 0, 0, 1]),
        ([8, 6], [7, 0, 2, 1]),
        ([8, 6], [0, 5, 1, 2]),
        ([8, 6], [u32::MAX, 0, 2, 1]),
        ([8, 6], [0, u32::MAX, 1, 2]),
        ([32769, 6], [0, 0, 1, 1]),
        ([8, 32769], [0, 0, 1, 1]),
        ([3600, 2400], [0, 0, 3600, 1]),
        ([3600, 2400], [0, 0, 2048, 1025]),
    ] {
        assert!(resolve_scene_tile(ramp(), camera(), plate, crop, || false).is_err());
    }
    let polls = std::cell::Cell::new(0);
    let tile = resolve_scene_tile(
        ramp(),
        camera(),
        [3600, 2400],
        [1800, 1280, 900, 256],
        || {
            polls.set(polls.get() + 1);
            polls.get() >= 8
        },
    );
    assert!(tile.unwrap_err().contains("cancelled"));
}

#[test]
fn completed_preview_rejects_mismatched_planes_and_impossible_pick_states() {
    let build = |depth: Vec<f64>, ids: Vec<u32>| {
        ResolvedSurface::from_preview(
            camera(),
            2,
            1,
            2,
            vec![0; 8],
            ids.into_iter().zip(depth),
            || false,
        )
    };
    let valid = build(vec![0., f64::INFINITY], vec![1, u32::MAX]).unwrap();
    assert_eq!(valid.dimensions(), [2, 1]);
    assert_eq!(valid.pick(0, 0).unwrap().triangle_id, 1);
    assert!(valid.pick(1, 0).is_none());
    assert!(build(vec![0.], vec![0, 1]).is_err());
    assert!(build(vec![0., 0.], vec![0]).is_err());
    assert!(build(vec![0., 0.], vec![0, u32::MAX]).is_err());
    assert!(build(vec![f64::NAN, 0.], vec![0, 1]).is_err());
    assert!(build(vec![0., f64::INFINITY], vec![0, 1]).is_err());
}
