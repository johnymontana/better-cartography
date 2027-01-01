use carto_core::{Crs, terrain::*};
use carto_terrain::{
    executor::{benchmark::classic_pipeline, scheduler::*, *},
    *,
};
use std::sync::{Arc, Mutex, mpsc};
fn grid(w: u64, h: u64) -> ProcessingGrid {
    ProcessingGrid {
        crs: Crs::Epsg { code: 2056 },
        origin: [2600000.0, 1200000.0],
        resolution_m: 7.0,
        width: w,
        height: h,
    }
}
struct Fixture {
    grid: ProcessingGrid,
    data: Arc<Vec<f32>>,
    calls: Arc<Mutex<Vec<GridWindow>>>,
}
impl Fixture {
    fn new(w: u64, h: u64) -> Self {
        let data = (0..w * h)
            .map(|i| {
                let (x, y) = ((i % w) as f64, (i / w) as f64);
                if i == w * 7 + 8 {
                    f32::NAN
                } else {
                    (x * 0.7 - y * 0.3 + (x * 0.12).sin() * 10.0 - 50.0) as f32
                }
            })
            .collect();
        Self {
            grid: grid(w, h),
            data: Arc::new(data),
            calls: Arc::new(Mutex::new(Vec::new())),
        }
    }
}
impl ElevationProvider for Fixture {
    fn grid(&self) -> &ProcessingGrid {
        &self.grid
    }
    fn read(&mut self, w: GridWindow, c: &TerrainReadControl) -> Result<BudgetedTerrainTile> {
        c.check_cancelled()?;
        self.calls.lock().unwrap().push(w);
        let n = w.checked_cells().unwrap();
        let memory = c.reserve_bytes(n as u64 * 6)?;
        let mut data = vec![0.0; n];
        let mut valid = vec![false; n];
        let mut filled = vec![false; n];
        for y in 0..w.height {
            for x in 0..w.width {
                let gx = w.x + x as i64;
                let gy = w.y + y as i64;
                assert!(
                    gx >= 0
                        && gy >= 0
                        && (gx as u64) < self.grid.width
                        && (gy as u64) < self.grid.height
                );
                let i = (y * w.width + x) as usize;
                let j = gy as usize * self.grid.width as usize + gx as usize;
                data[i] = self.data[j];
                valid[i] = data[i].is_finite();
                filled[i] = valid[i] && j.is_multiple_of(97);
            }
        }
        BudgetedTerrainTile::new(
            TerrainTile {
                window: w,
                values: TerrainValues::Elevation(data),
                valid,
                filled,
            },
            memory,
        )
    }
}
fn plan(g: &ProcessingGrid, color: bool) -> CompiledTerrainPlan {
    CompiledTerrainPlan::procedural(
        &classic_pipeline(HillshadeParams::default(), color),
        g,
        TerrainQuality::Final,
        "fixture-r1",
    )
    .unwrap()
}
fn whole(g: &ProcessingGrid) -> GridWindow {
    GridWindow {
        x: 0,
        y: 0,
        width: g.width as u32,
        height: g.height as u32,
    }
}
fn scalar(t: &TerrainTile) -> Vec<f32> {
    match &t.values {
        TerrainValues::ScalarShade(v) => v.clone(),
        TerrainValues::Color(v) => v.iter().map(|v| v[0]).collect(),
        _ => panic!(),
    }
}
#[test]
fn legacy_reference_full_tiled_reverse_cache_and_edges_agree() {
    let mut source = Fixture::new(129, 131);
    let p = plan(&source.grid, false);
    let control = TerrainReadControl::new(32 * 1024 * 1024).unwrap();
    let reference = hillshade(
        &Grid::new(129, 131, 7.0, source.data.as_ref().clone()),
        HillshadeParams::default(),
    );
    for size in [1, 7, 64, 127, 256, 513] {
        let mut engine = TerrainExecutor::new(Backend::Cpu, 128 * 1024);
        let mut windows = Vec::new();
        for y in (0..131).step_by(size) {
            for x in (0..129).step_by(size) {
                windows.push(GridWindow {
                    x: x as i64,
                    y: y as i64,
                    width: (129 - x).min(size) as u32,
                    height: (131 - y).min(size) as u32,
                });
            }
        }
        for reverse in [false, true] {
            if reverse {
                windows.reverse();
            }
            for &w in &windows {
                let result = engine.execute_window(&p, &mut source, w, &control).unwrap();
                let values = scalar(&result.tile);
                for y in 0..w.height {
                    for x in 0..w.width {
                        let local = (y * w.width + x) as usize;
                        let index = (w.y + y as i64) as usize * 129 + (w.x + x as i64) as usize;
                        assert_eq!(result.tile.valid[local], reference[index].is_finite());
                        if result.tile.valid[local] {
                            assert_eq!(
                                values[local].to_bits(),
                                reference[index].to_bits(),
                                "size {size}, {index}"
                            );
                        }
                    }
                }
            }
        }
    }
    assert_eq!(control.used_bytes(), 0);
}
#[test]
fn actual_metal_matches_cpu_masks_and_values_and_fallback_is_explicit() {
    let mut source = Fixture::new(129, 131);
    let p = plan(&source.grid, true);
    let control = TerrainReadControl::new(32 * 1024 * 1024).unwrap();
    let w = whole(&source.grid);
    let mut gpu = TerrainExecutor::new(Backend::RequireMetal, 0);
    if !gpu.metal_available() {
        assert!(
            std::env::var_os("CARTO_REQUIRE_GPU").is_none_or(|v| v != "1"),
            "Metal required: {:?}",
            gpu.metal_unavailable_reason()
        );
        eprintln!("skipped actual_metal_matches_cpu: no Metal device");
        return;
    }
    let cpu = TerrainExecutor::new(Backend::Cpu, 0)
        .execute_window(&p, &mut source, w, &control)
        .unwrap();
    for size in [7, 64, 127, 513] {
        for y in (0..131).step_by(size) {
            for x in (0..129).step_by(size) {
                let window = GridWindow {
                    x: x as i64,
                    y: y as i64,
                    width: (129 - x).min(size) as u32,
                    height: (131 - y).min(size) as u32,
                };
                let result = gpu
                    .execute_window(&p, &mut source, window, &control)
                    .unwrap();
                assert!(
                    result
                        .stats
                        .nodes
                        .iter()
                        .all(|n| n.backend == ActualBackend::Metal)
                );
                let values = scalar(&result.tile);
                let expected = scalar(&cpu.tile);
                for row in 0..window.height {
                    for col in 0..window.width {
                        let i = (row * window.width + col) as usize;
                        let j = (y + row as usize) * 129 + x + col as usize;
                        assert_eq!(result.tile.valid[i], cpu.tile.valid[j]);
                        assert_eq!(result.tile.filled[i], cpu.tile.filled[j]);
                        assert!(
                            (values[i] - expected[j]).abs() <= 1e-4,
                            "CPU {} GPU {}",
                            expected[j],
                            values[i]
                        );
                    }
                }
            }
        }
    }
    let mut fallback = TerrainExecutor::new(Backend::Auto, 0);
    fallback.inject_gpu_allocation_failure(true);
    let result = fallback
        .execute_window(&p, &mut source, w, &control)
        .unwrap();
    assert_eq!(result.tile.values, cpu.tile.values);
    assert_eq!(result.tile.valid, cpu.tile.valid);
    assert!(
        result
            .stats
            .nodes
            .iter()
            .all(|n| n.backend == ActualBackend::Cpu && n.fallback.is_some())
    );
    gpu.inject_gpu_allocation_failure(true);
    assert!(gpu.execute_window(&p, &mut source, w, &control).is_err());
}
/// Where the Metal executor is not built (iOS and its simulator, Linux),
/// `Auto` runs every node on the CPU kernels and records why; the result is
/// the CPU backend's, and only `RequireMetal` refuses.
#[cfg(not(target_os = "macos"))]
#[test]
fn without_the_metal_executor_auto_runs_on_the_cpu_and_says_why() {
    let mut source = Fixture::new(129, 131);
    let p = plan(&source.grid, true);
    let control = TerrainReadControl::new(32 * 1024 * 1024).unwrap();
    let w = whole(&source.grid);
    let cpu = TerrainExecutor::new(Backend::Cpu, 0)
        .execute_window(&p, &mut source, w, &control)
        .unwrap();
    let mut auto = TerrainExecutor::new(Backend::Auto, 0);
    assert!(!auto.metal_available());
    assert_eq!(
        auto.metal_unavailable_reason(),
        Some("Metal unavailable on this platform")
    );
    let result = auto.execute_window(&p, &mut source, w, &control).unwrap();
    assert_eq!(result.tile.values, cpu.tile.values);
    assert_eq!(result.tile.valid, cpu.tile.valid);
    assert_eq!(result.tile.filled, cpu.tile.filled);
    assert!(
        result
            .stats
            .nodes
            .iter()
            .all(|n| n.backend == ActualBackend::Cpu && n.fallback.is_some())
    );
    drop((result, cpu));
    let mut required = TerrainExecutor::new(Backend::RequireMetal, 0);
    assert!(
        required
            .execute_window(&p, &mut source, w, &control)
            .is_err()
    );
    assert_eq!(control.used_bytes(), 0);
}
#[test]
fn composed_and_branch_support_accumulates_per_edge() {
    let g = grid(100, 100);
    let edges = vec![
        vec![],
        vec![(0, CellInsets::radius(2))],
        vec![(1, CellInsets::radius(2))],
        vec![(0, CellInsets::radius(7))],
        vec![(2, CellInsets::default()), (3, CellInsets::default())],
    ];
    let w = GridWindow {
        x: 30,
        y: 30,
        width: 1,
        height: 1,
    };
    let needed = required_windows(&edges, 4, w, &g).unwrap();
    assert_eq!(
        needed[0],
        Some(GridWindow {
            x: 23,
            y: 23,
            width: 15,
            height: 15
        })
    );
    assert_eq!(
        needed[1],
        Some(GridWindow {
            x: 28,
            y: 28,
            width: 5,
            height: 5
        })
    );
    let chain = required_windows(&edges, 2, w, &g).unwrap();
    assert_eq!(
        chain[0],
        Some(GridWindow {
            x: 26,
            y: 26,
            width: 9,
            height: 9
        })
    );
    assert!(chain[3].is_none());
    let edge = required_windows(
        &edges,
        2,
        GridWindow {
            x: 0,
            y: 0,
            width: 2,
            height: 2,
        },
        &g,
    )
    .unwrap();
    assert_eq!(
        edge[0],
        Some(GridWindow {
            x: 0,
            y: 0,
            width: 6,
            height: 6
        })
    );
    assert!(required_windows(&[vec![], vec![(1, CellInsets::default())]], 1, w, &g).is_err());
}

