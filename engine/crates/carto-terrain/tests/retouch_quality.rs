//! Independent literal oracles for artwork, not golden output made by replay.
//! Tile comparisons supplement (rather than replace) these numerical answers.
use carto_core::{Crs, terrain::*};
use carto_terrain::{
    TerrainReadControl, TerrainReadError,
    retouch::{PreparedStroke, RetouchField, RetouchWork},
};

fn grid(width: u64, height: u64) -> ProcessingGrid {
    ProcessingGrid {
        crs: Crs::Epsg { code: 2056 },
        origin: [2_600_000., 1_200_000.],
        resolution_m: 1.,
        width,
        height,
    }
}
fn window(x: i64, y: i64, width: u32, height: u32) -> GridWindow {
    GridWindow {
        x,
        y,
        width,
        height,
    }
}
fn control() -> TerrainReadControl {
    TerrainReadControl::new(16 << 20).unwrap()
}
fn stroke(
    mode: TerrainBrushMode,
    radius: f64,
    hardness: f64,
    strength: f64,
    points: &[[f64; 2]],
) -> TerrainStrokeV1 {
    TerrainStrokeV1 {
        version: RETOUCH_VERSION,
        mode,
        brush: TerrainBrushV1 {
            radius_m: radius,
            hardness,
            strength,
        },
        points: points
            .iter()
            .map(|&p| TerrainEditPoint::from_pixel_corner(p).unwrap())
            .collect(),
    }
}
fn replay(
    grid: &ProcessingGrid,
    window: GridWindow,
    kind: TerrainRetouchKind,
    strokes: &[TerrainStrokeV1],
    c: &TerrainReadControl,
) -> RetouchField {
    let mut field = RetouchField::new(grid, kind, window, c).unwrap();
    let mut work = RetouchWork::new(100_000_000);
    for stroke in strokes {
        field
            .apply(&PreparedStroke::new(stroke, grid, c).unwrap(), &mut work, c)
            .unwrap();
    }
    field
}
fn scalar(tile: &TerrainTile) -> &[f32] {
    match &tile.values {
        TerrainValues::ScalarShade(v) | TerrainValues::Mask(v) => v,
        _ => panic!("unexpected terrain value type"),
    }
}

#[test]
fn hard_disks_count_literal_subcells_instead_of_sampling_only_the_centre() {
    let g = grid(3, 3);
    let c = control();
    // Relative subcell coordinates are ±1/8 and ±3/8. The inner four
    // have squared distance 2/64, the next eight 10/64, outer four 18/64.
    for (radius, expected) in [(0.125, 0.), (0.25, 0.25), (0.5, 0.75), (0.75, 1.)] {
        let s = stroke(TerrainBrushMode::PaintMask, radius, 1., 1., &[[1.5, 1.5]]);
        let field = replay(&g, window(1, 1, 1, 1), TerrainRetouchKind::Mask, &[s], &c);
        assert_eq!(field.coefficients(), &[[expected, 0.]], "radius {radius}");
        let tile = field.into_mask(&c).unwrap();
        assert_eq!(scalar(&tile), &[expected as f32]);
        assert_eq!(tile.valid, [true]);
        assert_eq!(tile.filled, [false]);
    }
}

#[test]
fn horizontal_capsule_has_literal_smoothstep_and_exclusive_radius_answers() {
    let g = grid(8, 3);
    let c = control();
    for (radius, hardness, strength, expected) in [
        // Subcell distances from y=1.5 are 1/8 and3/8, each eight times.
        // Smoothstep at 1/4,3/4 gives 5/32,27/32; their mean is1/2.
        (0.5, 0., 1., 0.5),
        (0.5, 0.5, 1., 0.75),
        (0.5, 0.5, 0.5, 0.375),
        // Exactly-on-radius donors are zero even for a fully hard brush.
        (0.125, 1., 1., 0.),
        (0.375, 1., 1., 0.5),
    ] {
        let s = stroke(
            TerrainBrushMode::Lighten,
            radius,
            hardness,
            strength,
            &[[0., 1.5], [8., 1.5]],
        );
        let field = replay(&g, window(3, 1, 1, 1), TerrainRetouchKind::Shade, &[s], &c);
        assert_eq!(field.coefficients(), &[[expected, expected]]);
    }
}

