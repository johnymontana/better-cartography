//! Independent rational coverage and display-encoding oracles for ColorSamplingV1.
//! These tests use literal source cells/areas, not another polygon clipper.
use carto_terrain::{
    TerrainReadControl, TerrainReadError,
    color_sampling::{ColorSamplerV1, ColorSamplingLimits, linear_premultiplied_to_rgba8},
    tint::linear_premultiplied,
};

fn control() -> TerrainReadControl {
    TerrainReadControl::new(1 << 20).unwrap()
}
fn make_sampler(control: &TerrainReadControl) -> ColorSamplerV1 {
    ColorSamplerV1::new(ColorSamplingLimits::default(), control).unwrap()
}
fn rect(x: f64, y: f64, width: f64, height: f64) -> [[f64; 2]; 4] {
    [
        [x, y],
        [x + width, y],
        [x + width, y + height],
        [x, y + height],
    ]
}
fn close(actual: [f64; 4], expected: [f64; 4]) {
    for (a, b) in actual.into_iter().zip(expected) {
        assert!((a - b).abs() < 2e-14, "{actual:?} != {expected:?}");
    }
}

#[test]
fn area_uses_full_footprint_and_preserves_transparent_and_black_support() {
    let mut sampler = make_sampler(&control());
    let mut calls = Vec::new();
    let value = sampler
        .sample_area(rect(-1.0, 0.0, 2.0, 1.0), |x, y| {
            calls.push((x, y));
            Ok((x == 0).then_some([0.5, 0.25, 0.0, 0.5]))
        })
        .unwrap();
    assert_eq!(calls, [(-1, 0), (0, 0)]);
    assert_eq!(value, [0.25, 0.125, 0.0, 0.25]);
    assert_eq!(sampler.contributions(), 2);
    // Premultiplied over black/white: partial source coverage affects alpha,
    // not the unpremultiplied donor color. No valid-only renormalization.
    close(
        std::array::from_fn(|i| {
            if i == 3 {
                1.0
            } else {
                value[i] + 1.0 - value[3]
            }
        }),
        [1.0, 0.875, 0.75, 1.0],
    );
    assert_eq!(
        linear_premultiplied_to_rgba8(value).unwrap(),
        [255, 188, 0, 64]
    );
    let black = sampler
        .sample_area(rect(0.0, 0.0, 1.0, 1.0), |_, _| {
            Ok(Some([0.0, 0.0, 0.0, 1.0]))
        })
        .unwrap();
    assert_eq!(black, [0.0, 0.0, 0.0, 1.0]);
    let transparent = sampler
        .sample_area(rect(0.0, 0.0, 1.0, 1.0), |_, _| Ok(Some([0.0; 4])))
        .unwrap();
    let absent = sampler
        .sample_area(rect(0.0, 0.0, 1.0, 1.0), |_, _| Ok(None))
        .unwrap();
    assert_eq!(transparent, [0.0; 4]);
    assert_eq!(absent, [0.0; 4]);
}

#[test]
fn rectangular_and_rotated_overlap_have_literal_rational_weights() {
    let mut sampler = make_sampler(&control());
    // Red cell [0,1] has 3/4 overlap, blue [1,2] has 1/4.
    let value = sampler
        .sample_area(rect(0.25, 0.0, 1.0, 1.0), |x, _| {
            Ok(Some(if x == 0 {
                [1.0, 0.0, 0.0, 1.0]
            } else {
                [0.0, 0.0, 1.0, 1.0]
            }))
        })
        .unwrap();
    assert_eq!(value, [0.75, 0.0, 0.25, 1.0]);
    // Diamond area 2; each of four unit-cell quadrants contributes area 1/2.
    let diamond = [[1.0, 0.0], [2.0, 1.0], [1.0, 2.0], [0.0, 1.0]];
    let mut calls = Vec::new();
    let actual = sampler
        .sample_area(diamond, |x, y| {
            calls.push((x, y));
            Ok(Some(match (x, y) {
                (0, 0) => [1.0, 0.0, 0.0, 1.0],
                (1, 0) => [0.0, 1.0, 0.0, 1.0],
                (0, 1) => [0.0, 0.0, 1.0, 1.0],
                _ => [0.0, 0.0, 0.0, 1.0],
            }))
        })
        .unwrap();
    assert_eq!(calls, [(0, 0), (1, 0), (0, 1), (1, 1)]);
    assert_eq!(actual, [0.25, 0.25, 0.25, 1.0]);
    // A rotated rectangle crosses nine candidate cells. A constant field
    // verifies conservation independently of the per-cell clipping weights.
    let quad = [[0.0, 0.5], [2.0, 0.0], [2.5, 2.0], [0.5, 2.5]];
    let constant = sampler
        .sample_area(quad, |_, _| Ok(Some([0.125, 0.25, 0.375, 0.5])))
        .unwrap();
    close(constant, [0.125, 0.25, 0.375, 0.5]);
}

