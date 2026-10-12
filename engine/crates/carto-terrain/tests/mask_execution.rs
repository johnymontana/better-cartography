use carto_core::{Crs, LayerId, terrain::*};
use carto_terrain::{executor::*, masks::VectorMaskProvider, *};
use std::collections::BTreeMap;
fn grid() -> ProcessingGrid {
    ProcessingGrid {
        crs: Crs::Epsg { code: 2056 },
        origin: [2600000., 1200000.],
        resolution_m: 2.,
        width: 67,
        height: 65,
    }
}
fn whole() -> GridWindow {
    GridWindow {
        x: 0,
        y: 0,
        width: 67,
        height: 65,
    }
}
fn id(n: u128) -> TerrainNodeId {
    TerrainNodeId(format!("{n:032x}").parse().unwrap())
}
fn input(n: u128) -> TerrainInput {
    TerrainInput::Node { id: id(n) }
}
fn node(n: u128, operation: TerrainOperation) -> TerrainNode {
    TerrainNode {
        id: id(n),
        enabled: true,
        bypass: None,
        operation,
    }
}
struct Dem {
    g: ProcessingGrid,
    calls: usize,
}
impl Dem {
    fn new() -> Self {
        Self {
            g: grid(),
            calls: 0,
        }
    }
}
impl ElevationProvider for Dem {
    fn grid(&self) -> &ProcessingGrid {
        &self.g
    }
    fn read(&mut self, w: GridWindow, c: &TerrainReadControl) -> Result<BudgetedTerrainTile> {
        self.calls += 1;
        c.check_cancelled()?;
        let n = w.checked_cells().unwrap();
        let lease = c.reserve_bytes(n as u64 * 6)?;
        let v = (0..n)
            .map(|i| {
                let x = w.x + (i % w.width as usize) as i64;
                let y = w.y + (i / w.width as usize) as i64;
                (x * x + 2 * y) as f32
            })
            .collect();
        BudgetedTerrainTile::new(
            TerrainTile {
                window: w,
                values: TerrainValues::Elevation(v),
                valid: vec![true; n],
                filled: vec![false; n],
            },
            lease,
        )
    }
}
struct Polygons {
    rev: [u8; 2],
    calls: [usize; 2],
}
impl Polygons {
    fn new() -> Self {
        Self {
            rev: [1, 1],
            calls: [0, 0],
        }
    }
}
impl VectorMaskProvider for Polygons {
    fn validate_grid(&self, g: &ProcessingGrid) -> Result<()> {
        assert_eq!(*g, grid());
        Ok(())
    }
    fn revision(&self, layer: LayerId, _: Option<&str>) -> Option<[u8; 32]> {
        let i = layer.0.as_u128() as usize - 1;
        self.rev.get(i).map(|v| [*v; 32])
    }
    fn read(
        &mut self,
        layer: LayerId,
        _: Option<&str>,
        w: GridWindow,
        c: &TerrainReadControl,
    ) -> Result<BudgetedTerrainTile> {
        c.check_cancelled()?;
        let slot = layer.0.as_u128() as usize - 1;
        self.calls[slot] += 1;
        let n = w.checked_cells().unwrap();
        let lease = c.reserve_bytes(n as u64 * 6)?;
        let values = (0..n)
            .map(|i| {
                let x = w.x + (i % w.width as usize) as i64;
                let y = w.y + (i / w.width as usize) as i64;
                if slot == 0 {
                    if x > 10 + self.rev[0] as i64 && x < 40 {
                        0.75
                    } else {
                        0.
                    }
                } else if y > 25 {
                    0.5
                } else {
                    0.
                }
            })
            .collect();
        BudgetedTerrainTile::new(
            TerrainTile {
                window: w,
                values: TerrainValues::Mask(values),
                valid: vec![true; n],
                filled: vec![false; n],
            },
            lease,
        )
    }
}
fn pipeline() -> TerrainPipeline {
    TerrainPipeline {
        version: PIPELINE_VERSION,
        nodes: vec![
            node(
                1,
                TerrainOperation::Classic {
                    elevation: TerrainInput::OriginalElevation,
                    algorithm: ClassicAlgorithm::HornLambertV1,
                    azimuth_deg: 315.,
                    altitude_deg: 45.,
                    z_factor: 1.,
                },
            ),
            node(
                2,
                TerrainOperation::VectorMaskV1 {
                    layer: LayerId("00000000-0000-0000-0000-000000000001".parse().unwrap()),
                    filter: None,
                },
            ),
            node(
                3,
                TerrainOperation::VectorMaskV1 {
                    layer: LayerId("00000000-0000-0000-0000-000000000002".parse().unwrap()),
                    filter: None,
                },
            ),
            node(
                4,
                TerrainOperation::CombineMaskV1 {
                    left: input(2),
                    right: input(3),
                    mode: TerrainMaskCombine::Union,
                },
            ),
            node(
                5,
                TerrainOperation::FlattenShadeV1 {
                    shade: input(1),
                    mask: input(4),
                },
            ),
            node(6, TerrainOperation::ShadeToColorV1 { shade: input(5) }),
        ],
        output: input(6),
    }
}
fn plan(p: &TerrainPipeline, revision: &str) -> CompiledTerrainPlan {
    CompiledTerrainPlan::procedural(p, &grid(), TerrainQuality::Final, revision).unwrap()
}
fn backends(result: &TerrainExecution) -> BTreeMap<String, ActualBackend> {
    result
        .stats
        .nodes
        .iter()
        .map(|n| (n.node.clone(), n.backend))
        .collect()
}
#[test]
fn vector_edits_recompute_only_transitive_dependents_and_undo_reuses_prior_values() {
    let c = TerrainReadControl::new(32 * 1024 * 1024).unwrap();
    let mut dem = Dem::new();
    let mut masks = Polygons::new();
    let mut e = TerrainExecutor::new(Backend::Cpu, 16 * 1024 * 1024);
    let p = plan(&pipeline(), "dem-1");
    let first = e
        .execute_window_with_masks(&p, &mut dem, &mut masks, whole(), &c)
        .unwrap();
    let expected = first.tile.values.clone();
    drop(first);
    let warm = e
        .execute_window_with_masks(&p, &mut dem, &mut masks, whole(), &c)
        .unwrap();
    assert_eq!(warm.stats.cache_hits, 6);
    drop(warm);
    assert_eq!(masks.calls, [1, 1]);
    masks.rev[0] = 2;
    let changed = e
        .execute_window_with_masks(&p, &mut dem, &mut masks, whole(), &c)
        .unwrap();
    let b = backends(&changed);
    for n in [1, 3] {
        assert_eq!(b[&id(n).0.to_string()], ActualBackend::Cache);
    }
    for n in [2, 4, 5, 6] {
        assert_eq!(b[&id(n).0.to_string()], ActualBackend::Cpu);
    }
    assert_ne!(changed.tile.values, expected);
    drop(changed);
    assert_eq!(masks.calls, [2, 1]);
    masks.rev[0] = 1;
    let undo = e
        .execute_window_with_masks(&p, &mut dem, &mut masks, whole(), &c)
        .unwrap();
    assert_eq!(undo.stats.cache_hits, 6);
    assert_eq!(undo.tile.values, expected);
    drop(undo);
    let mut edited = pipeline();
    edited.nodes.reverse();
    let same = e
        .execute_window_with_masks(&plan(&edited, "dem-1"), &mut dem, &mut masks, whole(), &c)
        .unwrap();
    assert_eq!(same.stats.cache_hits, 6);
    drop(same);
    let changed_dem = e
        .execute_window_with_masks(&plan(&edited, "dem-2"), &mut dem, &mut masks, whole(), &c)
        .unwrap();
    let b = backends(&changed_dem);
    for n in [2, 3, 4] {
        assert_eq!(b[&id(n).0.to_string()], ActualBackend::Cache);
    }
    for n in [1, 5, 6] {
        assert_eq!(b[&id(n).0.to_string()], ActualBackend::Cpu);
    }
    drop(changed_dem);
    e.clear_cache();
    assert_eq!(c.used_bytes(), 0);
}
fn require_device(executor: &TerrainExecutor) -> bool {
    if executor.metal_available() {
        true
    } else {
        assert!(
            std::env::var_os("CARTO_REQUIRE_GPU").is_none_or(|v| v != "1"),
            "Metal required"
        );
        eprintln!("skipped mask Metal test: no device");
        false
    }
}

