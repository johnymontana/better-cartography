//! Multi-input execution must retain source/branch/output leases and reclaim all
//! of them on admission failure, cancellation, and cache eviction.
use carto_core::{Crs, terrain::*};
use carto_terrain::{executor::*, *};
struct Flat {
    grid: ProcessingGrid,
    reads: usize,
}
impl Flat {
    fn new() -> Self {
        Self {
            grid: ProcessingGrid {
                crs: Crs::Epsg { code: 2056 },
                origin: [0.0, 0.0],
                resolution_m: 10.0,
                width: 65,
                height: 67,
            },
            reads: 0,
        }
    }
    fn window(&self) -> GridWindow {
        GridWindow {
            x: 0,
            y: 0,
            width: 65,
            height: 67,
        }
    }
}
impl ElevationProvider for Flat {
    fn grid(&self) -> &ProcessingGrid {
        &self.grid
    }
    fn read(&mut self, w: GridWindow, c: &TerrainReadControl) -> Result<BudgetedTerrainTile> {
        c.check_cancelled()?;
        self.reads += 1;
        let n = w.checked_cells().unwrap();
        let memory = c.reserve_bytes(n as u64 * 6)?;
        BudgetedTerrainTile::new(
            TerrainTile {
                window: w,
                values: TerrainValues::Elevation(vec![10.0; n]),
                valid: vec![true; n],
                filled: vec![false; n],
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
fn graph(repeats: usize, impossible_zero_branch: bool) -> TerrainPipeline {
    let a = node(TerrainOperation::Classic {
        elevation: TerrainInput::OriginalElevation,
        algorithm: ClassicAlgorithm::HornLambertV1,
        azimuth_deg: 315.0,
        altitude_deg: 45.0,
        z_factor: 1.0,
    });
    let b = node(TerrainOperation::Multidirectional {
        elevation: TerrainInput::OriginalElevation,
        algorithm: MultidirectionalAlgorithm::MarkV1,
        altitude_deg: 30.0,
        z_factor: if impossible_zero_branch { 1e100 } else { 1.0 },
    });
    let combine = node(TerrainOperation::CombineShadeV1 {
        inputs: (0..repeats)
            .map(|i| WeightedShade {
                input: TerrainInput::Node {
                    id: if i % 2 == 0 { a.id } else { b.id },
                },
                weight: if impossible_zero_branch && i % 2 == 1 {
                    0.0
                } else {
                    1.0
                },
            })
            .collect(),
    });
    TerrainPipeline {
        version: PIPELINE_VERSION,
        output: TerrainInput::Node { id: combine.id },
        nodes: vec![a, b, combine],
    }
}
fn plan(p: &TerrainPipeline, f: &Flat) -> CompiledTerrainPlan {
    CompiledTerrainPlan::procedural(p, &f.grid, TerrainQuality::Final, "resource-fixture").unwrap()
}
fn required() -> Option<TerrainExecutor> {
    let e = TerrainExecutor::new(Backend::RequireMetal, 0);
    if e.metal_available() {
        Some(e)
    } else {
        assert!(std::env::var_os("CARTO_REQUIRE_GPU").is_none_or(|s| s != "1"));
        eprintln!("skipped shading resources: no Metal device");
        None
    }
}
#[test]
fn repeated_inputs_share_live_tiles_and_gpu_scratch_is_bounded() {
    let Some(mut engine) = required() else { return };
    let mut f = Flat::new();
    let p = plan(&graph(256, false), &f);
    let w = f.window();
    let c = TerrainReadControl::new(1024 * 1024).unwrap();
    let out = engine.execute_window(&p, &mut f, w, &c).unwrap();
    assert_eq!(out.stats.nodes.len(), 3);
    assert!(
        out.stats
            .nodes
            .iter()
            .all(|n| n.backend == ActualBackend::Metal)
    );
    assert!(c.peak_bytes() < 1024 * 1024);
    assert_eq!(c.used_bytes(), out.reserved_bytes());
    assert!(out.tile.valid.iter().filter(|v| **v).count() > 4000);
    drop(out);
    assert_eq!(c.used_bytes(), 0);
}
#[test]
fn inactive_zero_branch_never_schedules_and_disabled_output_bypasses_its_parameters() {
    let Some(mut engine) = required() else { return };
    let mut f = Flat::new();
    let mut graph = graph(2, true);
    let c = TerrainReadControl::new(1024 * 1024).unwrap();
    let w = f.window();
    let out = engine
        .execute_window(&plan(&graph, &f), &mut f, w, &c)
        .unwrap();
    assert_eq!(out.stats.nodes.len(), 2);
    drop(out);
    let bypass = TerrainInput::Node {
        id: graph.nodes[0].id,
    };
    graph.nodes[2].enabled = false;
    graph.nodes[2].bypass = Some(bypass);
    let out = engine
        .execute_window(&plan(&graph, &f), &mut f, w, &c)
        .unwrap();
    assert_eq!(out.stats.nodes.len(), 2);
    assert_eq!(out.stats.nodes[1].backend, ActualBackend::Bypass);
    drop(out);
    engine.clear_cache();
    assert_eq!(c.used_bytes(), 0);
}
#[test]
fn combine_budget_failure_and_cache_retry_release_every_lease() {
    let mut f = Flat::new();
    let p = plan(&graph(256, false), &f);
    let w = f.window();
    let c = TerrainReadControl::new(40000).unwrap();
    let mut e = TerrainExecutor::new(Backend::Cpu, 10000);
    assert!(matches!(
        e.execute_window(&p, &mut f, w, &c),
        Err(TerrainReadError::BudgetExceeded { .. })
    ));
    e.clear_cache();
    assert_eq!(c.used_bytes(), 0);
    let c = TerrainReadControl::new(200000).unwrap();
    let mut e = TerrainExecutor::new(Backend::Cpu, 100000);
    let a = e.execute_window(&p, &mut f, w, &c).unwrap();
    let value = a.tile.values.clone();
    drop(a);
    let b = e.execute_window(&p, &mut f, w, &c).unwrap();
    assert_eq!(b.tile.values, value);
    assert!(b.stats.cache_hits > 0);
    drop(b);
    e.clear_cache();
    assert_eq!(c.used_bytes(), 0);
}
#[test]
fn shading_gpu_errors_and_submitted_cancellation_never_publish_or_leak() {
    let Some(mut e) = required() else { return };
    let mut f = Flat::new();
    let p = plan(&graph(4, false), &f);
    let w = f.window();
    let c = TerrainReadControl::new(2 * 1024 * 1024).unwrap();
    e.inject_gpu_command_failure(true);
    assert!(e.execute_window(&p, &mut f, w, &c).is_err());
    assert_eq!(c.used_bytes(), 0);
    e.inject_gpu_command_failure(false);
    e.inject_gpu_cancellation_after_submit(true);
    assert!(matches!(
        e.execute_window(&p, &mut f, w, &c),
        Err(TerrainReadError::Cancelled)
    ));
    assert_eq!(c.used_bytes(), 0);
    let c = TerrainReadControl::new(2 * 1024 * 1024).unwrap();
    let mut auto = TerrainExecutor::new(Backend::Auto, 0);
    auto.inject_gpu_allocation_failure(true);
    let fallback = auto.execute_window(&p, &mut f, w, &c).unwrap();
    let cpu = TerrainExecutor::new(Backend::Cpu, 0)
        .execute_window(&p, &mut f, w, &c)
        .unwrap();
    assert_eq!(fallback.tile.values, cpu.tile.values);
    assert_eq!(fallback.tile.valid, cpu.tile.valid);
    assert!(
        fallback
            .stats
            .nodes
            .iter()
            .all(|n| n.backend == ActualBackend::Cpu && n.fallback.is_some())
    );
    drop(fallback);
    drop(cpu);
    assert_eq!(c.used_bytes(), 0);
}

#[test]
fn metal_warm_cache_pressure_retries_before_failure_or_cpu_fallback() {
    let Some(_) = required() else { return };
    for combined in [false, true] {
        for backend in [Backend::RequireMetal, Backend::Auto] {
            let mut source = Flat::new();
            source.grid.width = 129;
            let mut pipeline = graph(4, false);
            if !combined {
                pipeline.nodes.truncate(1);
                pipeline.output = TerrainInput::Node {
                    id: pipeline.nodes[0].id,
                };
            }
            let plan = plan(&pipeline, &source);
            let prior = GridWindow {
                x: 1,
                y: 1,
                width: 32,
                height: 32,
            };
            let requested = GridWindow { x: 65, ..prior };
            // Derive the real device's admitted native allocation cost, rather
            // than baking in a particular GPU's heap alignment. The extra 1 KiB
            // admits entry metadata, but not an unrelated cached scalar tile.
            let probe_control = TerrainReadControl::new(8 * 1024 * 1024).unwrap();
            let cold = TerrainExecutor::new(backend, 0)
                .execute_window(&plan, &mut source, requested, &probe_control)
                .unwrap();
            let expected = cold.tile.values.clone();
            let valid = cold.tile.valid.clone();
            let filled = cold.tile.filled.clone();
            let limit = probe_control.peak_bytes() + 1024;
            drop(cold);
            assert_eq!(probe_control.used_bytes(), 0);
            let control = TerrainReadControl::new(limit).unwrap();
            let mut warm = TerrainExecutor::new(backend, 128 * 1024);
            drop(
                warm.execute_window(&plan, &mut source, prior, &control)
                    .unwrap(),
            );
            assert!(control.used_bytes() > 1024, "prior result must be cached");
            let before = source.reads;
            let output = warm
                .execute_window(&plan, &mut source, requested, &control)
                .unwrap();
            assert_eq!(
                source.reads - before,
                2,
                "budget failure must evict and retry"
            );
            assert_eq!(output.tile.values, expected);
            assert_eq!(output.tile.valid, valid);
            assert_eq!(output.tile.filled, filled);
            assert!(
                output.stats.nodes.iter().all(|node| {
                    node.backend == ActualBackend::Metal && node.fallback.is_none()
                })
            );
            drop(output);
            // The retry does not repopulate optional entries that would
            // recreate the same pressure while downstream nodes execute.
            assert_eq!(control.used_bytes(), 0);
            warm.clear_cache();
            assert_eq!(control.used_bytes(), 0);
        }
    }
}

#[test]
fn genuinely_tight_metal_budget_stays_typed_and_auto_can_use_cpu() {
    let Some(mut required) = required() else {
        return;
    };
    let mut source = Flat::new();
    let plan = plan(&graph(4, false), &source);
    let window = source.window();
    // CPU tiles fit, but the six native buffers' minimum allocations do not.
    let control = TerrainReadControl::new(150_000).unwrap();
    assert!(matches!(
        required.execute_window(&plan, &mut source, window, &control),
        Err(TerrainReadError::BudgetExceeded { .. })
    ));
    assert_eq!(control.used_bytes(), 0);
    let mut auto = TerrainExecutor::new(Backend::Auto, 0);
    let result = auto
        .execute_window(&plan, &mut source, window, &control)
        .unwrap();
    assert!(result.stats.nodes.iter().all(|node| {
        node.backend == ActualBackend::Cpu
            && node
                .fallback
                .as_deref()
                .is_some_and(|text| text.contains("budget exceeded"))
    }));
    drop(result);
    assert_eq!(control.used_bytes(), 0);
}