#[test]
fn area_canonicalizes_quad_start_winding_and_large_integer_origin() {
    let control = control();
    let quad = [[0.125, 0.5], [2.0, 0.125], [2.5, 2.0], [0.5, 2.375]];
    let field = |x: i64, y: i64| Ok(Some([((x + 2 * y) % 4) as f32 / 4.0, 0.0, 0.0, 1.0]));
    let expected = make_sampler(&control).sample_area(quad, field).unwrap();
    for reversed in [false, true] {
        for start in 0..4 {
            let mut reordered = quad;
            if reversed {
                reordered.reverse();
            }
            reordered.rotate_left(start);
            let actual = make_sampler(&control)
                .sample_area(reordered, field)
                .unwrap();
            assert_eq!(actual.map(f64::to_bits), expected.map(f64::to_bits));
        }
    }
    let offset = 1_i64 << 32;
    let shifted = quad.map(|p| [p[0] + offset as f64, p[1] - offset as f64]);
    let actual = make_sampler(&control)
        .sample_area(shifted, |x, y| field(x - offset, y + offset))
        .unwrap();
    assert_eq!(actual.map(f64::to_bits), expected.map(f64::to_bits));
}

#[test]
fn bilinear_centres_half_cells_and_zero_weight_donors_are_exact() {
    let mut sampler = make_sampler(&control());
    let mut calls = Vec::new();
    let exact = sampler
        .sample_bilinear([7.5, -2.5], |x, y| {
            calls.push((x, y));
            Ok(Some([0.25, 0.5, 0.0, 0.5]))
        })
        .unwrap();
    assert_eq!(exact, [0.25, 0.5, 0.0, 0.5]);
    assert_eq!(calls, [(7, -3)]);
    assert_eq!(sampler.contributions(), 1);
    calls.clear();
    let edge = sampler
        .sample_bilinear([0.0, 0.5], |x, y| {
            calls.push((x, y));
            Ok((x >= 0).then_some([1.0; 4]))
        })
        .unwrap();
    assert_eq!(edge, [0.5; 4]);
    assert_eq!(calls, [(-1, 0), (0, 0)]);
    assert_eq!(
        linear_premultiplied_to_rgba8(edge).unwrap(),
        [255, 255, 255, 128]
    );
    calls.clear();
    let corner = sampler
        .sample_bilinear([0.0, 0.0], |x, y| {
            calls.push((x, y));
            Ok((x == 0 && y == 0).then_some([0.0, 0.0, 0.5, 0.5]))
        })
        .unwrap();
    assert_eq!(calls, [(-1, -1), (0, -1), (-1, 0), (0, 0)]);
    assert_eq!(corner, [0.0, 0.0, 0.125, 0.125]);
}

