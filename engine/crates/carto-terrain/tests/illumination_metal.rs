//! Actual-device acceptance with independent plane/ridge/annulus oracles.
//! Device absence is a skip only when CARTO_REQUIRE_GPU is not set to 1.
use carto_core::{Crs, terrain::*};
use carto_terrain::{
    BudgetedTerrainTile, ElevationProvider, TerrainReadControl, TerrainReadError,
    executor::{ActualBackend, Backend, CompiledTerrainPlan, TerrainExecution, TerrainExecutor},
};
const BUDGET: u64 = 32 * 1024 * 1024;
#[derive(Clone)]
struct Surface {
    grid: ProcessingGrid,
    values: Vec<f32>,
    valid: Vec<bool>,
    filled: Vec<bool>,
}
impl Surface {
    fn new(width: u32, height: u32, resolution: f64, f: impl Fn(i64, i64) -> f32) -> Self {
        let mut values = Vec::new();
        for y in 0..height {
            for x in 0..width {
                values.push(f(i64::from(x), i64::from(y)));
            }
        }
        Self {
            grid: ProcessingGrid {
                crs: Crs::Epsg { code: 2056 },
                origin: [2_600_000., 1_200_000.],
                resolution_m: resolution,
                width: width.into(),
                height: height.into(),
            },
            valid: vec![true; values.len()],
            filled: vec![false; values.len()],
            values,
        }
    }
    fn whole(&self) -> GridWindow {
        GridWindow {
            x: 0,
            y: 0,
            width: self.grid.width as u32,
            height: self.grid.height as u32,
        }
    }
}
impl ElevationProvider for Surface {
    fn grid(&self) -> &ProcessingGrid {
        &self.grid
    }
    fn read(
        &mut self,
        w: GridWindow,
        c: &TerrainReadControl,
    ) -> Result<BudgetedTerrainTile, TerrainReadError> {
        c.check_cancelled()?;
        let n = w.checked_cells().unwrap();
        let memory = c.reserve_bytes(n as u64 * 6)?;
        let (mut values, mut valid, mut filled) = (
            Vec::with_capacity(n),
            Vec::with_capacity(n),
            Vec::with_capacity(n),
        );
        for y in w.y..w.y + i64::from(w.height) {
            for x in w.x..w.x + i64::from(w.width) {
                let i = y as usize * self.grid.width as usize + x as usize;
                values.push(self.values[i]);
                valid.push(self.valid[i]);
                filled.push(self.filled[i]);
            }
        }
        BudgetedTerrainTile::new(
            TerrainTile {
                window: w,
                values: TerrainValues::Elevation(values),
                valid,
                filled,
            },
            memory,
        )
    }
}
fn gpu(backend: Backend, cache: u64) -> Option<TerrainExecutor> {
    let result = TerrainExecutor::new(backend, cache);
    if result.metal_available() {
        Some(result)
    } else {
        assert!(
            std::env::var_os("CARTO_REQUIRE_GPU").is_none_or(|v| v != "1"),
            "Metal required: {:?}",
            result.metal_unavailable_reason()
        );
        eprintln!("skipped illumination actual-device test: no Metal device");
        None
    }
}
fn local(turn: f64, radius: f64) -> TerrainOperation {
    TerrainOperation::LocalCurvatureLightV1 {
        elevation: TerrainInput::OriginalElevation,
        radius_m: radius,
        curvature_scale_per_m: 0.001,
        azimuth_deg: 0.,
        altitude_deg: 45.,
        z_factor: 1.,
        max_turn_deg: turn,
        strength: 1.,
    }
}
fn sky(radius: f64, preview: (u16, f64), final_sampling: (u16, f64)) -> TerrainOperation {
    TerrainOperation::HorizonSkyViewV1 {
        elevation: TerrainInput::OriginalElevation,
        radius_m: radius,
        preview: TerrainHorizonSamplingV1 {
            directions: preview.0,
            sample_spacing_m: preview.1,
        },
        final_sampling: TerrainHorizonSamplingV1 {
            directions: final_sampling.0,
            sample_spacing_m: final_sampling.1,
        },
    }
}
fn plan(
    op: TerrainOperation,
    source: &Surface,
    quality: TerrainQuality,
    revision: &str,
) -> CompiledTerrainPlan {
    let id = TerrainNodeId("00000000-0000-0000-0000-000000000312".parse().unwrap());
    let graph = TerrainPipeline {
        version: PIPELINE_VERSION,
        nodes: vec![TerrainNode {
            id,
            enabled: true,
            bypass: None,
            operation: op,
        }],
        output: TerrainInput::Node { id },
    };
    CompiledTerrainPlan::procedural(&graph, &source.grid, quality, revision).unwrap()
}
fn value(execution: &TerrainExecution, i: usize) -> f32 {
    let TerrainValues::ScalarShade(values) = &execution.tile.values else {
        panic!()
    };
    values[i]
}
fn actual_metal(execution: &TerrainExecution) {
    assert_eq!(execution.stats.nodes.len(), 1);
    assert!(matches!(
        execution.stats.nodes[0].backend,
        ActualBackend::Metal
    ));
    assert!(execution.stats.nodes[0].fallback.is_none());
}
fn compare(a: &TerrainTile, b: &TerrainTile, tolerance: f32) -> f32 {
    let (TerrainValues::ScalarShade(av), TerrainValues::ScalarShade(bv)) = (&a.values, &b.values)
    else {
        panic!()
    };
    let mut max_error: f32 = 0.;
    for y in 0..b.window.height {
        for x in 0..b.window.width {
            let i = ((b.window.y - a.window.y + i64::from(y)) * i64::from(a.window.width)
                + b.window.x
                - a.window.x
                + i64::from(x)) as usize;
            let j = (y * b.window.width + x) as usize;
            assert_eq!(a.valid[i], b.valid[j]);
            assert_eq!(a.filled[i], b.filled[j]);
            if a.valid[i] {
                let error = (av[i] - bv[j]).abs();
                assert!(
                    error <= tolerance,
                    "{} vs {}, tolerance {tolerance}",
                    av[i],
                    bv[j]
                );
                max_error = max_error.max(error);
            }
        }
    }
    max_error
}
#[test]
fn local_actual_metal_matches_literal_planes_large_offsets_and_signed_ridge_light() {
    let Some(mut engine) = gpu(Backend::RequireMetal, 0) else {
        return;
    };
    let c = TerrainReadControl::new(BUDGET).unwrap();
    let w = GridWindow {
        x: 17,
        y: 16,
        width: 1,
        height: 1,
    };
    for offset in [0., 16_777_216., -16_777_216.] {
        let mut source = Surface::new(35, 33, 1., |x, y| {
            offset + 8. * (x - 16) as f32 - 16. * (y - 16) as f32
        });
        let mut operation = local(45., 2.);
        if let TerrainOperation::LocalCurvatureLightV1 { azimuth_deg, .. } = &mut operation {
            *azimuth_deg = 180.;
        }
        let p = plan(operation, &source, TerrainQuality::Final, "exact-plane");
        let result = engine.execute_window(&p, &mut source, w, &c).unwrap();
        actual_metal(&result);
        assert!(result.tile.valid[0]);
        // dz/de=8,dz/dn=16; south-facing light, no curvature adjustment.
        let expected = ((45_f64.to_radians().sin() + 16. * 45_f64.to_radians().cos())
            / 321_f64.sqrt())
        .clamp(0., 1.);
        assert!((f64::from(value(&result, 0)) - expected).abs() <= 1e-4);
    }
    for sign in [-1., 1.] {
        let mut source = Surface::new(35, 33, 1., |x, _| -((x - 16) * (x - 16)) as f32);
        let p = plan(
            local(30. * sign, 2.),
            &source,
            TerrainQuality::Final,
            "literal-ridge",
        );
        let result = engine.execute_window(&p, &mut source, w, &c).unwrap();
        actual_metal(&result);
        let azimuth = (sign * 30. * 2. / 2.001_f64).to_radians();
        let expected = ((2. * 45_f64.to_radians().cos() * azimuth.sin()
            + 45_f64.to_radians().sin())
            / 5_f64.sqrt())
        .clamp(0., 1.);
        assert!((f64::from(value(&result, 0)) - expected).abs() <= 1e-4);
    }
    drop(engine);
    assert_eq!(c.used_bytes(), 0);
}
#[test]
fn sky_actual_metal_matches_literal_annulus_and_keeps_zero_weight_donor_masks() {
    let Some(mut engine) = gpu(Backend::RequireMetal, 0) else {
        return;
    };
    let c = TerrainReadControl::new(BUDGET).unwrap();
    let mut source = Surface::new(35, 35, 1., |_, _| 0.);
    for (dx, dy) in [
        (0, -8),
        (5, -6),
        (8, 0),
        (5, 5),
        (0, 8),
        (-6, 5),
        (-8, 0),
        (-6, -6),
    ] {
        for y in 0..=1 {
            for x in 0..=1 {
                source.values[(16 + dy + y) as usize * 35 + (16 + dx + x) as usize] = 4.;
            }
        }
    }
    let w = GridWindow {
        x: 16,
        y: 16,
        width: 1,
        height: 1,
    };
    let p = plan(
        sky(8., (8, 8.), (8, 8.)),
        &source,
        TerrainQuality::Final,
        "annulus",
    );
    let expected = 1. - 0.5 / 1.25_f64.sqrt();
    let result = engine.execute_window(&p, &mut source, w, &c).unwrap();
    actual_metal(&result);
    assert!(result.tile.valid[0]);
    assert!((f64::from(value(&result, 0)) - expected).abs() <= 1e-4);
    drop(result);
    // East donor of exactly north sample has zero bilinear weight but is still declared.
    source.filled[8 * 35 + 17] = true;
    let result = engine.execute_window(&p, &mut source, w, &c).unwrap();
    actual_metal(&result);
    assert!(result.tile.filled[0]);
    drop(result);
    source.valid[8 * 35 + 17] = false;
    source.filled[8 * 35 + 17] = false;
    source.values[8 * 35 + 17] = f32::NAN;
    let result = engine.execute_window(&p, &mut source, w, &c).unwrap();
    actual_metal(&result);
    assert!(!result.tile.valid[0]);
    assert!(!result.tile.filled[0]);
}
#[test]
fn native_illumination_matches_cpu_full_reverse_partitions_and_quality() {
    let Some(mut engine) = gpu(Backend::RequireMetal, 0) else {
        return;
    };
    let mut cpu = TerrainExecutor::new(Backend::Cpu, 0);
    let c = TerrainReadControl::new(BUDGET).unwrap();
    // Dyadic heights keep the local exact accumulator well-conditioned while
    // providing irregular ridges, negative heights, missing and filled samples.
    let mut source = Surface::new(71, 39, 2., |x, y| {
        ((x % 19).pow(2) - 5 * (y % 7) - 20) as f32 * 0.25
    });
    source.valid[20 * 71 + 32] = false;
    source.values[20 * 71 + 32] = f32::NAN;
    source.filled[17 * 71 + 34] = true;
    let whole = source.whole();
    let mut maximum: f32 = 0.;
    for quality in [TerrainQuality::Preview, TerrainQuality::Final] {
        for op in [local(35., 6.), sky(8., (8, 8.), (16, 4.))] {
            let p = plan(op, &source, quality, "mixed-dyadic-surface");
            let reference = cpu.execute_window(&p, &mut source, whole, &c).unwrap();
            let full = engine.execute_window(&p, &mut source, whole, &c).unwrap();
            actual_metal(&full);
            maximum = maximum.max(compare(&reference.tile, &full.tile, 1e-4));
            for size in [13u32, 31, 64] {
                let mut windows = Vec::new();
                for y in (0..whole.height).step_by(size as usize) {
                    for x in (0..whole.width).step_by(size as usize) {
                        windows.push(GridWindow {
                            x: i64::from(x),
                            y: i64::from(y),
                            width: size.min(whole.width - x),
                            height: size.min(whole.height - y),
                        });
                    }
                }
                for w in windows.into_iter().rev() {
                    let part = engine.execute_window(&p, &mut source, w, &c).unwrap();
                    actual_metal(&part);
                    maximum = maximum.max(compare(&reference.tile, &part.tile, 1e-4));
                    // Identical donor schedule and exact integer arithmetic,
                    // independent of input tile range and dyadic exponent.
                    compare(&full.tile, &part.tile, 0.);
                }
            }
        }
    }
    eprintln!("illumination actual-Metal maximum normalized error={maximum}");
    drop(engine);
    drop(cpu);
    assert_eq!(c.used_bytes(), 0);
}
#[test]
fn precision_refusal_is_explicit_and_auto_fallback_never_occupies_a_metal_cache_key() {
    let Some(mut strict) = gpu(Backend::RequireMetal, 0) else {
        return;
    };
    let mut auto = TerrainExecutor::new(Backend::Auto, 4 * 1024 * 1024);
    let mut cpu = TerrainExecutor::new(Backend::Cpu, 0);
    let c = TerrainReadControl::new(BUDGET).unwrap();
    let mut source = Surface::new(19, 19, 1., |x, y| 16_777_216. + (4 * ((x + y) % 3)) as f32);
    let w = GridWindow {
        x: 9,
        y: 9,
        width: 1,
        height: 1,
    };
    let p = plan(
        sky(4., (8, 4.), (8, 4.)),
        &source,
        TerrainQuality::Final,
        "high-offset-sky",
    );
    let error = strict
        .execute_window(&p, &mut source, w, &c)
        .err()
        .expect("strict precision refusal")
        .to_string();
    assert!(error.contains("normalized error budget"), "{error}");
    let reference = cpu.execute_window(&p, &mut source, w, &c).unwrap();
    for _ in 0..2 {
        let result = auto.execute_window(&p, &mut source, w, &c).unwrap();
        assert!(matches!(result.stats.nodes[0].backend, ActualBackend::Cpu));
        assert!(
            result.stats.nodes[0]
                .fallback
                .as_deref()
                .unwrap()
                .contains("normalized error budget")
        );
        assert_eq!(result.stats.cache_hits, 0);
        compare(&reference.tile, &result.tile, 0.);
    }
    // An ordinary admitted local fit over the same large common height works.
    let p = plan(
        local(30., 2.),
        &source,
        TerrainQuality::Final,
        "high-offset-local",
    );
    let result = strict.execute_window(&p, &mut source, w, &c).unwrap();
    actual_metal(&result);
}
#[test]
fn submitted_cancellation_allocation_failure_and_command_failure_release_native_leases() {
    let Some(mut strict) = gpu(Backend::RequireMetal, 0) else {
        return;
    };
    let mut source = Surface::new(19, 19, 2., |x, y| (x * x - 3 * y) as f32);
    let w = GridWindow {
        x: 6,
        y: 6,
        width: 7,
        height: 7,
    };
    for op in [local(30., 4.), sky(8., (8, 8.), (8, 8.))] {
        let p = plan(op, &source, TerrainQuality::Final, "failure-lifetimes");
        let c = TerrainReadControl::new(BUDGET).unwrap();
        strict.inject_gpu_allocation_failure(true);
        assert!(strict.execute_window(&p, &mut source, w, &c).is_err());
        assert_eq!(c.used_bytes(), 0);
        strict.inject_gpu_allocation_failure(false);
        strict.inject_gpu_command_failure(true);
        assert!(strict.execute_window(&p, &mut source, w, &c).is_err());
        assert_eq!(c.used_bytes(), 0);
        strict.inject_gpu_command_failure(false);
        strict.inject_gpu_cancellation_after_submit(true);
        assert!(matches!(
            strict.execute_window(&p, &mut source, w, &c),
            Err(TerrainReadError::Cancelled)
        ));
        assert_eq!(c.used_bytes(), 0);
        strict.inject_gpu_cancellation_after_submit(false);
        let c = TerrainReadControl::new(64 * 1024).unwrap();
        assert!(matches!(
            strict.execute_window(&p, &mut source, w, &c),
            Err(TerrainReadError::BudgetExceeded { .. })
        ));
        assert_eq!(c.used_bytes(), 0);
    }
}