#[test]
fn shade_replay_has_literal_ordered_affine_coefficients_and_erase_restores_input() {
    let g = grid(1, 1);
    let c = control();
    let full = |mode, strength| stroke(mode, 2., 1., strength, &[[0.5, 0.5]]);
    let sequence = [
        full(TerrainBrushMode::Lighten, 0.5),
        full(TerrainBrushMode::Darken, 0.5),
        full(TerrainBrushMode::EraseShade, 0.5),
    ];
    let field = replay(
        &g,
        window(0, 0, 1, 1),
        TerrainRetouchKind::Shade,
        &sequence,
        &c,
    );
    assert_eq!(field.coefficients(), &[[0.375, 0.125]]);
    for (input, expected) in [(0., 0.125), (0.25, 0.28125), (0.5, 0.4375), (1., 0.75)] {
        let tile = TerrainTile {
            window: window(0, 0, 1, 1),
            values: TerrainValues::ScalarShade(vec![input]),
            valid: vec![true],
            filled: vec![false],
        };
        assert_eq!(scalar(&field.apply_shade(&tile, &c).unwrap()), &[expected]);
    }
    let reverse = replay(
        &g,
        window(0, 0, 1, 1),
        TerrainRetouchKind::Shade,
        &[
            full(TerrainBrushMode::Darken, 0.5),
            full(TerrainBrushMode::Lighten, 0.5),
        ],
        &c,
    );
    assert_eq!(reverse.coefficients(), &[[0.75, 0.5]]);
    let erased = replay(
        &g,
        window(0, 0, 1, 1),
        TerrainRetouchKind::Shade,
        &[
            sequence[0].clone(),
            sequence[1].clone(),
            full(TerrainBrushMode::EraseShade, 1.),
        ],
        &c,
    );
    assert_eq!(erased.coefficients(), &[[0., 0.]]);
}

#[test]
fn mask_paint_erase_is_ordered_coverage_and_preserves_valid_zero() {
    let g = grid(3, 1);
    let c = control();
    let full = |mode| stroke(mode, 0.75, 1., 0.5, &[[1.5, 0.5]]);
    let field = replay(
        &g,
        window(-1, 0, 5, 1),
        TerrainRetouchKind::Mask,
        &[
            full(TerrainBrushMode::PaintMask),
            full(TerrainBrushMode::PaintMask),
            full(TerrainBrushMode::EraseMask),
        ],
        &c,
    );
    let tile = field.into_mask(&c).unwrap();
    assert_eq!(scalar(&tile)[2], 0.375);
    assert_eq!(tile.valid, [false, true, true, true, false]);
    assert!(tile.filled.iter().all(|v| !v));
    let empty = replay(&g, window(0, 0, 3, 1), TerrainRetouchKind::Mask, &[], &c)
        .into_mask(&c)
        .unwrap();
    assert_eq!(scalar(&empty), &[0., 0., 0.]);
    assert!(empty.valid.iter().all(|v| *v));
}

#[test]
fn shade_validity_filled_provenance_and_black_survive_retouch() {
    let g = grid(4, 1);
    let c = control();
    let s = stroke(TerrainBrushMode::Lighten, 8., 1., 0.5, &[[2., 0.5]]);
    let field = replay(&g, window(0, 0, 4, 1), TerrainRetouchKind::Shade, &[s], &c);
    let source = TerrainTile {
        window: window(-1, 0, 6, 1),
        values: TerrainValues::ScalarShade(vec![0., 0., 0.25, 0.5, 1., 0.]),
        valid: vec![false, true, true, false, true, false],
        filled: vec![false, false, true, false, false, false],
    };
    let tile = field.apply_shade(&source, &c).unwrap();
    assert_eq!(scalar(&tile), &[0.5, 0.625, 0., 1.]);
    assert_eq!(tile.valid, [true, true, false, true]);
    assert_eq!(tile.filled, [false, true, false, false]);
    let neutral = replay(&g, window(0, 0, 4, 1), TerrainRetouchKind::Shade, &[], &c);
    assert_eq!(
        scalar(&neutral.apply_shade(&source, &c).unwrap())[0].to_bits(),
        0f32.to_bits()
    );
}