#[test]
fn completed_command_failure_falls_back_and_submitted_cancellation_releases_leases() {
    let mut source = Fixture::new(129, 131);
    let plan = plan(&source.grid, true);
    let window = whole(&source.grid);
    let budget = TerrainMemoryBudget::new(32 * 1024 * 1024, u64::MAX).unwrap();
    let control = budget.control();
    let mut gpu = TerrainExecutor::new(Backend::Auto, 0);
    if !gpu.metal_available() {
        assert!(
            std::env::var_os("CARTO_REQUIRE_GPU").is_none_or(|v| v != "1"),
            "Metal required: {:?}",
            gpu.metal_unavailable_reason()
        );
        eprintln!("skipped completed_command_failure: no Metal device");
        return;
    }
    let cpu = TerrainExecutor::new(Backend::Cpu, 0)
        .execute_window(&plan, &mut source, window, &control)
        .unwrap();
    gpu.inject_gpu_command_failure(true);
    let fallback = gpu
        .execute_window(&plan, &mut source, window, &control)
        .unwrap();
    assert_eq!(fallback.tile.values, cpu.tile.values);
    assert_eq!(fallback.tile.valid, cpu.tile.valid);
    assert_eq!(fallback.tile.filled, cpu.tile.filled);
    assert!(fallback.stats.nodes.iter().all(|n| {
        n.backend == ActualBackend::Cpu
            && n.fallback
                .as_deref()
                .is_some_and(|r| r.contains("command completion"))
    }));
    drop(fallback);
    drop(cpu);
    assert_eq!(budget.used_bytes(), 0);
    gpu.inject_gpu_command_failure(false);
    gpu.inject_gpu_cancellation_after_submit(true);
    assert!(matches!(
        gpu.execute_window(&plan, &mut source, window, &control),
        Err(TerrainReadError::Cancelled)
    ));
    assert_eq!(budget.used_bytes(), 0);
    gpu.inject_gpu_cancellation_after_submit(false);
    let fresh_job = budget.control();
    let recovered = gpu
        .execute_window(&plan, &mut source, window, &fresh_job)
        .unwrap();
    assert!(
        recovered
            .stats
            .nodes
            .iter()
            .all(|n| n.backend == ActualBackend::Metal)
    );
    drop(recovered);
    assert_eq!(budget.used_bytes(), 0);
}
#[test]
fn invalid_graph_and_excessive_support_fail_before_read() {
    let source = Fixture::new(8, 8);
    let mut pipeline = classic_pipeline(HillshadeParams::default(), false);
    let id = pipeline.nodes[0].id;
    if let TerrainOperation::Classic { elevation, .. } = &mut pipeline.nodes[0].operation {
        *elevation = TerrainInput::Node { id };
    }
    assert!(
        CompiledTerrainPlan::procedural(&pipeline, &source.grid, TerrainQuality::Final, "r1")
            .is_err()
    );
    pipeline = classic_pipeline(HillshadeParams::default(), false);
    // A valid physical Gaussian parameter can still exceed the explicitly
    // supported cell radius on this grid. Refuse before reading any source.
    pipeline.nodes[0].operation = TerrainOperation::GaussianV1 {
        elevation: TerrainInput::OriginalElevation,
        sigma_m: 10_000.0,
        truncate_sigma: 3.0,
    };
    assert!(pipeline.validate().is_ok());
    assert!(
        CompiledTerrainPlan::procedural(&pipeline, &source.grid, TerrainQuality::Final, "r1")
            .is_err()
    );
    assert!(source.calls.lock().unwrap().is_empty());
}

