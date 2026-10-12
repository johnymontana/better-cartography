//! Physical elevation and topology gates for the finite #32 filters. Oracles
//! below use closed-form one-step weights, reflection symmetry and independently
//! generated metric surfaces, not production stencil helpers.
use carto_core::{Crs, terrain::*};
use carto_terrain::{
    BudgetedTerrainTile, ElevationProvider, TerrainReadControl, TerrainReadError,
    executor::{ActualBackend, Backend, CompiledTerrainPlan, TerrainExecutor},
};

const BUDGET: u64 = 32 * 1024 * 1024;
// Declared before measurement for these Earth-height fixtures (|z| < 3000 m).
// Metre error is checked separately from the normalized downstream shade gate.
const ELEVATION_TOLERANCE_M: f64 = 0.002;
const SHADE_TOLERANCE: f64 = 1e-4;

#[derive(Clone)]
struct Surface {
    grid: ProcessingGrid,
    values: Vec<f32>,
    valid: Vec<bool>,
    filled: Vec<bool>,
    reads: Vec<GridWindow>,
}
impl Surface {
    fn new(width: u32, height: u32, resolution: f64, f: impl Fn(f64, f64) -> f64) -> Self {
        let mut values = Vec::new();
        for row in 0..height {
            for col in 0..width {
                let east = (f64::from(col) - f64::from(width / 2)) * resolution;
                let north = (f64::from(height / 2) - f64::from(row)) * resolution;
                values.push(f(east, north) as f32);
            }
        }
        let n = values.len();
        Self {
            grid: ProcessingGrid {
                crs: Crs::Epsg { code: 2056 },
                origin: [2_600_000.0, 1_200_000.0],
                resolution_m: resolution,
                width: width.into(),
                height: height.into(),
            },
            values,
            valid: vec![true; n],
            filled: vec![false; n],
            reads: vec![],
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
        window: GridWindow,
        control: &TerrainReadControl,
    ) -> Result<BudgetedTerrainTile, TerrainReadError> {
        control.check_cancelled()?;
        self.reads.push(window);
        let n = window.checked_cells().unwrap();
        let memory = control.reserve_bytes(n as u64 * 6)?;
        let mut values = vec![f32::NAN; n];
        let mut valid = vec![false; n];
        let mut filled = vec![false; n];
        for y in 0..window.height {
            for x in 0..window.width {
                let gx = window.x + i64::from(x);
                let gy = window.y + i64::from(y);
                if gx < 0 || gy < 0 || gx as u64 >= self.grid.width || gy as u64 >= self.grid.height
                {
                    continue;
                }
                let from = gy as usize * self.grid.width as usize + gx as usize;
                let to = (y * window.width + x) as usize;
                values[to] = self.values[from];
                valid[to] = self.valid[from];
                filled[to] = self.filled[from];
            }
        }
        BudgetedTerrainTile::new(
            TerrainTile {
                window,
                values: TerrainValues::Elevation(values),
                valid,
                filled,
            },
            memory,
        )
    }
}
fn node(operation: TerrainOperation) -> TerrainNode {
    TerrainNode {
        id: TerrainNodeId::new(),
        enabled: true,
        bypass: None,
        operation,
    }
}
fn pipeline(nodes: Vec<TerrainNode>) -> TerrainPipeline {
    TerrainPipeline {
        version: PIPELINE_VERSION,
        output: TerrainInput::Node {
            id: nodes.last().unwrap().id,
        },
        nodes,
    }
}
fn gaussian(sigma: f64, truncate: f64) -> TerrainOperation {
    TerrainOperation::GaussianV1 {
        elevation: TerrainInput::OriginalElevation,
        sigma_m: sigma,
        truncate_sigma: truncate,
    }
}
fn bilateral(sigma: f64, range: f64, truncate: f64) -> TerrainOperation {
    TerrainOperation::BilateralV1 {
        elevation: TerrainInput::OriginalElevation,
        spatial_sigma_m: sigma,
        range_sigma_m: range,
        truncate_sigma: truncate,
    }
}
fn diffusion(sigma: f64, threshold: f64) -> TerrainOperation {
    TerrainOperation::PeronaMalikV1 {
        elevation: TerrainInput::OriginalElevation,
        diffusion_sigma_m: sigma,
        gradient_threshold: threshold,
    }
}
fn classic(elevation: TerrainInput) -> TerrainOperation {
    TerrainOperation::Classic {
        elevation,
        algorithm: ClassicAlgorithm::HornLambertV1,
        azimuth_deg: 315.0,
        altitude_deg: 45.0,
        z_factor: 1.0,
    }
}
fn values(tile: &TerrainTile) -> &[f32] {
    match &tile.values {
        TerrainValues::Elevation(v) | TerrainValues::ScalarShade(v) => v,
        _ => panic!("expected scalar"),
    }
}
fn compile(pipeline: &TerrainPipeline, surface: &Surface, scale: f64) -> CompiledTerrainPlan {
    CompiledTerrainPlan::procedural_with_scale(
        pipeline,
        &surface.grid,
        TerrainQuality::Final,
        "generalization-analytical-v1",
        scale,
    )
    .unwrap()
}
fn run_cpu(pipeline: &TerrainPipeline, surface: &mut Surface, scale: f64) -> TerrainTile {
    let plan = compile(pipeline, surface, scale);
    let control = TerrainReadControl::new(BUDGET).unwrap();
    let mut executor = TerrainExecutor::new(Backend::Cpu, 0);
    let window = surface.whole();
    let result = executor
        .execute_window(&plan, surface, window, &control)
        .unwrap();
    let output = TerrainTile::clone(&result.tile);
    drop(result);
    drop(executor);
    assert_eq!(control.used_bytes(), 0);
    output
}
fn near(actual: f64, expected: f64, tolerance: f64) {
    assert!(
        actual.is_finite() && (actual - expected).abs() <= tolerance,
        "{actual} != {expected}, tolerance {tolerance}"
    );
}

#[test]
fn single_step_closed_form_impulse_oracles_distinguish_the_filters() {
    let mut surface = Surface::new(
        9,
        9,
        1.0,
        |x, y| if x == 0.0 && y == 0.0 { 2.0 } else { 0.0 },
    );
    let g = run_cpu(
        &pipeline(vec![node(gaussian(1., 1.))]),
        &mut surface,
        25_000.,
    );
    // Independent normalized [exp(-.5),1,exp(-.5)] product kernel.
    near(
        values(&g)[40].into(),
        2. / (1. + 2. * (-0.5_f64).exp()).powi(2),
        1e-7,
    );
    // Centre range weight is one; cardinal and diagonal weights combine the
    // spatial exponent with (2 / 2)^2 / 2 range attenuation.
    let b = run_cpu(
        &pipeline(vec![node(bilateral(1.0, 2.0, 1.0))]),
        &mut surface,
        25_000.0,
    );
    near(
        values(&b)[40].into(),
        2.0 / (1.0 + 4.0 * (-1.0_f64).exp() + 4.0 * (-1.5_f64).exp()),
        1e-7,
    );
    // t = sigma²/2 = 0.125 cells² => one Jacobi step, lambda .125.
    // Each cardinal flux is -2/(1+2²), so the centre is 2-.125*1.6=1.8.
    let d = run_cpu(
        &pipeline(vec![node(diffusion(0.5, 1.0))]),
        &mut surface,
        25_000.0,
    );
    near(values(&d)[40].into(), 1.8, 1e-7);
    near(values(&d)[39].into(), 0.05, 1e-8);
    assert_eq!(
        values(&d)[30],
        0.0,
        "one cardinal step has no diagonal influence"
    );
    assert!(b.valid[40] && d.valid[40]);
}

#[test]
fn metric_ridge_location_is_preserved_and_source_is_immutable() {
    let resolution = 10.0;
    let mut surface = Surface::new(65, 49, resolution, |x, y| {
        // Reflection symmetry fixes the ridge to x=0 independently of either
        // algorithm. Orthogonal relief prevents this being merely a 1D row.
        1800.0 + 80.0 * (-(x / 65.0).powi(2)).exp() + 3.0 * (y / 23.0).cos()
    });
    let original = surface.values.clone();
    for op in [
        gaussian(15., 3.),
        bilateral(15.0, 12.0, 3.0),
        diffusion(10.0, 1.0),
    ] {
        let result = run_cpu(&pipeline(vec![node(op)]), &mut surface, 25_000.0);
        for y in 10..39 {
            let peak = (10..55)
                .max_by(|&a, &b| {
                    values(&result)[y * 65 + a].total_cmp(&values(&result)[y * 65 + b])
                })
                .unwrap();
            let displacement_m = (peak as f64 - 32.0).abs() * resolution;
            assert!(
                displacement_m <= 0.5 * resolution,
                "ridge shifted {displacement_m} m"
            );
            assert!(result.valid[y * 65 + peak]);
        }
        assert_eq!(
            surface.values, original,
            "derived filter mutated analytical source"
        );
        assert!(
            values(&result)
                .iter()
                .zip(&result.valid)
                .all(|(v, valid)| !valid || v.is_finite())
        );
    }
}

fn cases() -> Vec<(&'static str, TerrainPipeline)> {
    let b = node(bilateral(15.0, 20.0, 2.0));
    let d = node(diffusion(10.0, 0.8));
    let b_shade = node(classic(TerrainInput::Node { id: b.id }));
    let d_shade = node(classic(TerrainInput::Node { id: d.id }));
    let g = node(gaussian(15., 3.));
    let g_shade = node(classic(TerrainInput::Node { id: g.id }));
    let scale = node(TerrainOperation::ScaleBlendShadeV1 {
        fine: TerrainInput::Node { id: b_shade.id },
        coarse: TerrainInput::Node { id: d_shade.id },
        scale_anchors: [25_000.0, 500_000.0],
    });
    vec![
        ("bilateral", pipeline(vec![b.clone()])),
        ("perona-malik", pipeline(vec![d.clone()])),
        ("bilateral-horn", pipeline(vec![b.clone(), b_shade.clone()])),
        (
            "perona-malik-horn",
            pipeline(vec![d.clone(), d_shade.clone()]),
        ),
        ("gaussian", pipeline(vec![g.clone()])),
        ("gaussian-horn", pipeline(vec![g, g_shade])),
        ("scale-blend", pipeline(vec![b, d, b_shade, d_shade, scale])),
    ]
}
fn complex_surface() -> Surface {
    let mut surface = Surface::new(53, 47, 10.0, |x, y| {
        -80.0 + 0.15 * x - 0.08 * y + 30.0 * (x / 90.0).sin() * (y / 75.0).cos()
    });
    for y in 17..21 {
        for x in 25..28 {
            let i = y * 53 + x;
            surface.valid[i] = false;
            surface.values[i] = f32::NAN;
        }
    }
    surface.filled[12 * 53 + 15] = true;
    surface
}
fn windows(surface: &Surface, size: u32) -> Vec<GridWindow> {
    let mut result = vec![];
    for y in (0..surface.grid.height as u32).step_by(size as usize) {
        for x in (0..surface.grid.width as u32).step_by(size as usize) {
            result.push(GridWindow {
                x: x.into(),
                y: y.into(),
                width: size.min(surface.grid.width as u32 - x),
                height: size.min(surface.grid.height as u32 - y),
            });
        }
    }
    result
}
fn compare(actual: &TerrainTile, expected: &TerrainTile, exact: bool) -> (usize, f64) {
    let mut count = 0;
    let mut max_error = 0.0_f64;
    for row in 0..actual.window.height {
        for column in 0..actual.window.width {
            let i = (row * actual.window.width + column) as usize;
            let j = (actual.window.y as usize + row as usize) * expected.window.width as usize
                + actual.window.x as usize
                + column as usize;
            assert_eq!(
                actual.valid[i], expected.valid[j],
                "mask at ({column},{row}) in {:?}",
                actual.window
            );
            assert_eq!(
                actual.filled[i], expected.filled[j],
                "filled at ({column},{row})"
            );
            if !actual.valid[i] {
                continue;
            }
            let a = values(actual)[i];
            let b = values(expected)[j];
            assert!(a.is_finite() && b.is_finite());
            if exact {
                assert_eq!(
                    a.to_bits(),
                    b.to_bits(),
                    "partition changed sample at ({column},{row})"
                );
            }
            let error = f64::from(a - b).abs();
            let tolerance = if matches!(actual.values, TerrainValues::Elevation(_)) {
                ELEVATION_TOLERANCE_M
            } else {
                SHADE_TOLERANCE
            };
            assert!(error <= tolerance, "{a} != {b}: {error} > {tolerance}");
            max_error = max_error.max(error);
            count += 1;
        }
    }
    (count, max_error)
}
#[test]
fn cpu_mixed_filter_graphs_have_exact_partition_cache_and_order_independence() {
    let mut surface = complex_surface();
    for (name, pipeline) in cases() {
        let expected = run_cpu(&pipeline, &mut surface, 100_000.0);
        let plan = compile(&pipeline, &surface, 100_000.0);
        let control = TerrainReadControl::new(BUDGET).unwrap();
        let mut engine = TerrainExecutor::new(Backend::Cpu, 48 * 1024);
        for size in [7, 16, 64] {
            let mut tiles = windows(&surface, size);
            for reverse in [false, true] {
                if reverse {
                    tiles.reverse();
                }
                let mut count = 0;
                for window in &tiles {
                    let result = engine
                        .execute_window(&plan, &mut surface, *window, &control)
                        .unwrap();
                    count += compare(&result.tile, &expected, true).0;
                }
                assert!(count > 1000, "{name}: insufficient valid pixels");
            }
        }
        drop(engine);
        assert_eq!(control.used_bytes(), 0);
    }
}
#[test]
fn actual_metal_filters_and_downstream_shade_match_cpu_and_exact_full_tiled_results() {
    let mut engine = TerrainExecutor::new(Backend::RequireMetal, 0);
    if !engine.metal_available() {
        assert!(
            std::env::var_os("CARTO_REQUIRE_GPU").is_none_or(|v| v != "1"),
            "required Metal missing: {:?}",
            engine.metal_unavailable_reason()
        );
        eprintln!("skipped generalization Metal parity: no Metal device");
        return;
    }
    let mut surface = complex_surface();
    let control = TerrainReadControl::new(BUDGET).unwrap();
    for (name, pipeline) in cases() {
        let expected = run_cpu(&pipeline, &mut surface, 100_000.0);
        let plan = compile(&pipeline, &surface, 100_000.0);
        let full = surface.whole();
        let reference = engine
            .execute_window(&plan, &mut surface, full, &control)
            .unwrap();
        assert!(
            reference
                .stats
                .nodes
                .iter()
                .all(|n| n.backend == ActualBackend::Metal)
        );
        let mut maximum = compare(&reference.tile, &expected, false).1;
        for size in [7, 16, 64] {
            for window in windows(&surface, size).into_iter().rev() {
                let result = engine
                    .execute_window(&plan, &mut surface, window, &control)
                    .unwrap();
                assert!(
                    result
                        .stats
                        .nodes
                        .iter()
                        .all(|n| n.backend == ActualBackend::Metal)
                );
                compare(&result.tile, &reference.tile, true);
                maximum = maximum.max(compare(&result.tile, &expected, false).1);
            }
        }
        eprintln!("generalization-quality {name}: max_error={maximum:.9}");
    }
    drop(engine);
    assert_eq!(control.used_bytes(), 0);
}

#[test]
fn native_generalization_failure_and_cancellation_release_all_pass_leases() {
    let mut required = TerrainExecutor::new(Backend::RequireMetal, 0);
    if !required.metal_available() {
        assert!(std::env::var_os("CARTO_REQUIRE_GPU").is_none_or(|v| v != "1"));
        eprintln!("skipped generalization resource failures: no Metal device");
        return;
    }
    let mut surface = Surface::new(129, 65, 1., |x, y| 100. + 0.5 * x - 0.2 * y);
    let window = GridWindow {
        x: 16,
        y: 16,
        width: 32,
        height: 32,
    };
    for operation in [gaussian(1., 2.), bilateral(1., 2., 2.), diffusion(1., 0.8)] {
        let plan = compile(&pipeline(vec![node(operation)]), &surface, 25_000.);
        let control = TerrainReadControl::new(BUDGET).unwrap();
        let expected = TerrainExecutor::new(Backend::Cpu, 0)
            .execute_window(&plan, &mut surface, window, &control)
            .unwrap();
        for command_failure in [false, true] {
            let mut auto = TerrainExecutor::new(Backend::Auto, 0);
            auto.inject_gpu_allocation_failure(!command_failure);
            auto.inject_gpu_command_failure(command_failure);
            let output = auto
                .execute_window(&plan, &mut surface, window, &control)
                .unwrap();
            assert_eq!(output.tile.values, expected.tile.values);
            assert_eq!(output.tile.valid, expected.tile.valid);
            assert_eq!(output.tile.filled, expected.tile.filled);
            assert!(output.stats.nodes.iter().all(|n| {
                n.backend == ActualBackend::Cpu
                    && n.fallback
                        .as_deref()
                        .is_some_and(|reason| reason.contains("injected"))
            }));
            drop(output);
            assert_eq!(control.used_bytes(), expected.reserved_bytes());
        }
        drop(expected);
        assert_eq!(control.used_bytes(), 0);
        required.inject_gpu_cancellation_after_submit(true);
        assert!(matches!(
            required.execute_window(&plan, &mut surface, window, &control),
            Err(TerrainReadError::Cancelled)
        ));
        assert_eq!(control.used_bytes(), 0);
        required.inject_gpu_cancellation_after_submit(false);
        let fresh = TerrainReadControl::new(BUDGET).unwrap();
        let recovered = required
            .execute_window(&plan, &mut surface, window, &fresh)
            .unwrap();
        assert!(
            recovered
                .stats
                .nodes
                .iter()
                .all(|n| n.backend == ActualBackend::Metal)
        );
        drop(recovered);
        assert_eq!(fresh.used_bytes(), 0);
    }
}

#[test]
fn native_generalization_budget_errors_remain_typed_and_optional_cache_retries() {
    let mut required = TerrainExecutor::new(Backend::RequireMetal, 0);
    if !required.metal_available() {
        assert!(std::env::var_os("CARTO_REQUIRE_GPU").is_none_or(|v| v != "1"));
        eprintln!("skipped generalization native budget: no Metal device");
        return;
    }
    let mut surface = Surface::new(129, 65, 1., |x, y| 100. + 0.5 * x - 0.2 * y);
    let prior = GridWindow {
        x: 4,
        y: 16,
        width: 32,
        height: 32,
    };
    let requested = GridWindow { x: 68, ..prior };
    for operation in [gaussian(1., 2.), bilateral(1., 2., 2.), diffusion(1., 0.8)] {
        let plan = compile(&pipeline(vec![node(operation)]), &surface, 25_000.);
        // CPU's small tiles fit. Seven native buffers require at least seven
        // 64 KiB allocations, so failure must come from native admission.
        let tight = TerrainReadControl::new(150_000).unwrap();
        assert!(matches!(
            required.execute_window(&plan, &mut surface, requested, &tight),
            Err(TerrainReadError::BudgetExceeded { .. })
        ));
        assert_eq!(tight.used_bytes(), 0);
        let fallback = TerrainExecutor::new(Backend::Auto, 0)
            .execute_window(&plan, &mut surface, requested, &tight)
            .unwrap();
        assert!(fallback.stats.nodes.iter().all(|n| {
            n.backend == ActualBackend::Cpu
                && n.fallback
                    .as_deref()
                    .is_some_and(|reason| reason.contains("budget exceeded"))
        }));
        drop(fallback);
        assert_eq!(tight.used_bytes(), 0);
        for backend in [Backend::RequireMetal, Backend::Auto] {
            // Device-specific heap alignment is measured by its admitted lease,
            // without timing or baking one GPU model's allocation sizes in.
            let probe = TerrainReadControl::new(BUDGET).unwrap();
            let cold = TerrainExecutor::new(backend, 0)
                .execute_window(&plan, &mut surface, requested, &probe)
                .unwrap();
            let expected = TerrainTile::clone(&cold.tile);
            let limit = probe.peak_bytes() + 1024;
            drop(cold);
            assert_eq!(probe.used_bytes(), 0);
            let control = TerrainReadControl::new(limit).unwrap();
            let mut warm = TerrainExecutor::new(backend, 128 * 1024);
            drop(
                warm.execute_window(&plan, &mut surface, prior, &control)
                    .unwrap(),
            );
            assert!(control.used_bytes() > 1024);
            let reads_before = surface.reads.len();
            let output = warm
                .execute_window(&plan, &mut surface, requested, &control)
                .unwrap();
            assert_eq!(
                surface.reads.len() - reads_before,
                2,
                "cache pressure must evict and retry"
            );
            assert_eq!(output.tile.values, expected.values);
            assert_eq!(output.tile.valid, expected.valid);
            assert_eq!(output.tile.filled, expected.filled);
            assert!(
                output
                    .stats
                    .nodes
                    .iter()
                    .all(|n| n.backend == ActualBackend::Metal && n.fallback.is_none())
            );
            drop(output);
            assert_eq!(
                control.used_bytes(),
                0,
                "retry must not retain new cache entries"
            );
        }
    }
}

#[test]
fn stored_scale_selects_branches_and_never_comes_from_processing_resolution() {
    let mut surface = complex_surface();
    let all = cases();
    let pipeline = &all.last().unwrap().1;
    assert!(
        CompiledTerrainPlan::procedural(
            pipeline,
            &surface.grid,
            TerrainQuality::Final,
            "scale-required"
        )
        .is_err()
    );
    let fine = run_cpu(&all[2].1, &mut surface, 25_000.0);
    let coarse = run_cpu(&all[3].1, &mut surface, 25_000.0);
    for (scale, weight) in [
        (25_000.0, 0.0),
        (500_000.0, 1.0),
        ((25_000.0_f64 * 500_000.0).sqrt(), 0.5),
    ] {
        let actual = run_cpu(pipeline, &mut surface, scale);
        for i in 0..actual.valid.len() {
            let valid = if weight == 0.0 {
                fine.valid[i]
            } else if weight == 1.0 {
                coarse.valid[i]
            } else {
                fine.valid[i] && coarse.valid[i]
            };
            assert_eq!(actual.valid[i], valid);
            if valid {
                let expected = if weight == 0.0 {
                    values(&fine)[i]
                } else if weight == 1.0 {
                    values(&coarse)[i]
                } else {
                    ((f64::from(values(&fine)[i]) + f64::from(values(&coarse)[i])) * 0.5) as f32
                };
                near(values(&actual)[i].into(), expected.into(), 1e-7);
            }
        }
    }
}

#[test]
fn changing_stored_scale_reuses_filter_branches_but_not_the_resolved_blend() {
    let mut surface = complex_surface();
    let pipeline = cases().pop().unwrap().1;
    let first = compile(&pipeline, &surface, 100_000.0);
    let second = compile(&pipeline, &surface, 200_000.0);
    assert_ne!(first.identity(), second.identity());
    let expected_first = run_cpu(&pipeline, &mut surface, 100_000.0);
    let expected_second = run_cpu(&pipeline, &mut surface, 200_000.0);
    assert!(expected_first.valid.iter().enumerate().any(|(i, &valid)| {
        valid
            && expected_second.valid[i]
            && (values(&expected_first)[i] - values(&expected_second)[i]).abs() > 1e-5
    }));
    let control = TerrainReadControl::new(BUDGET).unwrap();
    let window = surface.whole();
    let mut executor = TerrainExecutor::new(Backend::Cpu, 1024 * 1024);
    let original = executor
        .execute_window(&first, &mut surface, window, &control)
        .unwrap();
    assert_eq!(original.stats.cache_hits, 0);
    compare(&original.tile, &expected_first, true);
    drop(original);
    let changed = executor
        .execute_window(&second, &mut surface, window, &control)
        .unwrap();
    // Two filters and their two shades are numerically independent of scale;
    // the resolved Combine weights change and must produce a fresh result.
    assert_eq!(changed.stats.cache_hits, 4);
    compare(&changed.tile, &expected_second, true);
    assert_eq!(
        changed.stats.nodes.last().unwrap().backend,
        ActualBackend::Cpu
    );
    drop(changed);
    let restored = executor
        .execute_window(&first, &mut surface, window, &control)
        .unwrap();
    assert_eq!(restored.stats.cache_hits, 5);
    compare(&restored.tile, &expected_first, true);
    drop(restored);
    drop(executor);
    assert_eq!(control.used_bytes(), 0);
}

#[test]
fn hard_masks_canonicalize_generalized_elevation_before_any_gpu_classification() {
    let mut auto = TerrainExecutor::new(Backend::Auto, 1024 * 1024);
    if !auto.metal_available() {
        assert!(std::env::var_os("CARTO_REQUIRE_GPU").is_none_or(|v| v != "1"));
        eprintln!("skipped generalized hard mask Metal parity: no Metal device");
        return;
    }
    for operation in [
        gaussian(15., 3.),
        bilateral(15., 20., 2.),
        diffusion(10., 0.8),
    ] {
        let mut surface = complex_surface();
        let elevation = node(operation);
        let mask = node(TerrainOperation::ElevationMaskV1 {
            elevation: TerrainInput::Node { id: elevation.id },
            range_m: [-80., 0.],
        });
        let plan = compile(&pipeline(vec![elevation, mask]), &surface, 25_000.);
        assert!(plan.requires_canonical_cpu_preparation());
        let control = TerrainReadControl::new(BUDGET).unwrap();
        let window = surface.whole();
        let error = TerrainExecutor::new(Backend::RequireMetal, 0)
            .execute_window(&plan, &mut surface, window, &control)
            .err()
            .unwrap();
        assert!(error.to_string().contains("canonical CPU"));
        assert!(surface.reads.is_empty());
        let expected = TerrainExecutor::new(Backend::Cpu, 0)
            .execute_window(&plan, &mut surface, window, &control)
            .unwrap();
        let actual = auto
            .execute_window(&plan, &mut surface, window, &control)
            .unwrap();
        assert_eq!(actual.tile.valid, expected.tile.valid);
        assert_eq!(actual.tile.filled, expected.tile.filled);
        let (TerrainValues::Mask(a), TerrainValues::Mask(b)) =
            (&actual.tile.values, &expected.tile.values)
        else {
            panic!("mask expected")
        };
        for (i, &valid) in actual.tile.valid.iter().enumerate() {
            if valid {
                assert_eq!(a[i].to_bits(), b[i].to_bits());
            }
        }
        assert_eq!(actual.stats.nodes[0].backend, ActualBackend::Cpu);
        assert!(
            actual.stats.nodes[0]
                .fallback
                .as_deref()
                .unwrap()
                .contains("canonical CPU")
        );
        assert_eq!(actual.stats.nodes[1].backend, ActualBackend::Metal);
        drop(actual);
        drop(expected);
        auto.clear_cache();
        assert_eq!(control.used_bytes(), 0);
    }
}

#[test]
fn tint_and_modulation_keep_generalized_ancestors_canonical() {
    let mut auto = TerrainExecutor::new(Backend::Auto, 0);
    if !auto.metal_available() {
        assert!(std::env::var_os("CARTO_REQUIRE_GPU").is_none_or(|v| v != "1"));
        eprintln!("skipped generalized tint integration: no Metal device");
        return;
    }
    for operation in [
        gaussian(15., 3.),
        bilateral(15., 20., 2.),
        diffusion(10., 0.8),
    ] {
        let mut surface = complex_surface();
        let elevation = node(operation);
        let tint = node(TerrainOperation::TintV1 {
            elevation: TerrainInput::Node { id: elevation.id },
            stops: vec![
                TerrainTintStop {
                    elevation_m: -1000.,
                    srgb: [0.2, 0.4, 0.8, 0.25],
                },
                TerrainTintStop {
                    elevation_m: 1000.,
                    srgb: [0.8, 0.6, 0.3, 0.75],
                },
            ],
            stepped: false,
            reference_m: 100.,
        });
        let shade = node(classic(TerrainInput::Node { id: elevation.id }));
        let output = node(TerrainOperation::ModulateColorV1 {
            color: TerrainInput::Node { id: tint.id },
            shade: TerrainInput::Node { id: shade.id },
            strength: 0.7,
        });
        let plan = compile(
            &pipeline(vec![elevation, tint, shade, output]),
            &surface,
            25_000.,
        );
        assert!(plan.requires_canonical_cpu_preparation());
        let control = TerrainReadControl::new(BUDGET).unwrap();
        let window = surface.whole();
        let error = TerrainExecutor::new(Backend::RequireMetal, 0)
            .execute_window(&plan, &mut surface, window, &control)
            .err()
            .unwrap();
        assert!(error.to_string().contains("canonical CPU"));
        assert!(surface.reads.is_empty());
        let expected = TerrainExecutor::new(Backend::Cpu, 0)
            .execute_window(&plan, &mut surface, window, &control)
            .unwrap();
        let actual = auto
            .execute_window(&plan, &mut surface, window, &control)
            .unwrap();
        assert_eq!(actual.tile.valid, expected.tile.valid);
        assert_eq!(actual.tile.filled, expected.tile.filled);
        let (TerrainValues::Color(a), TerrainValues::Color(b)) =
            (&actual.tile.values, &expected.tile.values)
        else {
            panic!("color expected")
        };
        for (i, &valid) in actual.tile.valid.iter().enumerate() {
            if valid {
                for channel in 0..4 {
                    near(a[i][channel].into(), b[i][channel].into(), SHADE_TOLERANCE);
                }
                assert_eq!(a[i][3].to_bits(), b[i][3].to_bits());
            }
        }
        assert!(actual.stats.nodes[..3].iter().all(|n| {
            n.backend == ActualBackend::Cpu
                && n.fallback
                    .as_deref()
                    .is_some_and(|s| s.contains("canonical CPU"))
        }));
        assert_eq!(actual.stats.nodes[3].backend, ActualBackend::Metal);
        drop(actual);
        drop(expected);
        auto.clear_cache();
        assert_eq!(control.used_bytes(), 0);
    }
}

#[derive(Clone)]
struct SampledShade {
    width: usize,
    height: usize,
    cell_m: f64,
    values: Vec<f32>,
    valid: Vec<bool>,
}
impl SampledShade {
    // Independent physical pixel-centre bilinear sampler. Strict four-corner
    // validity never synthesizes pixels across a missing support region.
    fn sample(&self, east: f64, south: f64) -> Option<f32> {
        let x = east / self.cell_m - 0.5;
        let y = south / self.cell_m - 0.5;
        let col = x.floor() as i64;
        let row = y.floor() as i64;
        if col < 0 || row < 0 || col + 1 >= self.width as i64 || row + 1 >= self.height as i64 {
            return None;
        }
        let i = row as usize * self.width + col as usize;
        let indices = [i, i + 1, i + self.width, i + self.width + 1];
        if indices.iter().any(|&j| !self.valid[j]) {
            return None;
        }
        let u = x - col as f64;
        let v = y - row as f64;
        let [a, b, c, d] = indices.map(|j| f64::from(self.values[j]));
        Some(((a * (1.0 - u) + b * u) * (1.0 - v) + (c * (1.0 - u) + d * u) * v) as f32)
    }
    fn resample(&self, cell_m: f64) -> Self {
        let width = (self.width as f64 * self.cell_m / cell_m).ceil() as usize;
        let height = (self.height as f64 * self.cell_m / cell_m).ceil() as usize;
        let mut values = vec![0.0; width * height];
        let mut valid = vec![false; width * height];
        for row in 0..height {
            for col in 0..width {
                if let Some(value) =
                    self.sample((col as f64 + 0.5) * cell_m, (row as f64 + 0.5) * cell_m)
                {
                    values[row * width + col] = value;
                    valid[row * width + col] = true;
                }
            }
        }
        Self {
            width,
            height,
            cell_m,
            values,
            valid,
        }
    }
}
#[test]
fn fixed_map_scale_dpi_sampling_preserves_landform_emphasis_after_common_grid_resampling() {
    // The processing grid is a durable property independent of output DPI.
    // Exercise actual differently sampled output arrays, not just JSON equality.
    // This is a standalone algorithm/sampling test; map export is #315.
    let scale = 100_000.0;
    let mut surface = Surface::new(53, 47, 10.0, |x, y| {
        900.0 + 70.0 * (-(x / 95.0).powi(2)).exp() + 12.0 * (y / 61.0).cos()
    });
    let pipeline = cases().pop().unwrap().1;
    let rendered = run_cpu(&pipeline, &mut surface, scale);
    let source = SampledShade {
        width: 53,
        height: 47,
        cell_m: 10.0,
        values: values(&rendered).to_vec(),
        valid: rendered.valid.clone(),
    };
    let outputs = [150.0, 300.0, 600.0].map(|dpi| source.resample(scale * 0.0254 / dpi));
    assert!(outputs[0].width < outputs[1].width && outputs[1].width < outputs[2].width);
    let mut count = 0;
    let mut maximum = 0.0_f64;
    let mut squared = 0.0;
    for row in 0..source.height {
        for col in 0..source.width {
            let samples = outputs.each_ref().map(|image| {
                image.sample(
                    (col as f64 + 0.5) * source.cell_m,
                    (row as f64 + 0.5) * source.cell_m,
                )
            });
            if let [Some(a), Some(b), Some(c)] = samples {
                assert!(
                    source.valid[row * source.width + col],
                    "resampling bridged an invalid output region"
                );
                let lo = f64::from(a.min(b).min(c));
                let hi = f64::from(a.max(b).max(c));
                let error = hi - lo;
                maximum = maximum.max(error);
                squared += error * error;
                count += 1;
            }
        }
    }
    assert!(
        count > 1000,
        "insufficient common valid terrain support: {count}"
    );
    let rmse = (squared / count as f64).sqrt();
    // Predeclared sampling-only gates, distinct from the strict backend gate.
    // No DPI-dependent filter, sigma or scale weight is changed to meet them.
    assert!(
        maximum <= 0.01,
        "fixed-scale DPI max shade difference {maximum}"
    );
    assert!(rmse <= 0.003, "fixed-scale DPI shade RMSE {rmse}");
    eprintln!("generalization-dpi 150/300/600: valid={count} max={maximum:.9} rmse={rmse:.9}");
}