#[test]
fn checkerboard_reduction_averages_linear_light_and_missing_shore_does_not_darken() {
    let mut sampler = make_sampler(&control());
    let average = sampler
        .sample_area(rect(0.0, 0.0, 8.0, 8.0), |x, y| {
            let v = ((x + y) % 2) as f32;
            Ok(Some([v, v, v, 1.0]))
        })
        .unwrap();
    assert_eq!(average, [0.5, 0.5, 0.5, 1.0]);
    assert_eq!(
        linear_premultiplied_to_rgba8(average).unwrap(),
        [188, 188, 188, 255]
    );
    let coast = sampler
        .sample_area(rect(0.0, 0.0, 8.0, 8.0), |x, _| {
            Ok((x < 4).then_some([0.25, 0.25, 0.25, 0.5]))
        })
        .unwrap();
    assert_eq!(coast, [0.125, 0.125, 0.125, 0.25]);
    assert_eq!(
        linear_premultiplied_to_rgba8(coast).unwrap(),
        [188, 188, 188, 64]
    );
}

#[test]
fn thin_ill_conditioned_quads_never_fabricate_transparency() {
    for width in [1e-12, 1e-10, 1e-8] {
        let quad = [[0.0, 0.0], [width, 0.0], [64.0, 64.0], [64.0 - width, 64.0]];
        let actual = make_sampler(&control()).sample_area(quad, |_, _| Ok(Some([1.0; 4])));
        match actual {
            Ok(color) => {
                for channel in color {
                    assert!((channel - 1.0).abs() <= 64.0 * f64::EPSILON);
                }
            }
            Err(TerrainReadError::UnsupportedFootprint(_)) => {}
            other => panic!("unexpected thin-footprint result: {other:?}"),
        }
    }
}

#[test]
fn rgba8_transfer_is_unpremultiplied_with_explicit_transparent_rounding() {
    assert_eq!(linear_premultiplied_to_rgba8([0.0; 4]).unwrap(), [0; 4]);
    assert_eq!(
        linear_premultiplied_to_rgba8([0.25, 0.25, 0.25, 0.5]).unwrap(),
        [188, 188, 188, 128]
    );
    assert_eq!(
        linear_premultiplied_to_rgba8([0.0031308, 0.0, 1.0, 1.0]).unwrap(),
        [10, 0, 255, 255]
    );
    assert_eq!(
        linear_premultiplied_to_rgba8([0.001, 0.0, 0.0, 0.001]).unwrap(),
        [0; 4]
    );
    for byte in 0..=255 {
        let s = f64::from(byte) / 255.0;
        let linear = linear_premultiplied([s, s, s, 0.5]);
        assert_eq!(
            linear_premultiplied_to_rgba8(linear).unwrap(),
            [byte as u8, byte as u8, byte as u8, 128]
        );
    }
    for invalid in [
        [f64::NAN; 4],
        [f64::INFINITY; 4],
        [0.5, 0.0, 0.0, 0.25],
        [-0.1, 0.0, 0.0, 1.0],
        [0.0, 0.0, 0.0, 2.0],
    ] {
        assert!(linear_premultiplied_to_rgba8(invalid).is_err());
    }
}

#[test]
fn invalid_footprints_and_work_limits_fail_before_any_donor_read() {
    let control = control();
    let mut limited = ColorSamplerV1::new(
        ColorSamplingLimits {
            max_cells_per_footprint: 4,
            max_total_contributions: 5,
        },
        &control,
    )
    .unwrap();
    let never =
        |_, _| -> Result<Option<[f32; 4]>, TerrainReadError> { panic!("read before admission") };
    for invalid in [
        rect(0.0, 0.0, 3.0, 2.0),
        rect(0.0, 0.0, 0.0, 1.0),
        [[0.0, 0.0], [1.0, 1.0], [0.0, 1.0], [1.0, 0.0]],
        [[0.0, 0.0], [2.0, 0.0], [0.5, 0.5], [0.0, 2.0]],
        rect(f64::INFINITY, 0.0, 1.0, 1.0),
        rect(2.0_f64.powi(51), 0.0, 1.0, 1.0),
    ] {
        assert!(limited.sample_area(invalid, never).is_err());
        assert_eq!(limited.contributions(), 0);
    }
    limited
        .sample_area(rect(0.0, 0.0, 2.0, 2.0), |_, _| Ok(None))
        .unwrap();
    assert_eq!(limited.contributions(), 4);
    assert!(limited.sample_bilinear([0.0, 0.0], never).is_err());
    assert_eq!(limited.contributions(), 4);
    limited
        .sample_bilinear([0.5, 0.5], |_, _| Ok(None))
        .unwrap();
    assert_eq!(limited.contributions(), 5);
    assert!(
        limited
            .sample_area(rect(0.0, 0.0, 1.0, 1.0), never)
            .is_err()
    );
    assert!(limited.sample_bilinear([f64::NAN, 0.0], never).is_err());
    assert!(
        ColorSamplerV1::new(
            ColorSamplingLimits {
                max_cells_per_footprint: 0,
                max_total_contributions: 10
            },
            &control
        )
        .is_err()
    );
}

