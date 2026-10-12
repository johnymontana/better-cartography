//! CPU graph integration: accumulated support, fixed stored quality schedules,
//! selective identities, cancellation and valid/filled bitwise partition parity.
use carto_core::{Crs, terrain::*};
use carto_terrain::{
    BudgetedTerrainTile, ElevationProvider, TerrainReadControl, TerrainReadError,
    executor::{ActualBackend, Backend, CompiledTerrainPlan, TerrainExecutor},
};

struct Surface {
    grid: ProcessingGrid,
    reads: usize,
}
impl Surface {
    fn new() -> Self {
        Self {
            grid: ProcessingGrid {
                crs: Crs::Epsg { code: 2056 },
                origin: [2_600_000.0, 1_200_000.0],
                resolution_m: 1.0,
                width: 259,
                height: 67,
            },
            reads: 0,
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
        self.reads += 1;
        let n = w.checked_cells().unwrap();
        let memory = c.reserve_bytes(n as u64 * 6)?;
        let mut values = Vec::with_capacity(n);
        let mut valid = Vec::with_capacity(n);
        let mut filled = Vec::with_capacity(n);
        for y in w.y..w.y + i64::from(w.height) {
            for x in w.x..w.x + i64::from(w.width) {
                values.push(((x % 17) * (x % 17) + 3 * (y % 11)) as f32 - 40.0);
                valid.push(!(x == 32 && y == 31));
                filled.push(x == 127 && y == 33);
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
fn id(i: u32) -> TerrainNodeId {
    TerrainNodeId(format!("00000000-0000-0000-0000-{i:012x}").parse().unwrap())
}
fn node(i: u32) -> TerrainInput {
    TerrainInput::Node { id: id(i) }
}
fn graph() -> TerrainPipeline {
    TerrainPipeline {
        version: 1,
        nodes: vec![
            TerrainNode {
                id: id(1),
                enabled: true,
                bypass: None,
                operation: TerrainOperation::LocalCurvatureLightV1 {
                    elevation: TerrainInput::OriginalElevation,
                    radius_m: 2.0,
                    curvature_scale_per_m: 0.1,
                    azimuth_deg: 315.0,
                    altitude_deg: 45.0,
                    z_factor: 1.0,
                    max_turn_deg: 30.0,
                    strength: 1.0,
                },
            },
            TerrainNode {
                id: id(2),
                enabled: true,
                bypass: None,
                operation: TerrainOperation::HorizonSkyViewV1 {
                    elevation: TerrainInput::OriginalElevation,
                    radius_m: 4.0,
                    preview: TerrainHorizonSamplingV1 {
                        directions: 8,
                        sample_spacing_m: 4.0,
                    },
                    final_sampling: TerrainHorizonSamplingV1 {
                        directions: 16,
                        sample_spacing_m: 2.0,
                    },
                },
            },
            TerrainNode {
                id: id(3),
                enabled: true,
                bypass: None,
                operation: TerrainOperation::CombineShadeV1 {
                    inputs: vec![
                        WeightedShade {
                            input: node(1),
                            weight: 0.5,
                        },
                        WeightedShade {
                            input: node(2),
                            weight: 0.5,
                        },
                    ],
                },
            },
        ],
        output: node(3),
    }
}
fn plan(graph: &TerrainPipeline, source: &Surface, quality: TerrainQuality) -> CompiledTerrainPlan {
    CompiledTerrainPlan::procedural(graph, &source.grid, quality, "illumination-fixture-v1")
        .unwrap()
}
fn compare(full: &TerrainTile, part: &TerrainTile) {
    let (TerrainValues::ScalarShade(a), TerrainValues::ScalarShade(b)) =
        (&full.values, &part.values)
    else {
        panic!()
    };
    for y in 0..part.window.height {
        for x in 0..part.window.width {
            let i = ((part.window.y - full.window.y + i64::from(y)) * i64::from(full.window.width)
                + part.window.x
                - full.window.x
                + i64::from(x)) as usize;
            let j = (y * part.window.width + x) as usize;
            assert_eq!(full.valid[i], part.valid[j]);
            assert_eq!(full.filled[i], part.filled[j]);
            assert_eq!(a[i].to_bits(), b[j].to_bits());
        }
    }
}
#[test]
fn stored_quality_pipeline_roundtrip_and_full_reverse_partitions_match_bits() {
    let mut source = Surface::new();
    let g = graph();
    let json = serde_json::to_string(&g).unwrap();
    let decoded: TerrainPipeline = serde_json::from_str(&json).unwrap();
    assert_eq!(g, decoded);
    decoded.validate().unwrap();
    let c = TerrainReadControl::new(32 * 1024 * 1024).unwrap();
    let whole = source.whole();
    for quality in [TerrainQuality::Preview, TerrainQuality::Final] {
        let plan = plan(&decoded, &source, quality);
        let mut executor = TerrainExecutor::new(Backend::Cpu, 0);
        let full = executor
            .execute_window(&plan, &mut source, whole, &c)
            .unwrap();
        assert!(full.tile.valid.iter().filter(|&&v| v).count() > 10_000);
        assert!(full.tile.filled.iter().any(|&v| v));
        for size in [31u32, 64, 127, 256] {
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
            for window in windows.into_iter().rev() {
                let tile = executor
                    .execute_window(&plan, &mut source, window, &c)
                    .unwrap();
                compare(&full.tile, &tile.tile);
            }
        }
    }
    assert_eq!(c.used_bytes(), 0);
}
#[test]
fn quality_and_inactive_schedule_edits_invalidate_only_the_numeric_branch() {
    let mut source = Surface::new();
    let mut g = graph();
    let c = TerrainReadControl::new(32 * 1024 * 1024).unwrap();
    let mut executor = TerrainExecutor::new(Backend::Cpu, 8 * 1024 * 1024);
    let whole = source.whole();
    let preview = plan(&g, &source, TerrainQuality::Preview);
    let final_plan = plan(&g, &source, TerrainQuality::Final);
    assert_ne!(preview.identity(), final_plan.identity());
    let first = executor
        .execute_window(&preview, &mut source, whole, &c)
        .unwrap();
    drop(first);
    let final_result = executor
        .execute_window(&final_plan, &mut source, whole, &c)
        .unwrap();
    assert_eq!(final_result.stats.nodes[0].backend, ActualBackend::Cache);
    assert_eq!(final_result.stats.nodes[1].backend, ActualBackend::Cpu);
    assert_eq!(final_result.stats.nodes[2].backend, ActualBackend::Cpu);
    drop(final_result);
    // An inactive Preview edit changes durable identity, not Final's numbers.
    let TerrainOperation::HorizonSkyViewV1 {
        preview: settings, ..
    } = &mut g.nodes[1].operation
    else {
        panic!()
    };
    settings.sample_spacing_m = 8.0;
    let edited = plan(&g, &source, TerrainQuality::Final);
    assert_ne!(edited.identity(), final_plan.identity());
    let result = executor
        .execute_window(&edited, &mut source, whole, &c)
        .unwrap();
    assert!(
        result
            .stats
            .nodes
            .iter()
            .all(|n| n.backend == ActualBackend::Cache)
    );
    drop(result);
    let restored = executor
        .execute_window(&preview, &mut source, whole, &c)
        .unwrap();
    assert!(
        restored
            .stats
            .nodes
            .iter()
            .all(|n| n.backend == ActualBackend::Cache)
    );
    drop(restored);
    drop(executor);
    assert_eq!(c.used_bytes(), 0);
}
#[test]
fn disabled_elevation_bypass_and_invalid_support_are_resolved_before_reads() {
    let mut source = Surface::new();
    let mut g = graph();
    g.nodes.insert(
        0,
        TerrainNode {
            id: id(4),
            enabled: true,
            bypass: None,
            operation: TerrainOperation::GaussianV1 {
                elevation: TerrainInput::OriginalElevation,
                sigma_m: 1.0,
                truncate_sigma: 1.0,
            },
        },
    );
    let TerrainOperation::HorizonSkyViewV1 { elevation, .. } = &mut g.nodes[2].operation else {
        panic!()
    };
    *elevation = node(4);
    // A disabled identity bypass must not canonicalize or schedule its unused
    // generalization kernel, even though that operation is executable.
    g.nodes[0].enabled = false;
    g.nodes[0].bypass = Some(TerrainInput::OriginalElevation);
    let p = plan(&g, &source, TerrainQuality::Final);
    assert!(!p.requires_canonical_cpu_preparation());
    let TerrainOperation::LocalCurvatureLightV1 { radius_m, .. } = &mut g.nodes[1].operation else {
        panic!()
    };
    *radius_m = 65.0;
    assert!(CompiledTerrainPlan::procedural(&g, &source.grid, TerrainQuality::Final, "x").is_err());
    assert_eq!(source.reads, 0);
    let c = TerrainReadControl::new(32 * 1024 * 1024).unwrap();
    c.cancel();
    let p = plan(&graph(), &source, TerrainQuality::Final);
    let mut engine = TerrainExecutor::new(Backend::Cpu, 0);
    let whole = source.whole();
    assert_eq!(
        engine
            .execute_window(&p, &mut source, whole, &c)
            .err()
            .unwrap(),
        TerrainReadError::Cancelled
    );
    assert_eq!(source.reads, 0);
}

#[test]
fn resolved_scale_and_horizon_quality_reuse_only_unchanged_numeric_branches() {
    let mut source = Surface::new();
    let mut graph = graph();
    graph.nodes[2].operation = TerrainOperation::ScaleBlendShadeV1 {
        fine: node(1),
        coarse: node(2),
        scale_anchors: [25_000., 400_000.],
    };
    let compile = |quality, scale| {
        CompiledTerrainPlan::procedural_with_scale(
            &graph,
            &source.grid,
            quality,
            "illumination-fixture-v1",
            scale,
        )
        .unwrap()
    };
    // Doubling scale across four octaves gives literal weights 1/4 and 1/2.
    let first = compile(TerrainQuality::Preview, 50_000.);
    let scaled = compile(TerrainQuality::Preview, 100_000.);
    let final_plan = compile(TerrainQuality::Final, 100_000.);
    assert_ne!(first.identity(), scaled.identity());
    assert_ne!(scaled.identity(), final_plan.identity());
    let control = TerrainReadControl::new(32 * 1024 * 1024).unwrap();
    let mut warm = TerrainExecutor::new(Backend::Cpu, 8 * 1024 * 1024);
    let window = source.whole();
    let initial = warm
        .execute_window(&first, &mut source, window, &control)
        .unwrap();
    drop(initial);
    for (plan, quality, expected_backends) in [
        (
            &scaled,
            TerrainQuality::Preview,
            [
                ActualBackend::Cache,
                ActualBackend::Cache,
                ActualBackend::Cpu,
            ],
        ),
        (
            &final_plan,
            TerrainQuality::Final,
            [ActualBackend::Cache, ActualBackend::Cpu, ActualBackend::Cpu],
        ),
    ] {
        let actual = warm
            .execute_window(plan, &mut source, window, &control)
            .unwrap();
        assert_eq!(
            actual
                .stats
                .nodes
                .iter()
                .map(|n| n.backend)
                .collect::<Vec<_>>(),
            expected_backends
        );
        let mut branches = Vec::new();
        for output in [node(1), node(2)] {
            let mut branch = graph.clone();
            branch.nodes.truncate(2);
            branch.output = output;
            let branch_plan = CompiledTerrainPlan::procedural(
                &branch,
                &source.grid,
                quality,
                "illumination-fixture-v1",
            )
            .unwrap();
            branches.push(
                TerrainExecutor::new(Backend::Cpu, 0)
                    .execute_window(&branch_plan, &mut source, window, &control)
                    .unwrap(),
            );
        }
        let TerrainValues::ScalarShade(a) = &branches[0].tile.values else {
            panic!()
        };
        let TerrainValues::ScalarShade(b) = &branches[1].tile.values else {
            panic!()
        };
        let TerrainValues::ScalarShade(values) = &actual.tile.values else {
            panic!()
        };
        for (i, value) in values.iter().enumerate() {
            let valid = branches[0].tile.valid[i] && branches[1].tile.valid[i];
            assert_eq!(actual.tile.valid[i], valid);
            if valid {
                let literal = ((f64::from(a[i]) + f64::from(b[i])) * 0.5) as f32;
                assert_eq!(value.to_bits(), literal.to_bits());
                assert_eq!(
                    actual.tile.filled[i],
                    branches[0].tile.filled[i] || branches[1].tile.filled[i]
                );
            }
        }
    }
    let restored = warm
        .execute_window(&first, &mut source, window, &control)
        .unwrap();
    assert!(
        restored
            .stats
            .nodes
            .iter()
            .all(|n| n.backend == ActualBackend::Cache)
    );
    drop(restored);
    drop(warm);
    assert_eq!(control.used_bytes(), 0);
}