#[test]
fn inactive_adjustment_uses_classic_and_sensitive_downstream_keeps_canonical_preparation() {
    let Some(mut strict) = gpu(Backend::RequireMetal, 0) else {
        return;
    };
    let mut auto = TerrainExecutor::new(Backend::Auto, 4 * 1024 * 1024);
    let mut cpu = TerrainExecutor::new(Backend::Cpu, 0);
    let c = TerrainReadControl::new(BUDGET).unwrap();
    let mut source = Surface::new(19, 19, 2., |x, y| (x * x - 3 * y) as f32);
    let w = GridWindow {
        x: 6,
        y: 6,
        width: 7,
        height: 7,
    };
    let inactive = TerrainOperation::LocalCurvatureLightV1 {
        elevation: TerrainInput::OriginalElevation,
        radius_m: f64::MAX,
        curvature_scale_per_m: 1e-300,
        azimuth_deg: 315.,
        altitude_deg: 45.,
        z_factor: 1.,
        max_turn_deg: 30.,
        strength: 0.,
    };
    let p = plan(
        inactive,
        &source,
        TerrainQuality::Final,
        "inactive-estimator",
    );
    let result = strict.execute_window(&p, &mut source, w, &c).unwrap();
    actual_metal(&result);
    let classic = TerrainOperation::Classic {
        elevation: TerrainInput::OriginalElevation,
        algorithm: ClassicAlgorithm::HornLambertV1,
        azimuth_deg: 315.,
        altitude_deg: 45.,
        z_factor: 1.,
    };
    let p = plan(
        classic,
        &source,
        TerrainQuality::Final,
        "inactive-estimator",
    );
    let expected = strict.execute_window(&p, &mut source, w, &c).unwrap();
    compare(&expected.tile, &result.tile, 0.);
    drop(expected);
    drop(result);
    for op in [local(30., 4.), sky(8., (8, 8.), (8, 8.))] {
        let a = TerrainNodeId("00000000-0000-0000-0000-000000000312".parse().unwrap());
        let b = TerrainNodeId("00000000-0000-0000-0000-000000000313".parse().unwrap());
        let graph = TerrainPipeline {
            version: PIPELINE_VERSION,
            nodes: vec![
                TerrainNode {
                    id: a,
                    enabled: true,
                    bypass: None,
                    operation: op,
                },
                TerrainNode {
                    id: b,
                    enabled: true,
                    bypass: None,
                    operation: TerrainOperation::LevelsV1 {
                        shade: TerrainInput::Node { id: a },
                        input_range: [0., 1.],
                        gamma: 10.,
                        output_range: [0., 1.],
                    },
                },
            ],
            output: TerrainInput::Node { id: b },
        };
        let p = CompiledTerrainPlan::procedural(
            &graph,
            &source.grid,
            TerrainQuality::Final,
            "sensitive-illumination",
        )
        .unwrap();
        assert!(
            strict
                .execute_window(&p, &mut source, w, &c)
                .err()
                .unwrap()
                .to_string()
                .contains("canonical CPU")
        );
        let reference = cpu.execute_window(&p, &mut source, w, &c).unwrap();
        let actual = auto.execute_window(&p, &mut source, w, &c).unwrap();
        assert!(matches!(actual.stats.nodes[0].backend, ActualBackend::Cpu));
        assert!(
            actual.stats.nodes[0]
                .fallback
                .as_deref()
                .unwrap()
                .contains("canonical CPU")
        );
        assert!(matches!(
            actual.stats.nodes[1].backend,
            ActualBackend::Metal
        ));
        compare(&reference.tile, &actual.tile, 1e-4);
    }
}