#[test]
fn cache_reuses_quality_independent_classic_but_not_changed_content_or_parameters() {
    let mut source = Fixture::new(17, 19);
    let window = whole(&source.grid);
    let control = TerrainReadControl::new(2 * 1024 * 1024).unwrap();
    let mut pipeline = classic_pipeline(HillshadeParams::default(), false);
    let original = CompiledTerrainPlan::procedural(
        &pipeline,
        &source.grid,
        TerrainQuality::Final,
        "content-r1",
    )
    .unwrap();
    let mut cached = TerrainExecutor::new(Backend::Cpu, 1024 * 1024);
    let first = cached
        .execute_window(&original, &mut source, window, &control)
        .unwrap();
    let hit = cached
        .execute_window(&original, &mut source, window, &control)
        .unwrap();
    assert_eq!(hit.stats.cache_hits, 1);
    assert_eq!(first.tile.values, hit.tile.values);
    drop(hit);
    source.data = Arc::new((0..17 * 19).map(|i| ((i % 17) * 20) as f32).collect());
    let changed = CompiledTerrainPlan::procedural(
        &pipeline,
        &source.grid,
        TerrainQuality::Final,
        "content-r2",
    )
    .unwrap();
    let revised = cached
        .execute_window(&changed, &mut source, window, &control)
        .unwrap();
    assert_eq!(revised.stats.cache_hits, 0);
    assert_ne!(first.tile.values, revised.tile.values);
    let preview = CompiledTerrainPlan::procedural(
        &pipeline,
        &source.grid,
        TerrainQuality::Preview,
        "content-r2",
    )
    .unwrap();
    // Classic V1 has the same numeric contract at both qualities. The public
    // identity still distinguishes quality; only resolved quality-dependent
    // nodes (and descendants) must lose their numeric cache entry.
    assert_ne!(changed.identity(), preview.identity());
    assert_eq!(
        cached
            .execute_window(&preview, &mut source, window, &control)
            .unwrap()
            .stats
            .cache_hits,
        1
    );
    if let TerrainOperation::Classic { azimuth_deg, .. } = &mut pipeline.nodes[0].operation {
        *azimuth_deg = 120.0;
    }
    let parameters = CompiledTerrainPlan::procedural(
        &pipeline,
        &source.grid,
        TerrainQuality::Final,
        "content-r2",
    )
    .unwrap();
    let changed_parameters = cached
        .execute_window(&parameters, &mut source, window, &control)
        .unwrap();
    assert_eq!(changed_parameters.stats.cache_hits, 0);
    assert_ne!(revised.tile.values, changed_parameters.tile.values);
}
#[test]
fn budgets_are_shared_but_cancellation_is_per_job_and_leases_follow_results() {
    let budget = TerrainMemoryBudget::new(1000, 800).unwrap();
    assert_eq!(budget.limit(), 200);
    let a = budget.control();
    let b = budget.control();
    assert!(!a.same_job(&b));
    assert!(a.same_budget(&b));
    let memory = a.reserve_bytes(120).unwrap();
    assert!(b.reserve_bytes(81).is_err());
    a.cancel();
    assert!(b.check_cancelled().is_ok());
    drop(memory);
    assert_eq!(budget.used_bytes(), 0);
    let mut source = Fixture::new(8, 8);
    let p = plan(&source.grid, true);
    let c = TerrainReadControl::new(16384).unwrap();
    let result = TerrainExecutor::new(Backend::Cpu, 0)
        .execute_window(
            &p,
            &mut source,
            GridWindow {
                x: 0,
                y: 0,
                width: 8,
                height: 8,
            },
            &c,
        )
        .unwrap();
    assert_eq!(c.used_bytes(), result.reserved_bytes());
    drop(result);
    assert_eq!(c.used_bytes(), 0);
}
#[test]
fn cold_and_warm_cache_admission_does_not_change_result() {
    let mut source = Fixture::new(64, 64);
    let p = plan(&source.grid, true);
    let c = TerrainReadControl::new(160000).unwrap();
    let mut engine = TerrainExecutor::new(Backend::Cpu, 130000);
    let w = GridWindow {
        x: 0,
        y: 0,
        width: 16,
        height: 16,
    };
    drop(engine.execute_window(&p, &mut source, w, &c).unwrap());
    assert!(
        engine
            .execute_window(&p, &mut source, w, &c)
            .unwrap()
            .stats
            .cache_hits
            > 0
    );
    let full = whole(&source.grid);
    let warm = engine.execute_window(&p, &mut source, full, &c).unwrap();
    let values = warm.tile.values.clone();
    drop(warm);
    engine.clear_cache();
    let cold = engine.execute_window(&p, &mut source, full, &c).unwrap();
    assert_eq!(cold.tile.values, values);
}
#[test]
fn edit_storm_coalesces_and_delivered_obsolete_result_cannot_publish() {
    let scheduler =
        TerrainScheduler::new(Backend::Cpu, 1024 * 1024, 16 * 1024 * 1024, 2, 0).unwrap();
    let g = grid(16, 16);
    let p = Arc::new(plan(&g, true));
    let w = whole(&g);
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release = Arc::new(Mutex::new(release_rx));
    let blocked: ProviderFactory = Arc::new(move |_| {
        entered_tx.send(()).unwrap();
        release.lock().unwrap().recv().unwrap();
        Ok(Box::new(Fixture::new(16, 16)))
    });
    let old = scheduler
        .submit_preview(PreviewChannel(1), 1, Arc::clone(&p), blocked, w)
        .unwrap();
    entered_rx.recv().unwrap();
    let factory: ProviderFactory = Arc::new(|_| Ok(Box::new(Fixture::new(16, 16))));
    let mut latest = None;
    for generation in 2..30 {
        latest = Some(
            scheduler
                .submit_preview(
                    PreviewChannel(1),
                    generation,
                    Arc::clone(&p),
                    Arc::clone(&factory),
                    w,
                )
                .unwrap(),
        );
    }
    let export = scheduler.submit_export(Arc::clone(&p), factory, w).unwrap();
    release_tx.send(()).unwrap();
    assert!(old.wait().is_err());
    let delivery = latest.unwrap().wait().unwrap();
    scheduler.invalidate(PreviewChannel(1)).unwrap();
    let published = std::sync::atomic::AtomicBool::new(false);
    assert!(
        delivery
            .publish(|_| published.store(true, std::sync::atomic::Ordering::SeqCst))
            .is_err()
    );
    assert!(!published.load(std::sync::atomic::Ordering::SeqCst));
    assert!(
        export
            .wait()
            .unwrap()
            .publish(|r| r.tile.valid.iter().any(|v| *v))
            .unwrap()
    );
}

