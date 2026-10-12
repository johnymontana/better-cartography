//! Literal mathematical oracles for the finite V1 methods, independent of a
//! rendered golden or a CPU implementation used as its own expected result.
use carto_core::terrain::{TerrainHorizonSamplingV1, TerrainQuality};
use carto_terrain::{
    HillshadeParams, TerrainReadControl, TerrainReadError, illumination::*,
    shading::horn_derivatives_v1,
};
use std::collections::BTreeSet;

fn control() -> TerrainReadControl {
    TerrainReadControl::new(16 * 1024 * 1024).unwrap()
}
fn sample(metres: f32) -> Option<ElevationSample> {
    Some(ElevationSample {
        metres,
        filled: false,
    })
}
fn parameters() -> LocalLightParametersV1 {
    LocalLightParametersV1 {
        radius_m: 2.0,
        curvature_scale_per_m: 0.001,
        azimuth_deg: 0.0,
        altitude_deg: 45.0,
        z_factor: 1.0,
        max_turn_deg: 30.0,
        strength: 1.0,
    }
}
fn close(a: f64, b: f64, tolerance: f64) {
    assert!(
        (a - b).abs() <= tolerance,
        "{a} != {b}, error {}",
        (a - b).abs()
    );
}
fn horizon(
    radius: f64,
    spacing: f64,
    directions: u16,
    c: &TerrainReadControl,
) -> HorizonSkyViewKernelV1 {
    HorizonSkyViewKernelV1::new(
        HorizonSupportV1::resolve(
            radius,
            TerrainHorizonSamplingV1 {
                directions,
                sample_spacing_m: spacing,
            },
            1.0,
        )
        .unwrap(),
        c,
    )
    .unwrap()
}

#[test]
fn local_fit_matches_quadratic_hessian_in_physical_units_and_exact_planes() {
    let c = control();
    let mut p = parameters();
    p.radius_m = 4.0;
    let k = LocalLightKernelV1::new(p, 2.0, &c).unwrap();
    // z=2e²+3en+5n²+7e-11n+200; symbolic Hessian is [[4,3],[3,10]].
    let (h, filled) = k
        .hessian_at(0, 0, &c, |x, y| {
            let e = x * 2;
            let n = -y * 2;
            Ok(sample(
                (2 * e * e + 3 * e * n + 5 * n * n + 7 * e - 11 * n + 200) as f32,
            ))
        })
        .unwrap()
        .unwrap();
    for (actual, expected) in h.into_iter().zip([4.0, 10.0, 3.0]) {
        close(actual, expected, 1e-12);
    }
    assert!(!filled);
    for offset in [0.0, 16_777_216.0, -16_777_216.0] {
        let (h, _) = k
            .hessian_at(-31, 19, &c, |x, y| {
                Ok(sample(offset + 8.0 * x as f32 - 16.0 * y as f32))
            })
            .unwrap()
            .unwrap();
        assert_eq!(h, [0.0; 3]);
        assert_eq!(k.turn_degrees(h).unwrap(), 0.0);
    }
    // Signed elevation reversal preserves the unoriented axis, not light slope.
    close(
        k.turn_degrees([4.0, 10.0, 3.0]).unwrap(),
        k.turn_degrees([-4.0, -10.0, -3.0]).unwrap(),
        0.0,
    );
    assert_eq!(k.turn_degrees([2.0, 2.0, 0.0]).unwrap(), 0.0);
    assert_eq!(k.turn_degrees([2.0, -2.0, 0.0]).unwrap(), 0.0);
}

