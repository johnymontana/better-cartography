use super::*;

fn grid<'a>(
    side: u32,
    step: u32,
    offset: u32,
    z: &'a [Option<f32>],
    colors: &'a [u8],
) -> SurfaceGrid<'a> {
    SurfaceGrid {
        width: side,
        height: side,
        west_m: 500_000. + f64::from(offset),
        north_m: 4_850_000. - f64::from(offset),
        step_m: f64::from(step),
        elevations_m: z,
        rgba: colors,
        baked: true,
    }
}

fn camera(s: u32) -> SceneCamera {
    SceneCamera {
        target_e_m: 500_000. + f64::from(3 * s),
        target_n_m: 4_850_000. - f64::from(3 * s),
        target_h_m: 0.,
        width_m: f64::from(6 * s + 1),
        heading_deg: 0.,
        depression_deg: 90.,
        pivot_m: 0.,
        exaggeration: 1.,
    }
}

fn patch<'a>(s: u32, z: &'a [Option<f32>], colors: &'a [u8]) -> FocusPatch<'a> {
    FocusPatch {
        start: [1, 1],
        stride: s,
        grid: grid(4 * s + 1, 1, s, z, colors),
    }
}

#[test]
fn all_four_seams_share_native_heights_and_colors_without_cracks() {
    let overview = grid(7, 2, 0, &[Some(3.); 49], &[255; 196]);
    let mut heights = [Some(3.); 81];
    let mut colors = [255; 324];
    let samples = [(4, 5), (5, 4), (8, 5), (5, 8)];
    for (x, y) in samples {
        let i = ((y - 2) * 9 + x - 2) as usize;
        heights[i] = Some(7.);
        colors[i * 4] = 12;
    }
    let patch = patch(2, &heights, &colors);
    let frame = resolve_refined_surface(overview, patch, camera(2), 13, 13, || false).unwrap();
    // 36 coarse cells minus 4 replaced, 8 added fan triangles, 16 fine cells.
    assert_eq!(frame.triangles, 64 + 8 + 32);
    assert!(frame.rgba.chunks_exact(4).all(|pixel| pixel[3] == 255));
    for (x, y) in samples {
        assert_eq!(frame.pick(x, y).unwrap().height_m, 7.);
        assert_eq!(frame.rgba[((y * 13 + x) * 4) as usize], 12);
    }
    // Every interior edge, including the little segments of each fan,
    // occurs twice in opposite order. A T-junction would leave unmatched IDs.
    let mesh = Mesh::new(overview, patch, &|| false).unwrap();
    let mut edges = std::collections::BTreeMap::new();
    mesh.faces(&|| false, |[a, b, c], _| {
        for (i, j) in [(a, b), (b, c), (c, a)] {
            *edges.entry((i.min(j), i.max(j))).or_insert(0i32) += if i < j { 1 } else { -1 };
        }
        Ok(())
    })
    .unwrap();
    let exterior: Vec<_> = edges.into_iter().filter(|(_, v)| *v != 0).collect();
    assert_eq!(exterior.len(), 24);
    for ((i, j), _) in exterior {
        let [a, b, _] = mesh.point(i);
        let [c, d, _] = mesh.point(j);
        assert!((a == c && (a == 0. || a == 12.)) || (b == d && (b == 0. || b == 12.)));
    }
}