#[test]
fn area_counts_zero_overlap_candidates_but_does_not_read_them() {
    let mut sampler = make_sampler(&control());
    // Thin parallelogram: bbox has 3x3 candidates but the lower-left and
    // upper-right corner cells have no overlap. They still consume work.
    let quad = [[0.0, 0.0], [0.25, 0.0], [3.0, 3.0], [2.75, 3.0]];
    let mut calls = Vec::new();
    sampler
        .sample_area(quad, |x, y| {
            calls.push((x, y));
            Ok(None)
        })
        .unwrap();
    assert_eq!(sampler.contributions(), 9);
    assert!(!calls.contains(&(0, 2)));
    assert!(!calls.contains(&(2, 0)));
    assert!(calls.len() < 9);
}

#[test]
fn scratch_reservation_cancellation_and_source_errors_are_explicit() {
    let small = TerrainReadControl::new(1).unwrap();
    assert!(matches!(
        ColorSamplerV1::new(ColorSamplingLimits::default(), &small),
        Err(TerrainReadError::BudgetExceeded { .. })
    ));
    assert_eq!(small.used_bytes(), 0);
    let control = control();
    let baseline = control.used_bytes();
    let mut sampler = make_sampler(&control);
    assert!(control.used_bytes() > baseline);
    let mut reads = 0;
    let error = sampler
        .sample_area(rect(0.0, 0.0, 3.0, 3.0), |_, _| {
            reads += 1;
            control.cancel();
            Ok(None)
        })
        .unwrap_err();
    assert_eq!(error, TerrainReadError::Cancelled);
    assert_eq!(reads, 1);
    assert_eq!(sampler.contributions(), 9);
    drop(sampler);
    assert_eq!(control.used_bytes(), baseline);
    assert!(matches!(
        ColorSamplerV1::new(ColorSamplingLimits::default(), &control),
        Err(TerrainReadError::Cancelled)
    ));
    let mut sampler = make_sampler(&self::control());
    let expected = TerrainReadError::Io("controlled donor failure".into());
    assert_eq!(
        sampler
            .sample_bilinear([0.5, 0.5], |_, _| Err(expected.clone()))
            .unwrap_err(),
        expected
    );
    for color in [[f32::NAN; 4], [1.0, 0.0, 0.0, 0.5], [-0.01, 0.0, 0.0, 1.0]] {
        assert!(
            sampler
                .sample_area(rect(0.0, 0.0, 1.0, 1.0), |_, _| Ok(Some(color)))
                .is_err()
        );
    }
}