#[test]
fn local_signed_parallel_ridge_turn_has_independent_light_oracle_and_neutral_bypass() {
    let c = control();
    let p = parameters();
    let k = LocalLightKernelV1::new(p, 1.0, &c).unwrap();
    let turn = 30.0 * 2.0 / (2.0 + 0.001);
    close(k.turn_degrees([-2.0, 0.0, 0.0]).unwrap(), turn, 1e-12);
    assert_eq!(k.turn_degrees([0.0, -2.0, 0.0]).unwrap(), 0.0);
    for sign in [-1.0, 1.0] {
        let mut q = p;
        q.max_turn_deg *= sign;
        let k = LocalLightKernelV1::new(q, 1.0, &c).unwrap();
        let value = k
            .evaluate(1, 0, &c, |x, _| Ok(sample(-(x * x) as f32)))
            .unwrap()
            .unwrap()
            .value;
        // At x=1, dz/de=-2 and dz/dn=0. Unit surface normal=(2,0,1)/sqrt(5).
        let az = (sign * turn).to_radians();
        let altitude = 45.0_f64.to_radians();
        let expected =
            ((2.0 * altitude.cos() * az.sin() + altitude.sin()) / 5.0_f64.sqrt()).clamp(0.0, 1.0);
        close(f64::from(value), expected, 3e-8);
    }
    let mut p = p;
    p.strength = 0.0;
    p.radius_m = f64::MAX;
    let bypass = LocalLightKernelV1::new(p, 1.0, &c).unwrap();
    assert_eq!(bypass.support().radius_cells(), 1);
    assert_eq!(bypass.reserved_bytes(), 0);
    let samples = [1.0, 4.0, 9.0, 2.0, 5.0, 8.0, 3.0, 6.0, 7.0];
    let actual = bypass
        .evaluate(0, 0, &c, |x, y| {
            Ok(sample(samples[((y + 1) * 3 + x + 1) as usize]))
        })
        .unwrap()
        .unwrap();
    let expected = horn_derivatives_v1(samples, 1.0)
        .unwrap()
        .classic(HillshadeParams {
            azimuth_deg: p.azimuth_deg,
            altitude_deg: p.altitude_deg,
            z_factor: p.z_factor,
        })
        .unwrap() as f32;
    assert_eq!(actual.value.to_bits(), expected.to_bits());
}

#[test]
fn strict_local_support_tracks_zero_weight_cells_and_cancellation() {
    let c = control();
    let k = LocalLightKernelV1::new(parameters(), 1.0, &c).unwrap();
    let mut reads = 0;
    assert!(
        k.evaluate(0, 0, &c, |x, y| {
            reads += 1;
            Ok(if x == 2 && y == 0 {
                None
            } else {
                sample(-10.0)
            })
        })
        .unwrap()
        .is_none()
    );
    assert!(reads > 0);
    let value = k
        .evaluate(0, 0, &c, |x, y| {
            Ok(Some(ElevationSample {
                metres: 0.0,
                filled: x == 2 && y == 0,
            }))
        })
        .unwrap()
        .unwrap();
    assert!(value.filled);
    let mut p = parameters();
    p.radius_m = 64.0;
    let long = LocalLightKernelV1::new(p, 1.0, &c).unwrap();
    let mut reads = 0;
    let result = long.evaluate(0, 0, &c, |_, _| {
        reads += 1;
        if reads == 10 {
            c.cancel();
        }
        Ok(sample(0.0))
    });
    assert_eq!(result, Err(TerrainReadError::Cancelled));
    assert!(reads <= 1024);
}