#[test]
fn composed_neighborhoods_smaller_than_halo_match_independent_full_convolution() {
    let g = grid(73, 79);
    let edges = vec![
        vec![],
        vec![(0, CellInsets::radius(2))],
        vec![(1, CellInsets::radius(2))],
    ];
    let sample = |x: i64, y: i64| -> f64 { ((x * x + 3 * x * y - y * y) as f64 * 0.031).sin() };
    // Independent direct 9x9 convolution has these triangular integer weights.
    let weights = [1.0, 2.0, 3.0, 4.0, 5.0, 4.0, 3.0, 2.0, 1.0];
    for size in [1u32, 3, 11, 29] {
        for y in (9..60).step_by(size as usize) {
            for x in (7..60).step_by(size as usize) {
                let out = GridWindow {
                    x,
                    y,
                    width: size.min((60 - x) as u32),
                    height: size.min((60 - y) as u32),
                };
                let needs = required_windows(&edges, 2, out, &g).unwrap();
                let source = needs[0].unwrap();
                let middle = needs[1].unwrap();
                let mut intermediate = vec![0.0; middle.checked_cells().unwrap()];
                for row in 0..middle.height {
                    for col in 0..middle.width {
                        let gx = middle.x + col as i64;
                        let gy = middle.y + row as i64;
                        let mut sum = 0.0;
                        for dy in -2..=2 {
                            for dx in -2..=2 {
                                assert!(
                                    gx + dx >= source.x && gx + dx < source.x + source.width as i64
                                );
                                assert!(
                                    gy + dy >= source.y
                                        && gy + dy < source.y + source.height as i64
                                );
                                sum += sample(gx + dx, gy + dy);
                            }
                        }
                        intermediate[(row * middle.width + col) as usize] = sum / 25.0;
                    }
                }
                for row in 0..out.height {
                    for col in 0..out.width {
                        let gx = out.x + col as i64;
                        let gy = out.y + row as i64;
                        let mut actual = 0.0;
                        for dy in -2..=2 {
                            for dx in -2..=2 {
                                actual += intermediate[((gy + dy - middle.y) * middle.width as i64
                                    + gx
                                    + dx
                                    - middle.x)
                                    as usize]
                                    / 25.0;
                            }
                        }
                        let mut expected = 0.0;
                        for (dy, wy) in weights.iter().enumerate() {
                            for (dx, wx) in weights.iter().enumerate() {
                                expected +=
                                    sample(gx + dx as i64 - 4, gy + dy as i64 - 4) * wx * wy
                                        / 625.0;
                            }
                        }
                        assert!((actual - expected).abs() < 1e-14);
                    }
                }
            }
        }
    }
}

