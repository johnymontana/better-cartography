use carto_core::{Crs, terrain::*};
use carto_terrain::{TerrainReadControl, TerrainReadError, masks};
fn grid() -> ProcessingGrid {
    ProcessingGrid {
        crs: Crs::Epsg { code: 3857 },
        origin: [0., 20.],
        resolution_m: 1.,
        width: 20,
        height: 20,
    }
}
fn window() -> GridWindow {
    GridWindow {
        x: 0,
        y: 0,
        width: 20,
        height: 20,
    }
}
fn mask(f: impl Fn(i64, i64) -> f32) -> TerrainTile {
    let w = window();
    TerrainTile {
        window: w,
        values: TerrainValues::Mask(
            (0..20)
                .flat_map(|y| (0..20).map(move |x| (x, y)))
                .map(|(x, y)| f(x, y))
                .collect(),
        ),
        valid: vec![true; 400],
        filled: vec![false; 400],
    }
}
fn control() -> TerrainReadControl {
    TerrainReadControl::new(16 * 1024 * 1024).unwrap()
}
fn values(t: &TerrainTile) -> &[f32] {
    match &t.values {
        TerrainValues::Mask(v) | TerrainValues::ScalarShade(v) => v,
        _ => panic!("wrong output"),
    }
}
#[test]
fn ranges_keep_zero_negative_boundaries_and_missing_distinct() {
    let mut source = mask(|x, _| x as f32 - 2.);
    source.values = TerrainValues::Elevation(values(&source).to_vec());
    source.valid[3] = false;
    let op = TerrainOperation::ElevationMaskV1 {
        elevation: TerrainInput::OriginalElevation,
        range_m: [-1., 1.],
    };
    let out = masks::execute(&op, &[&source], window(), &grid(), &control()).unwrap();
    assert_eq!(&values(&out)[..5], &[0., 1., 1., 0., 0.]);
    assert!(!out.valid[3]);
    assert!(out.valid[0]);
}
#[test]
fn fuzzy_operations_never_turn_nodata_into_coverage_and_flatten_keeps_shade_type() {
    let a = mask(|_, _| 0.25);
    let mut b = mask(|_, _| 0.75);
    b.valid[0] = false;
    b.filled[1] = true;
    for (mode, expected) in [
        (TerrainMaskCombine::Union, 0.75),
        (TerrainMaskCombine::Intersection, 0.25),
        (TerrainMaskCombine::Subtract, 0.25),
    ] {
        let op = TerrainOperation::CombineMaskV1 {
            left: TerrainInput::OriginalElevation,
            right: TerrainInput::OriginalElevation,
            mode,
        };
        let out = masks::execute(&op, &[&a, &b], window(), &grid(), &control()).unwrap();
        assert!(!out.valid[0]);
        assert_eq!(values(&out)[1], expected);
        assert!(out.filled[1]);
    }
    let mut shade = a.clone();
    shade.values = TerrainValues::ScalarShade(values(&a).to_vec());
    let op = TerrainOperation::FlattenShadeV1 {
        shade: TerrainInput::OriginalElevation,
        mask: TerrainInput::OriginalElevation,
    };
    let out = masks::execute(&op, &[&shade, &b], window(), &grid(), &control()).unwrap();
    assert!(matches!(out.values, TerrainValues::ScalarShade(_)));
    assert_eq!(values(&out)[1], 0.8125);
}
#[test]
fn feather_has_independent_impulse_weights_strict_edges_and_bitwise_partition_parity() {
    let mut source = mask(|x, y| if x == 10 && y == 10 { 1. } else { 0. });
    source.filled[10 * 20 + 10] = true;
    let op = TerrainOperation::FeatherMaskV1 {
        mask: TerrainInput::OriginalElevation,
        sigma_m: 1.,
    };
    let full = masks::execute(&op, &[&source], window(), &grid(), &control()).unwrap();
    let norm = (-3i32..=3)
        .map(|d| (-0.5 * (d * d) as f64).exp())
        .sum::<f64>();
    assert!((f64::from(values(&full)[210]) - 1. / (norm * norm)).abs() < 1e-8);
    assert!(!full.valid[0]);
    assert!(full.valid[3 * 20 + 3]);
    assert!(full.filled[210]);
    assert!(!full.filled[3 * 20 + 3]);
    for (x, y, width, height) in [(7, 4, 9, 13), (0, 0, 7, 20), (16, 0, 4, 20)] {
        let w = GridWindow {
            x,
            y,
            width,
            height,
        };
        let tile = masks::execute(&op, &[&source], w, &grid(), &control()).unwrap();
        for row in 0..height {
            for col in 0..width {
                let a = (row * width + col) as usize;
                let b = ((y + row as i64) * 20 + x + col as i64) as usize;
                assert_eq!(values(&tile)[a].to_bits(), values(&full)[b].to_bits());
                assert_eq!(tile.valid[a], full.valid[b]);
            }
        }
    }
    source.valid[210] = false;
    source.filled[210] = false;
    let out = masks::execute(&op, &[&source], window(), &grid(), &control()).unwrap();
    assert!(!out.valid[210]);
    assert!(!out.valid[210 + 3]);
    assert!(out.valid[210 + 4]);
}
#[test]
fn feather_preserves_dc_uses_ground_units_and_obeys_cancellation_budget() {
    let source = mask(|_, _| 0.375);
    let op = TerrainOperation::FeatherMaskV1 {
        mask: TerrainInput::OriginalElevation,
        sigma_m: 2.,
    };
    let mut g = grid();
    g.resolution_m = 2.;
    let out = masks::execute(&op, &[&source], window(), &g, &control()).unwrap();
    assert_eq!(values(&out)[210], 0.375);
    assert!(out.valid[3 * 20 + 3]);
    let tiny = TerrainReadControl::new(1024).unwrap();
    assert!(matches!(
        masks::execute(&op, &[&source], window(), &g, &tiny),
        Err(TerrainReadError::BudgetExceeded { .. })
    ));
    assert_eq!(tiny.used_bytes(), 0);
    let cancelled = control();
    cancelled.cancel();
    assert!(matches!(
        masks::execute(&op, &[&source], window(), &g, &cancelled),
        Err(TerrainReadError::Cancelled)
    ));
    assert_eq!(cancelled.used_bytes(), 0);
}