#[test]
fn horizon_literal_annulus_and_single_occluder_have_exact_solid_angle_oracles() {
    let c = control();
    let k = horizon(8.0, 8.0, 8, &c);
    // Independent floors of eight compass positions at distance 8. Cardinal
    // zeros are exact; northeast has (8/sqrt2,-8/sqrt2)=(5.656..,-5.656..).
    let bases = [
        (0, -8),
        (5, -6),
        (8, 0),
        (5, 5),
        (0, 8),
        (-6, 5),
        (-8, 0),
        (-6, -6),
    ];
    assert_eq!(
        k.samples().iter().map(|s| (s.dx, s.dy)).collect::<Vec<_>>(),
        bases
    );
    let donors: BTreeSet<_> = bases
        .into_iter()
        .flat_map(|(x, y)| [(x, y), (x + 1, y), (x, y + 1), (x + 1, y + 1)])
        .collect();
    for height in [0.0, 4.0, 8.0, 32.0] {
        let actual = k
            .evaluate(0, 0, &c, |x, y| {
                Ok(sample(if donors.contains(&(x as i32, y as i32)) {
                    height
                } else {
                    0.0
                }))
            })
            .unwrap()
            .unwrap();
        let slope = f64::from(height) / 8.0;
        let expected = 1.0 - slope / (1.0 + slope * slope).sqrt();
        close(f64::from(actual.value), expected, 3e-8);
    }
    let value = k
        .evaluate(0, 0, &c, |x, y| {
            Ok(sample(if (0..=1).contains(&x) && (-8..=-7).contains(&y) {
                8.0
            } else {
                0.0
            }))
        })
        .unwrap()
        .unwrap();
    close(
        f64::from(value.value),
        1.0 - 1.0 / (8.0 * 2.0_f64.sqrt()),
        3e-8,
    );
    // Everywhere downhill has no above-horizontal obstruction.
    assert_eq!(
        k.evaluate(0, 0, &c, |x, y| Ok(sample(if x == 0 && y == 0 {
            10.0
        } else {
            -10.0
        })))
        .unwrap()
        .unwrap()
        .value,
        1.0
    );
}

#[test]
fn horizon_masks_provenance_and_unsampled_holes_are_explicit() {
    let c = control();
    let k = horizon(8.0, 8.0, 8, &c);
    // (1,-8) has zero interpolation weight at the north cardinal, but is an
    // explicitly declared donor and therefore a validity/provenance dependency.
    assert!(
        k.evaluate(0, 0, &c, |x, y| Ok(if (x, y) == (1, -8) {
            None
        } else {
            sample(0.0)
        }))
        .unwrap()
        .is_none()
    );
    assert!(
        k.evaluate(0, 0, &c, |x, y| Ok(Some(ElevationSample {
            metres: 0.0,
            filled: (x, y) == (1, -8)
        })))
        .unwrap()
        .unwrap()
        .filled
    );
    // A hole between the centre and a lone endpoint is intentionally not read.
    let result = k
        .evaluate(0, 0, &c, |x, y| {
            Ok(if (x, y) == (0, -3) {
                None
            } else {
                sample(-100.0)
            })
        })
        .unwrap()
        .unwrap();
    assert_eq!(result.value, 1.0);
    assert!(!result.filled);
    assert!(k.evaluate(0, 0, &c, |_, _| Ok(sample(f32::NAN))).is_err());
}