#[test]
fn metal_precision_extremes_and_valid_black_shade() {
    let mut gpu = TerrainExecutor::new(Backend::RequireMetal, 0);
    if !gpu.metal_available() {
        assert!(
            std::env::var_os("CARTO_REQUIRE_GPU").is_none_or(|v| v != "1"),
            "{:?}",
            gpu.metal_unavailable_reason()
        );
        eprintln!("skipped metal_precision_extremes: no Metal device");
        return;
    }
    let control = TerrainReadControl::new(8 * 1024 * 1024).unwrap();
    let mut source = Fixture::new(31, 29);
    let w = whole(&source.grid);
    let mut worst = 0.0f32;
    for (base, amplitude) in [
        (0.0, 1.0),
        (1e8, 1e3),
        (1e12, 1e6),
        (-1e12, 1e7),
        (0.0, 1e14),
    ] {
        source.data = Arc::new(
            (0..31 * 29)
                .map(|i| {
                    (base
                        + amplitude * ((i % 31) as f64 * 0.3).sin()
                        + amplitude * ((i / 31) as f64 * 0.7).cos()) as f32
                })
                .collect(),
        );
        for (azimuth, altitude, z) in [
            (0.0, 0.000001, 1.0),
            (315.0, 45.0, 1.0),
            (360.0, 90.0, 1e4),
            (115.0, 5.0, 1e-7),
        ] {
            let p = CompiledTerrainPlan::procedural(
                &classic_pipeline(
                    HillshadeParams {
                        azimuth_deg: azimuth,
                        altitude_deg: altitude,
                        z_factor: z,
                    },
                    false,
                ),
                &source.grid,
                TerrainQuality::Final,
                "extremes",
            )
            .unwrap();
            let cpu = TerrainExecutor::new(Backend::Cpu, 0)
                .execute_window(&p, &mut source, w, &control)
                .unwrap();
            let metal = gpu.execute_window(&p, &mut source, w, &control).unwrap();
            assert_eq!(metal.tile.valid, cpu.tile.valid);
            assert_eq!(metal.tile.filled, cpu.tile.filled);
            for (a, b) in scalar(&metal.tile).iter().zip(scalar(&cpu.tile)) {
                worst = worst.max((a - b).abs());
                assert!(
                    (a - b).abs() <= 1e-4,
                    "base {base} amplitude {amplitude}, CPU {b} Metal {a}"
                );
            }
        }
    }
    eprintln!("maximum admitted classic CPU/Metal shade error: {worst}");
    source.data = Arc::new(vec![0.0; 31 * 29]);
    let p = CompiledTerrainPlan::procedural(
        &classic_pipeline(
            HillshadeParams {
                azimuth_deg: 0.0,
                altitude_deg: 0.000001,
                z_factor: 1.0,
            },
            true,
        ),
        &source.grid,
        TerrainQuality::Final,
        "flat-zero",
    )
    .unwrap();
    let output = gpu.execute_window(&p, &mut source, w, &control).unwrap();
    assert!(output.tile.valid.iter().all(|v| *v));
    assert!(scalar(&output.tile).iter().all(|v| *v < 1e-7));
    drop(output);
    source.data = Arc::new((0..31 * 29).map(|i| -((i / 31) as f32) * 1000.0).collect());
    let p = CompiledTerrainPlan::procedural(
        &classic_pipeline(
            HillshadeParams {
                azimuth_deg: 0.0,
                ..HillshadeParams::default()
            },
            true,
        ),
        &source.grid,
        TerrainQuality::Final,
        "unlit-valid-slope",
    )
    .unwrap();
    let output = gpu.execute_window(&p, &mut source, w, &control).unwrap();
    assert!(output.tile.valid.iter().all(|v| *v));
    let TerrainValues::Color(color) = &output.tile.values else {
        panic!()
    };
    assert!(color.iter().all(|v| *v == [0.0, 0.0, 0.0, 1.0]));
}