#[test]
fn tone_precision_cone_changes_numeric_producers_without_discarding_vector_masks() {
    let mut auto = TerrainExecutor::new(Backend::Auto, 16 * 1024 * 1024);
    if !require_device(&auto) {
        return;
    }
    let mut p = pipeline();
    p.nodes.push(node(
        7,
        TerrainOperation::LevelsV1 {
            shade: input(1),
            input_range: [0., 1.],
            gamma: 1.,
            output_range: [0., 1.],
        },
    ));
    p.nodes[4].operation = TerrainOperation::FlattenShadeV1 {
        shade: input(7),
        mask: input(4),
    };
    let c = TerrainReadControl::new(32 * 1024 * 1024).unwrap();
    let mut dem = Dem::new();
    let mut masks = Polygons::new();
    let initial = auto
        .execute_window_with_masks(&plan(&p, "dem-1"), &mut dem, &mut masks, whole(), &c)
        .unwrap();
    assert_eq!(
        backends(&initial)[&id(1).0.to_string()],
        ActualBackend::Metal
    );
    let initial_values = initial.tile.values.clone();
    drop(initial);

    let TerrainOperation::LevelsV1 { gamma, .. } = &mut p.nodes[6].operation else {
        panic!()
    };
    *gamma = 10.;
    let sensitive = plan(&p, "dem-1");
    let expected = TerrainExecutor::new(Backend::Cpu, 0)
        .execute_window_with_masks(&sensitive, &mut dem, &mut masks, whole(), &c)
        .unwrap();
    let reads_before = masks.calls;
    let actual = auto
        .execute_window_with_masks(&sensitive, &mut dem, &mut masks, whole(), &c)
        .unwrap();
    let b = backends(&actual);
    assert_eq!(b[&id(1).0.to_string()], ActualBackend::Cpu);
    for n in [2, 3, 4] {
        assert_eq!(b[&id(n).0.to_string()], ActualBackend::Cache);
    }
    assert_eq!(b[&id(7).0.to_string()], ActualBackend::Metal);
    assert_eq!(masks.calls, reads_before);
    assert_eq!(actual.tile.valid, expected.tile.valid);
    assert_eq!(actual.tile.filled, expected.tile.filled);
    let (TerrainValues::Color(a), TerrainValues::Color(e)) =
        (&actual.tile.values, &expected.tile.values)
    else {
        panic!()
    };
    for (a, e) in a.iter().zip(e) {
        for (a, e) in a.iter().zip(e) {
            assert!((a - e).abs() <= 1e-4);
        }
    }
    drop(actual);
    drop(expected);

    let TerrainOperation::LevelsV1 { gamma, .. } = &mut p.nodes[6].operation else {
        panic!()
    };
    *gamma = 1.;
    let restored = auto
        .execute_window_with_masks(&plan(&p, "dem-1"), &mut dem, &mut masks, whole(), &c)
        .unwrap();
    assert_eq!(restored.stats.cache_hits, 7);
    assert_eq!(restored.tile.values, initial_values);
    drop(restored);
    auto.clear_cache();
    assert_eq!(c.used_bytes(), 0);
}