#[test]
fn batching_collinearity_direction_and_overlap_do_not_repeat_stroke_strength() {
    let g = grid(17, 17);
    let c = control();
    let points = [
        vec![[2., 2.], [14., 14.]],
        vec![
            [2., 2.],
            [2., 2.],
            [5., 5.],
            [8., 8.],
            [14., 14.],
            [14., 14.],
        ],
        vec![[14., 14.], [2., 2.]],
        vec![[2., 2.], [14., 14.], [2., 2.], [14., 14.]],
    ];
    let render = |points: &[[f64; 2]]| {
        replay(
            &g,
            window(0, 0, 17, 17),
            TerrainRetouchKind::Shade,
            &[stroke(TerrainBrushMode::Darken, 2.25, 0.5, 0.5, points)],
            &c,
        )
        .coefficients()
        .to_vec()
    };
    let expected = render(&points[0]);
    for points in &points[1..] {
        assert_eq!(render(points), expected);
    }
    // A repeated *stroke* is different from duplicate events in one stroke.
    let s = stroke(TerrainBrushMode::Darken, 2.25, 0.5, 0.5, &points[0]);
    let repeated = replay(
        &g,
        window(0, 0, 17, 17),
        TerrainRetouchKind::Shade,
        &[s.clone(), s],
        &c,
    );
    assert_eq!(expected[8 * 17 + 8], [0.5, 0.]);
    assert_eq!(repeated.coefficients()[8 * 17 + 8], [0.75, 0.]);
}

#[test]
fn quantization_uses_declared_half_ties_and_normalizes_only_redundant_points() {
    assert_eq!(
        TerrainEditPoint::from_pixel_corner([0.5 / 1024., -0.5 / 1024.]).unwrap(),
        TerrainEditPoint { x: 1, y: -1 }
    );
    assert_eq!(
        TerrainEditPoint::from_pixel_corner([1.5 / 1024., -1.5 / 1024.]).unwrap(),
        TerrainEditPoint { x: 2, y: -2 }
    );
    for x in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 1e30] {
        assert!(TerrainEditPoint::from_pixel_corner([x, 0.]).is_err());
    }
    let g = grid(17, 17);
    let c = control();
    let s = stroke(
        TerrainBrushMode::Lighten,
        1.,
        1.,
        1.,
        &[[1., 1.], [1., 1.], [3., 3.], [5., 5.], [3., 3.]],
    );
    let prepared = PreparedStroke::new(&s, &g, &c).unwrap();
    assert_eq!(
        prepared.stroke().points,
        [s.points[0], s.points[3], s.points[4]]
    );
    assert_eq!(
        prepared.bounds(),
        TerrainStrokeBounds {
            min: [0, 0],
            max: [6, 6]
        }
    );
}

#[test]
fn physical_radius_and_absolute_large_lattice_translation_preserve_coverage() {
    let c = control();
    let base = stroke(
        TerrainBrushMode::PaintMask,
        0.5,
        0.5,
        1.,
        &[[0., 1.5], [8., 1.5]],
    );
    let expected = replay(
        &grid(8, 3),
        window(0, 0, 8, 3),
        TerrainRetouchKind::Mask,
        std::slice::from_ref(&base),
        &c,
    )
    .coefficients()
    .to_vec();
    let mut metre_grid = grid(8, 3);
    metre_grid.resolution_m = 30.;
    let mut metres = base.clone();
    metres.brush.radius_m *= 30.;
    assert_eq!(
        replay(
            &metre_grid,
            window(0, 0, 8, 3),
            TerrainRetouchKind::Mask,
            &[metres],
            &c
        )
        .coefficients(),
        expected
    );
    // This is still inside the declared exact tick bound and requires no
    // allocation proportional to the address or declared geographical area.
    let offset = 1_i64 << 30;
    let translated = stroke(
        TerrainBrushMode::PaintMask,
        0.5,
        0.5,
        1.,
        &[
            [offset as f64, offset as f64 + 1.5],
            [offset as f64 + 8., offset as f64 + 1.5],
        ],
    );
    let huge = grid(offset as u64 + 8, offset as u64 + 3);
    assert_eq!(
        replay(
            &huge,
            window(offset, offset, 8, 3),
            TerrainRetouchKind::Mask,
            &[translated],
            &c
        )
        .coefficients(),
        expected
    );
}

#[test]
fn four_tile_crossing_replays_bit_exactly_with_irregular_reversed_and_cold_windows() {
    let g = grid(513, 513);
    let c = control();
    let strokes = [
        stroke(
            TerrainBrushMode::Lighten,
            3.5,
            0.25,
            0.6,
            &[[250.5, 249.5], [266.5, 267.5]],
        ),
        stroke(TerrainBrushMode::Darken, 2.25, 0.75, 0.4, &[[256., 256.]]),
        stroke(
            TerrainBrushMode::EraseShade,
            1.75,
            0.,
            0.25,
            &[[261., 254.], [254., 261.]],
        ),
    ];
    let full = replay(
        &g,
        window(-2, -2, 517, 517),
        TerrainRetouchKind::Shade,
        &strokes,
        &c,
    );
    let cuts = [-2, 0, 127, 255, 256, 263, 511, 515];
    let mut windows = Vec::new();
    for ys in cuts.windows(2) {
        for xs in cuts.windows(2) {
            windows.push(window(
                xs[0],
                ys[0],
                (xs[1] - xs[0]) as u32,
                (ys[1] - ys[0]) as u32,
            ));
        }
    }
    for reverse in [false, true] {
        if reverse {
            windows.reverse();
        }
        for &part in &windows {
            let cold = control();
            let tile = replay(&g, part, TerrainRetouchKind::Shade, &strokes, &cold);
            for row in 0..part.height as usize {
                for col in 0..part.width as usize {
                    let whole = (part.y + row as i64 + 2) as usize * 517
                        + (part.x + col as i64 + 2) as usize;
                    assert_eq!(
                        tile.coefficients()[row * part.width as usize + col],
                        full.coefficients()[whole]
                    );
                }
            }
        }
    }
    assert_eq!(full.coefficients()[0], [0., 0.]);
    assert!(full.coefficients().iter().any(|[d, _]| *d > 0.));
}