#[test]
fn nested_quality_tables_and_decimal_endpoints_are_absolute_and_deterministic() {
    let c = control();
    let preview = TerrainHorizonSamplingV1 {
        directions: 8,
        sample_spacing_m: 60.0,
    };
    let final_sampling = TerrainHorizonSamplingV1 {
        directions: 32,
        sample_spacing_m: 30.0,
    };
    let p = HorizonSkyViewKernelV1::new(
        HorizonSupportV1::for_quality(
            300.0,
            preview,
            final_sampling,
            TerrainQuality::Preview,
            15.0,
        )
        .unwrap(),
        &c,
    )
    .unwrap();
    let f = HorizonSkyViewKernelV1::new(
        HorizonSupportV1::for_quality(300.0, preview, final_sampling, TerrainQuality::Final, 15.0)
            .unwrap(),
        &c,
    )
    .unwrap();
    assert!(p.samples().iter().all(|s| f.samples().contains(s)));
    assert!(
        preview
            .validate_nested(
                TerrainHorizonSamplingV1 {
                    directions: 12,
                    ..final_sampling
                },
                300.0
            )
            .is_err()
    );
    assert!(
        preview
            .validate_nested(
                TerrainHorizonSamplingV1 {
                    sample_spacing_m: 40.0,
                    ..final_sampling
                },
                300.0
            )
            .is_err()
    );
    assert_eq!(
        TerrainHorizonSamplingV1 {
            directions: 8,
            sample_spacing_m: 0.02
        }
        .sample_count(0.14)
        .unwrap(),
        7
    );
    let decimal = HorizonSkyViewKernelV1::new(
        HorizonSupportV1::resolve(
            0.9,
            TerrainHorizonSamplingV1 {
                directions: 8,
                sample_spacing_m: 0.3,
            },
            0.9,
        )
        .unwrap(),
        &c,
    )
    .unwrap();
    for ray in decimal.samples().chunks_exact(3) {
        assert_eq!(ray.last().unwrap().distance_m.to_bits(), 0.9_f64.to_bits());
    }
    assert_eq!((decimal.samples()[8].dx, decimal.samples()[8].dy), (1, 0));
    assert_eq!(decimal.samples()[8].fraction, [0.0; 2]);
    // Absolute callback coordinates, including negative origins, control results;
    // evaluation order and arbitrary rectangle partition do not affect bits.
    let field = |x: i64, y: i64| Ok(sample(((x * x + y * y) % 17) as f32));
    let points: Vec<_> = (-5..=5)
        .flat_map(|y| (-7..=7).map(move |x| (x, y)))
        .collect();
    let first: Vec<_> = points
        .iter()
        .map(|&(x, y)| p.evaluate(x, y, &c, field).unwrap().unwrap())
        .collect();
    for (i, &(x, y)) in points.iter().enumerate().rev() {
        assert_eq!(p.evaluate(x, y, &c, field).unwrap().unwrap(), first[i]);
    }
}

#[test]
fn support_budget_and_numeric_extremes_fail_explicitly_without_changed_masks() {
    let c = control();
    let p = parameters();
    assert!(
        LocalLightSupportV1::resolve(
            LocalLightParametersV1 {
                radius_m: 64.01,
                ..p
            },
            1.0
        )
        .is_err()
    );
    assert!(LocalLightSupportV1::resolve(p, f64::MIN_POSITIVE).is_err());
    let sampling = TerrainHorizonSamplingV1 {
        directions: 64,
        sample_spacing_m: 1.0,
    };
    assert!(HorizonSupportV1::resolve(513.0, sampling, 1.0).is_err());
    assert!(HorizonSupportV1::resolve(512.01, sampling, 2.0).is_err());
    let tiny = TerrainReadControl::new(1).unwrap();
    assert!(matches!(
        LocalLightKernelV1::new(p, 1.0, &tiny),
        Err(TerrainReadError::BudgetExceeded { .. })
    ));
    assert!(matches!(
        HorizonSkyViewKernelV1::new(
            HorizonSupportV1::resolve(8.0, sampling, 1.0).unwrap(),
            &tiny
        ),
        Err(TerrainReadError::BudgetExceeded { .. })
    ));
    assert_eq!(tiny.used_bytes(), 0);
    {
        let k = horizon(8.0, 1.0, 64, &c);
        assert!(k.reserved_bytes() > 0);
        assert!(c.used_bytes() > 0);
    }
    assert_eq!(c.used_bytes(), 0);
    let k = horizon(8.0, 8.0, 8, &c);
    let other =
        TerrainReadControl::with_cancellation(16 * 1024 * 1024, c.cancellation_token().clone())
            .unwrap();
    assert!(
        k.evaluate(0, 0, &other, |_, _| panic!(
            "wrong ledger must be refused before a read"
        ))
        .is_err()
    );
    let local = LocalLightKernelV1::new(p, 1.0, &c).unwrap();
    assert!(
        local
            .evaluate(0, 0, &other, |_, _| panic!(
                "wrong ledger must be refused before a read"
            ))
            .is_err()
    );
    let mut reads = 0;
    let result = k.evaluate(0, 0, &c, |_, _| {
        reads += 1;
        if reads == 5 {
            c.cancel();
        }
        Ok(sample(0.0))
    });
    assert_eq!(result, Err(TerrainReadError::Cancelled));
    assert!(reads <= 1024);
}