#[test]
fn feathered_vector_mask_is_partition_stable_and_actual_metal_matches_cpu() {
    let mut p = pipeline();
    p.nodes.push(node(
        7,
        TerrainOperation::FeatherMaskV1 {
            mask: input(4),
            sigma_m: 3.,
        },
    ));
    p.output = input(7);
    let p = plan(&p, "dem-1");
    let c = TerrainReadControl::new(32 * 1024 * 1024).unwrap();
    let mut dem = Dem::new();
    let mut masks = Polygons::new();
    let reference = TerrainExecutor::new(Backend::Cpu, 0)
        .execute_window_with_masks(&p, &mut dem, &mut masks, whole(), &c)
        .unwrap();
    assert_eq!(dem.calls, 0, "pure mask must not load DEM");
    let TerrainValues::Mask(expected) = &reference.tile.values else {
        panic!()
    };
    let mut gpu = TerrainExecutor::new(Backend::RequireMetal, 4 * 1024 * 1024);
    if !require_device(&gpu) {
        return;
    }
    for size in [7, 31, 127] {
        let mut windows = vec![];
        for y in (0..65).step_by(size) {
            for x in (0..67).step_by(size) {
                windows.push(GridWindow {
                    x: x as i64,
                    y: y as i64,
                    width: (67 - x).min(size) as u32,
                    height: (65 - y).min(size) as u32,
                });
            }
        }
        windows.reverse();
        for w in windows {
            let cpu = TerrainExecutor::new(Backend::Cpu, 0)
                .execute_window_with_masks(&p, &mut dem, &mut masks, w, &c)
                .unwrap();
            let actual = gpu
                .execute_window_with_masks(&p, &mut dem, &mut masks, w, &c)
                .unwrap();
            assert!(
                actual
                    .stats
                    .nodes
                    .iter()
                    .any(|n| n.backend == ActualBackend::Metal)
            );
            let TerrainValues::Mask(cv) = &cpu.tile.values else {
                panic!()
            };
            let TerrainValues::Mask(gv) = &actual.tile.values else {
                panic!()
            };
            for i in 0..cv.len() {
                let j = (w.y as usize + i / w.width as usize) * 67
                    + w.x as usize
                    + i % w.width as usize;
                assert_eq!(cpu.tile.valid[i], reference.tile.valid[j]);
                assert_eq!(actual.tile.valid[i], reference.tile.valid[j]);
                assert_eq!(actual.tile.filled[i], reference.tile.filled[j]);
                if cpu.tile.valid[i] {
                    assert_eq!(cv[i].to_bits(), expected[j].to_bits());
                    assert!(
                        (gv[i] - expected[j]).abs() < 1e-5,
                        "{i}: {} {}",
                        gv[i],
                        expected[j]
                    );
                }
            }
        }
    }
}
#[test]
fn hard_physical_masks_use_canonical_cpu_cone_and_require_metal_refuses_before_reads() {
    let p = TerrainPipeline {
        version: PIPELINE_VERSION,
        nodes: vec![
            node(
                1,
                TerrainOperation::SlopeDegreesV1 {
                    elevation: TerrainInput::OriginalElevation,
                },
            ),
            node(
                2,
                TerrainOperation::SlopeMaskV1 {
                    slope: input(1),
                    range_deg: [30., 60.],
                },
            ),
        ],
        output: input(2),
    };
    let p = plan(&p, "dem-1");
    assert!(p.requires_canonical_cpu_preparation());
    let c = TerrainReadControl::new(16 * 1024 * 1024).unwrap();
    let mut dem = Dem::new();
    let err = TerrainExecutor::new(Backend::RequireMetal, 0)
        .execute_window(&p, &mut dem, whole(), &c)
        .err()
        .unwrap();
    assert!(err.to_string().contains("canonical CPU"));
    assert_eq!(dem.calls, 0);
    let cpu = TerrainExecutor::new(Backend::Cpu, 0)
        .execute_window(&p, &mut dem, whole(), &c)
        .unwrap();
    let mut auto = TerrainExecutor::new(Backend::Auto, 0);
    if !require_device(&auto) {
        return;
    }
    let actual = auto.execute_window(&p, &mut dem, whole(), &c).unwrap();
    assert_eq!(actual.tile.values, cpu.tile.values);
    assert_eq!(actual.tile.valid, cpu.tile.valid);
    assert_eq!(actual.stats.nodes[0].backend, ActualBackend::Cpu);
    assert!(
        actual.stats.nodes[0]
            .fallback
            .as_ref()
            .unwrap()
            .contains("canonical CPU")
    );
    assert_eq!(actual.stats.nodes[1].backend, ActualBackend::Metal);
}
#[test]
fn mask_worker_acquisition_is_cancelable_and_deliveries_obey_generation_boundary() {
    use carto_terrain::executor::scheduler::*;
    use std::sync::{Arc, mpsc};
    use std::time::Duration;
    let p = TerrainPipeline {
        version: PIPELINE_VERSION,
        nodes: vec![node(
            1,
            TerrainOperation::VectorMaskV1 {
                layer: LayerId("00000000-0000-0000-0000-000000000001".parse().unwrap()),
                filter: None,
            },
        )],
        output: input(1),
    };
    let p = Arc::new(plan(&p, "dem-1"));
    let scheduler = TerrainScheduler::new(
        Backend::Cpu,
        16 * 1024 * 1024,
        1024 * 1024 * 1024,
        4,
        1024 * 1024,
    )
    .unwrap();
    let source: ProviderFactory = Arc::new(|_| Ok(Box::new(Dem::new())));
    let (entered, started) = mpsc::sync_channel(1);
    let blocked: MaskProviderFactory = Arc::new(move |control| {
        let _lease = control.reserve_bytes(1024)?;
        entered.send(()).unwrap();
        loop {
            control.check_cancelled()?;
            std::thread::sleep(Duration::from_millis(2));
        }
    });
    let first = scheduler
        .submit_preview_with_masks(
            PreviewChannel(1),
            1,
            p.clone(),
            source.clone(),
            blocked,
            whole(),
        )
        .unwrap();
    started.recv_timeout(Duration::from_secs(5)).unwrap();
    first.cancel();
    assert!(matches!(first.wait(), Err(TerrainReadError::Cancelled)));
    let ready: MaskProviderFactory = Arc::new(|_| Ok(Box::new(Polygons::new())));
    let old = scheduler
        .submit_preview_with_masks(
            PreviewChannel(1),
            2,
            p.clone(),
            source.clone(),
            ready.clone(),
            whole(),
        )
        .unwrap()
        .wait()
        .unwrap();
    let latest = scheduler
        .submit_preview_with_masks(PreviewChannel(1), 3, p, source, ready, whole())
        .unwrap()
        .wait()
        .unwrap();
    assert!(matches!(
        old.publish(|_| panic!("stale mask published")),
        Err(TerrainReadError::Cancelled)
    ));
    latest
        .publish(|result| assert!(matches!(result.tile.values, TerrainValues::Mask(_))))
        .unwrap();
}