#[test]
fn global_coordinates_give_bit_exact_monolithic_and_reversed_partition_results() {
    const WIDTH: usize = 31;
    const HEIGHT: usize = 23;
    fn run(block: usize, reverse: bool) -> Vec<[u64; 4]> {
        let control = control();
        let mut starts: Vec<_> = (0..HEIGHT)
            .step_by(block)
            .flat_map(|y| (0..WIDTH).step_by(block).map(move |x| (x, y)))
            .collect();
        if reverse {
            starts.reverse();
        }
        let mut results = vec![[0; 4]; WIDTH * HEIGHT];
        for (x0, y0) in starts {
            let mut sampler = make_sampler(&control);
            for y in y0..(y0 + block).min(HEIGHT) {
                for x in x0..(x0 + block).min(WIDTH) {
                    let left = x as f64 * 2.5 - 1.0;
                    let top = y as f64 * 3.5 - 1.0;
                    let quad = [
                        [left, top],
                        [left + 2.5, top + 0.125],
                        [left + 2.625, top + 3.625],
                        [left + 0.125, top + 3.5],
                    ];
                    let value = sampler
                        .sample_area(quad, |sx, sy| {
                            if sx < 0 || sy < 0 || (sx + sy) % 11 == 0 {
                                return Ok(None);
                            }
                            let alpha = if (sx + sy) % 2 == 0 { 0.5 } else { 1.0 };
                            Ok(Some([
                                ((sx % 4) as f32 / 4.0) * alpha,
                                ((sy % 4) as f32 / 4.0) * alpha,
                                0.0,
                                alpha,
                            ]))
                        })
                        .unwrap();
                    results[y * WIDTH + x] = value.map(f64::to_bits);
                }
            }
        }
        results
    }
    let expected = run(WIDTH, false);
    for block in [1, 7, 13, 19] {
        assert_eq!(run(block, false), expected, "forward block {block}");
        assert_eq!(run(block, true), expected, "reverse block {block}");
    }
}

#[test]
fn known_grid_bounds_skip_outside_work_without_renormalizing_coverage() {
    use carto_core::terrain::GridWindow;
    let bounds = GridWindow {
        x: 0,
        y: 0,
        width: 2,
        height: 2,
    };
    let mut sampler = make_sampler(&control());
    let outside = sampler
        .sample_area_in_bounds(rect(4.0, 4.0, 1e8, 1e8), bounds, |_, _| {
            panic!("outside support must not be read")
        })
        .unwrap();
    assert_eq!(outside, [0.0; 4]);
    assert_eq!(sampler.contributions(), 0);
    let tiny = sampler
        .sample_area_in_bounds(rect(-1e6, -1e6, 2e6, 2e6), bounds, |x, y| {
            assert!((0..2).contains(&x) && (0..2).contains(&y));
            Ok(Some([1.0; 4]))
        })
        .unwrap();
    assert_eq!(tiny, [1e-12; 4]);
    assert_eq!(sampler.contributions(), 4);
    let clipped = sampler
        .sample_area_in_bounds(rect(-1.0, 0.0, 4.0, 2.0), bounds, |x, y| {
            Ok(if (x, y) == (0, 0) {
                None
            } else {
                Some([0.0, 0.25, 0.5, 0.5])
            })
        })
        .unwrap();
    assert_eq!(clipped, [0.0, 0.09375, 0.1875, 0.1875]);
    assert_eq!(sampler.contributions(), 8);
    let empty = GridWindow { width: 0, ..bounds };
    assert_eq!(
        sampler
            .sample_area_in_bounds(rect(0., 0., 1., 1.), empty, |_, _| panic!(
                "empty support must not be read"
            ))
            .unwrap(),
        [0.; 4]
    );
}