#[test]
fn public_mask_kernel_refuses_malformed_or_mistyped_tiles_before_indexing() {
    let source = mask(|_, _| 0.5);
    let operation = TerrainOperation::InvertMaskV1 {
        mask: TerrainInput::OriginalElevation,
    };
    let mut malformed = source.clone();
    malformed.valid.pop();
    assert!(masks::execute(&operation, &[&malformed], window(), &grid(), &control()).is_err());
    let mut wrong = source.clone();
    wrong.values = TerrainValues::Elevation(vec![0.5; 400]);
    assert!(masks::execute(&operation, &[&wrong], window(), &grid(), &control()).is_err());
    let bad = TerrainOperation::ElevationMaskV1 {
        elevation: TerrainInput::OriginalElevation,
        range_m: [0., f64::NAN],
    };
    assert!(masks::execute(&bad, &[&wrong], window(), &grid(), &control()).is_err());
    let mut nonfinite = source;
    if let TerrainValues::Mask(v) = &mut nonfinite.values {
        v[0] = f32::INFINITY;
    }
    assert!(masks::execute(&operation, &[&nonfinite], window(), &grid(), &control()).is_err());
}

#[test]
fn physical_ranges_keep_exact_endpoints_wrap_and_known_flat_separate_from_nodata() {
    let mut slopes = mask(|_, _| 30.);
    slopes.values = TerrainValues::SlopeDegrees(vec![30.; 400]);
    let mut bearings = mask(|_, _| 0.);
    let mut degrees = vec![0.; 400];
    degrees[..8].copy_from_slice(&[315., 45., 314.99997, 45.000004, 359., 0., 180., 0.]);
    bearings.values = TerrainValues::AspectDegrees(degrees);
    if let TerrainValues::SlopeDegrees(v) = &mut slopes.values {
        v[7] = 0.;
        v[8] = 0.;
        v[9] = 0.;
    }
    bearings.valid[7] = false;
    bearings.valid[8] = false;
    bearings.valid[9] = false;
    slopes.valid[9] = false;
    let sector = TerrainOperation::AspectMaskV1 {
        slope: TerrainInput::OriginalElevation,
        aspect: TerrainInput::OriginalElevation,
        range: TerrainAspectRange::Sector {
            start_deg: 315.,
            end_deg: 45.,
        },
        flat: TerrainFlatAspect::Exclude,
    };
    let out = masks::execute(
        &sector,
        &[&slopes, &bearings],
        window(),
        &grid(),
        &control(),
    )
    .unwrap();
    assert_eq!(
        &values(&out)[..10],
        &[1., 1., 0., 0., 1., 1., 0., 0., 0., 0.]
    );
    assert!(out.valid[7] && out.valid[8]);
    assert!(!out.valid[9]);
    let mut include = sector.clone();
    if let TerrainOperation::AspectMaskV1 { flat, .. } = &mut include {
        *flat = TerrainFlatAspect::Include;
    }
    let out = masks::execute(
        &include,
        &[&slopes, &bearings],
        window(),
        &grid(),
        &control(),
    )
    .unwrap();
    assert_eq!(values(&out)[7], 1.);
    assert!(!out.valid[9]);
    let range = TerrainOperation::SlopeMaskV1 {
        slope: TerrainInput::OriginalElevation,
        range_deg: [30., 45.],
    };
    if let TerrainValues::SlopeDegrees(v) = &mut slopes.values {
        v[0] = 30.;
        v[1] = 30.0f32.next_down();
        v[2] = 45.;
        v[3] = 45.0f32.next_up();
    }
    let out = masks::execute(&range, &[&slopes], window(), &grid(), &control()).unwrap();
    assert_eq!(&values(&out)[..4], &[1., 0., 1., 0.]);
}

#[test]
fn positive_unrepresentable_feather_never_silently_becomes_zero_support() {
    assert_eq!(masks::feather_radius(0., f64::MAX).unwrap(), 0);
    assert!(masks::feather_radius(f64::MIN_POSITIVE, f64::MAX).is_err());
    assert_eq!(masks::feather_radius(f64::MIN_POSITIVE, 1.).unwrap(), 1);
}