#[test]
fn stitched_plane_matches_dense_reference_at_oblique_angles_and_odd_strides() {
    let ramp = |side: u32, offset: u32, step: u32| -> Vec<Option<f32>> {
        (0..side * side)
            .map(|i| {
                let x = offset + i % side * step;
                let y = offset + i / side * step;
                Some((x as f32 - y as f32) / 32.)
            })
            .collect()
    };
    for s in [2u32, 3, 8] {
        let n = 6 * s + 1;
        let cc = [110; 4 * 49];
        let fc = vec![110; 4 * (4 * s + 1).pow(2) as usize];
        let dc = vec![110; 4 * (n * n) as usize];
        let cz = ramp(7, 0, s);
        let fz = ramp(4 * s + 1, s, 1);
        let dz = ramp(n, 0, 1);
        let mut coarse = grid(7, s, 0, &cz, &cc);
        let mut detail = patch(s, &fz, &fc);
        let mut dense = grid(n, 1, 0, &dz, &dc);
        // Exercise summed physical normals on the actual transition faces.
        coarse.baked = false;
        detail.grid.baked = false;
        dense.baked = false;
        for (heading_deg, depression_deg) in [(13., 10.), (270., 25.), (41., 90.)] {
            let mut pose = camera(s);
            pose.heading_deg = heading_deg;
            pose.depression_deg = depression_deg;
            pose.target_e_m += 0.067;
            pose.target_n_m -= 0.137;
            let expected = super::super::resolve_surface(dense, pose, 123, 91, || false).unwrap();
            let got = resolve_refined_surface(coarse, detail, pose, 123, 91, || false).unwrap();
            assert!(got.pick(61, 45).is_some());
            assert_eq!(got.rgba, expected.rgba);
            for (a, b) in got.depth.iter().zip(expected.depth) {
                assert!(*a == b || (a - b).abs() < 1e-8);
            }
        }
    }
}

#[test]
fn gaps_inside_the_patch_on_the_seam_and_in_its_ring_are_never_filled() {
    let grid = grid(7, 2, 0, &[Some(0.); 49], &[255; 196]);
    for (x, y) in [(5, 5), (4, 7), (3, 5), (2, 5)] {
        let mut heights = [Some(0.); 81];
        heights[((y - 2) * 9 + x - 2) as usize] = None;
        let detail = patch(2, &heights, &[255; 324]);
        let frame = resolve_refined_surface(grid, detail, camera(2), 13, 13, || false).unwrap();
        assert_eq!(frame.pick(x, y), None);
        assert_eq!(frame.rgba[((y * 13 + x) * 4 + 3) as usize], 0);
        assert!(frame.pick(11, 11).is_some());
    }
}

#[test]
fn foreground_outside_the_focus_can_occlude_the_entire_focus() {
    let mut heights = [Some(0.); 49];
    heights[42..].fill(Some(8.));
    let overview = grid(7, 2, 0, &heights, &[255; 196]);
    let detail = patch(2, &[Some(0.); 81], &[255; 324]);
    let mut pose = camera(2);
    pose.depression_deg = 45.;
    let frame = resolve_refined_surface(overview, detail, pose, 13, 13, || false).unwrap();
    let hit = frame.pick(6, 6).unwrap();
    // In the centre ray, h = y-6 and the southern ramp is h = 4(y-10).
    assert!((hit.height_m - 16. / 3.).abs() < 1e-8);
    assert!(hit.triangle_id < 72);
}

#[test]
fn mismatched_samples_registration_and_cancelled_traversals_cannot_publish() {
    let overview = grid(7, 2, 0, &[Some(0.); 49], &[255; 196]);
    let detail = patch(2, &[Some(0.); 81], &[255; 324]);
    let render = |patch| resolve_refined_surface(overview, patch, camera(2), 13, 13, || false);
    assert!(resolve_refined_surface(overview, detail, camera(2), u32::MAX, 2, || false).is_err());
    assert!(
        render(FocusPatch {
            start: [u32::MAX, 1],
            ..detail
        })
        .is_err()
    );
    assert!(
        render(FocusPatch {
            stride: 0,
            ..detail
        })
        .is_err()
    );
    let mut shifted = detail;
    shifted.grid.west_m += 0.5;
    assert!(render(shifted).is_err());
    let stale = patch(2, &[Some(1.); 81], &[255; 324]);
    assert!(render(stale).is_err());
    let count = std::cell::Cell::new(0);
    let result = resolve_refined_surface(overview, detail, camera(2), 13, 13, || {
        count.set(count.get() + 1);
        count.get() >= 30
    });
    assert!(result.unwrap_err().contains("cancelled"));
}