#[test]
fn bilinear_preserves_half_alpha_dc_at_nonbinary_and_translated_positions() {
    let mut sampler = make_sampler(&control());
    let constant = [0.25, 0.25, 0.25, 0.5];
    for origin in [0., -4096., 1e9] {
        for x in 1..100 {
            for y in 1..100 {
                let centre = [
                    origin + 0.5 + f64::from(x) / 103.,
                    origin + 0.5 + f64::from(y) / 107.,
                ];
                let color = sampler
                    .sample_bilinear(centre, |_, _| Ok(Some(constant)))
                    .unwrap();
                assert_eq!(color, constant.map(f64::from), "{centre:?}");
                assert_eq!(
                    linear_premultiplied_to_rgba8(color).unwrap(),
                    [188, 188, 188, 128]
                );
            }
        }
    }
    // Zero-weight neighbours stay unread. An absent nonzero donor contributes
    // transparent zero, rather than changing the denominator to valid coverage.
    let mut reads = Vec::new();
    let partial = sampler
        .sample_bilinear([0.75, 1.], |x, y| {
            reads.push((x, y));
            Ok((x == 0 && y == 0).then_some([0.5, 0., 0., 0.5]))
        })
        .unwrap();
    assert_eq!(reads, [(0, 0), (1, 0), (0, 1), (1, 1)]);
    assert_eq!(partial, [0.1875, 0., 0., 0.1875]);
    let mut reads = 0;
    assert_eq!(
        sampler
            .sample_bilinear([0.5, 0.5], |_, _| {
                reads += 1;
                Ok(Some(constant))
            })
            .unwrap(),
        constant.map(f64::from)
    );
    assert_eq!(reads, 1);
}

#[test]
fn area_preserves_half_alpha_dc_without_erasing_missing_or_clipped_coverage() {
    let mut sampler = make_sampler(&control());
    let constant = [0.25, 0.25, 0.25, 0.5];
    for origin in [0., -4096., 1e9] {
        for offset in 1..30 {
            let f = f64::from(offset) / 37.;
            let quad = [
                [origin + f, origin + 0.5],
                [origin + 2.3, origin + 0.1],
                [origin + 2.8, origin + 3.],
                [origin + f + 0.5, origin + 3.4],
            ];
            let color = sampler
                .sample_area(quad, |_, _| Ok(Some(constant)))
                .unwrap();
            assert_eq!(color, constant.map(f64::from), "{quad:?}");
            assert_eq!(
                linear_premultiplied_to_rgba8(color).unwrap(),
                [188, 188, 188, 128]
            );
        }
    }
    let partial = sampler
        .sample_area_in_bounds(
            rect(-1., 0., 2., 1.),
            carto_core::terrain::GridWindow {
                x: 0,
                y: 0,
                width: 2,
                height: 1,
            },
            |_, _| Ok(Some(constant)),
        )
        .unwrap();
    assert_eq!(partial, [0.125, 0.125, 0.125, 0.25]);
    for missing in [0, 1] {
        let value = sampler
            .sample_area(rect(0., 0., 3., 1.), |x, _| {
                Ok((x != missing).then_some(constant))
            })
            .unwrap();
        close(value, [1. / 6., 1. / 6., 1. / 6., 1. / 3.]);
    }
}

#[test]
fn rotated_flathead_edge_uses_exact_donor_support_without_renormalizing_missing_color() {
    use carto_core::terrain::GridWindow;
    // An EPSG:32100 export pixel grazes the north edge of the acquired DEM.
    // The oracle clips the exact binary input coordinates as rational numbers,
    // then divides each donor intersection by the original quadrilateral area.
    let footprint = [
        [645.7732525726276, -1.4040194285102188],
        [647.187_425_846_754, -1.5414166604789594],
        [647.324_823_123_278_7, -0.12724307049065828],
        [645.9106494887809, 0.010153890183816353],
    ];
    let source = GridWindow {
        x: 0,
        y: 0,
        width: 1000,
        height: 100,
    };
    let mut sampler = make_sampler(&control());
    for (keep, expected) in [
        (None, 0.0002653109457653059_f64),
        (Some(645), 0.0002597808718137413),
        (Some(646), 0.000005530073951564626),
        (Some(647), 0.0),
    ] {
        let rgba = sampler
            .sample_area_in_bounds(footprint, source, |x, y| {
                assert_eq!(y, 0);
                assert!((645..647).contains(&x), "zero-area donor read at {x}");
                Ok(keep.is_none_or(|column| column == x).then_some([1.; 4]))
            })
            .unwrap();
        for component in rgba {
            assert!(
                (component - expected).abs() <= 2e-13 * expected,
                "donor {keep:?} yielded {component} instead of {expected}"
            );
        }
    }
}