#[test]
fn work_refusal_is_before_mutation_and_zero_strength_spends_no_distance_work() {
    let g = grid(1, 1);
    let c = control();
    let s = stroke(TerrainBrushMode::PaintMask, 1., 1., 1., &[[0.5, 0.5]]);
    let p = PreparedStroke::new(&s, &g, &c).unwrap();
    let mut field =
        RetouchField::new(&g, TerrainRetouchKind::Mask, window(0, 0, 1, 1), &c).unwrap();
    let mut denied = RetouchWork::new(15);
    assert!(matches!(
        field.apply(&p, &mut denied, &c),
        Err(TerrainReadError::UnsupportedFootprint(_))
    ));
    assert_eq!(field.coefficients(), &[[0., 0.]]);
    assert_eq!(denied.used(), 0);
    let mut exact = RetouchWork::new(16);
    field.apply(&p, &mut exact, &c).unwrap();
    assert_eq!(exact.used(), 16);
    let mut zero = s;
    zero.brush.strength = 0.;
    let mut no_work = RetouchWork::new(0);
    field
        .apply(
            &PreparedStroke::new(&zero, &g, &c).unwrap(),
            &mut no_work,
            &c,
        )
        .unwrap();
    assert_eq!(no_work.used(), 0);
    assert_eq!(field.coefficients(), &[[1., 0.]]);
}

#[test]
fn local_window_on_huge_grid_retains_and_releases_its_budget_and_cancels() {
    let g = grid(1_000_000_000, 1_000_000_000);
    let c = TerrainReadControl::new(4096).unwrap();
    let s = stroke(
        TerrainBrushMode::PaintMask,
        1.,
        0.5,
        1.,
        &[[400_000.5, 700_000.5]],
    );
    let prepared = PreparedStroke::new(&s, &g, &c).unwrap();
    let mut field = RetouchField::new(
        &g,
        TerrainRetouchKind::Mask,
        window(400_000, 700_000, 2, 2),
        &c,
    )
    .unwrap();
    field
        .apply(&prepared, &mut RetouchWork::new(1024), &c)
        .unwrap();
    assert!(c.used_bytes() > 0 && c.peak_bytes() <= 4096);
    let tile = field.into_mask(&c).unwrap();
    drop(prepared);
    assert!(c.used_bytes() > 0, "the returned tile retains its charge");
    drop(tile);
    assert_eq!(c.used_bytes(), 0);
    let tiny = TerrainReadControl::new(1).unwrap();
    assert!(matches!(
        PreparedStroke::new(&s, &g, &tiny),
        Err(TerrainReadError::BudgetExceeded { .. })
    ));
    assert!(matches!(
        RetouchField::new(&g, TerrainRetouchKind::Mask, window(0, 0, 1, 1), &tiny),
        Err(TerrainReadError::BudgetExceeded { .. })
    ));
    let mut field = RetouchField::new(
        &g,
        TerrainRetouchKind::Mask,
        window(400_000, 700_000, 2, 2),
        &c,
    )
    .unwrap();
    let prepared = PreparedStroke::new(&s, &g, &c).unwrap();
    c.cancel();
    assert!(matches!(
        field.apply(&prepared, &mut RetouchWork::new(1024), &c),
        Err(TerrainReadError::Cancelled)
    ));
    assert!(field.coefficients().iter().all(|v| *v == [0., 0.]));
    assert!(matches!(
        field.into_mask(&c),
        Err(TerrainReadError::Cancelled)
    ));
    assert!(matches!(
        PreparedStroke::new(&s, &g, &c),
        Err(TerrainReadError::Cancelled)
    ));
    drop(prepared);
    assert_eq!(c.used_bytes(), 0);
}