#[test]
fn dropped_handle_cancels_pending_work_and_scheduler_close_rejects_delivery() {
    let scheduler =
        TerrainScheduler::new(Backend::Cpu, 1024 * 1024, 16 * 1024 * 1024, 2, 0).unwrap();
    let g = grid(16, 16);
    let p = Arc::new(plan(&g, true));
    let w = whole(&g);
    let (tx, rx) = mpsc::channel();
    let factory: ProviderFactory = Arc::new(move |control| {
        tx.send(control.clone()).unwrap();
        while control.check_cancelled().is_ok() {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        control.check_cancelled()?;
        unreachable!()
    });
    let handle = scheduler
        .submit_preview(PreviewChannel(1), 1, Arc::clone(&p), factory, w)
        .unwrap();
    let control = rx.recv().unwrap();
    drop(handle);
    assert!(control.check_cancelled().is_err());
    let good: ProviderFactory = Arc::new(|_| Ok(Box::new(Fixture::new(16, 16))));
    let delivery = scheduler.submit_export(p, good, w).unwrap().wait().unwrap();
    drop(scheduler);
    assert!(delivery.publish(|_| ()).is_err());
}

#[test]
fn invalidating_unregistered_channels_does_not_consume_channel_capacity() {
    let scheduler =
        TerrainScheduler::new(Backend::Cpu, 1024 * 1024, 16 * 1024 * 1024, 2, 0).unwrap();
    let before = scheduler.budget().used_bytes();
    for i in 0..4096 {
        scheduler.invalidate(PreviewChannel(i)).unwrap();
    }
    assert_eq!(scheduler.budget().used_bytes(), before);
    let p = Arc::new(plan(&grid(4, 4), true));
    let w = whole(p.grid());
    let factory: ProviderFactory = Arc::new(|_| Ok(Box::new(Fixture::new(4, 4))));
    scheduler
        .submit_preview(PreviewChannel(99), 1, p, factory, w)
        .unwrap()
        .wait()
        .unwrap()
        .publish(|_| ())
        .unwrap();
}
