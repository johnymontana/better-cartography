//! #33 integration checks: preserved source, serialized graph, accumulated halos
//! and actual Metal execution. Numeric literals are separately tested in tone.rs.
use carto_core::{Crs, terrain::*};
use carto_terrain::{
    BudgetedTerrainTile, ElevationProvider, TerrainReadControl, TerrainReadError,
    executor::{ActualBackend, Backend, CompiledTerrainPlan, TerrainExecutor},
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
    fn new() -> Self {
        let (width, height) = (73usize, 61usize);
        let mut values = Vec::new();
        for y in 0..height {
            for x in 0..width {
                values.push(
                    (400.0
                        + 180.0 * (x as f64 / 11.0).sin()
                        + 95.0 * (y as f64 / 7.0).cos()
                        + x as f64 * 2.0) as f32,
                );
            }
        }
        let mut valid = vec![true; width * height];
        for y in 23..26 {
            for x in 29..33 {
                valid[y * width + x] = false;
                values[y * width + x] = f32::NAN;
            }
        }
        let mut filled = vec![false; width * height];
        filled[12 * width + 14] = true;
        Self {
            grid: ProcessingGrid {
                crs: Crs::Epsg { code: 2056 },
                origin: [2600000., 1200000.],
                resolution_m: 10.,
                width: width as u64,
                height: height as u64,
            },
            values,
            valid,
            filled,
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
        let n = window.checked_cells().unwrap();
        let memory = control.reserve_bytes(n as u64 * 6)?;
        let mut values = Vec::with_capacity(n);
        let mut valid = Vec::with_capacity(n);
        let mut filled = Vec::with_capacity(n);
        for y in 0..window.height {
            for x in 0..window.width {
                let i = (window.y as usize + y as usize) * self.grid.width as usize
                    + window.x as usize
                    + x as usize;
                values.push(self.values[i]);
                valid.push(self.valid[i]);
                filled.push(self.filled[i]);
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
fn input(id: usize) -> TerrainInput {
    TerrainInput::Node {
        id: TerrainNodeId(
            format!("00000000-0000-0000-0000-{:012x}", id + 1)
                .parse()
                .unwrap(),
        ),
    }
}
fn graph(mode: TerrainBlend) -> TerrainPipeline {
    let mut pipeline: TerrainPipeline = serde_json::from_str(include_str!(
        "../../../../testdata/terrain/tone-reference/pipeline.json"
    ))
    .unwrap();
    let TerrainOperation::BlendV1 { mode: stored, .. } = &mut pipeline.nodes[11].operation else {
        panic!()
    };
    *stored = mode;
    pipeline
}
fn nonamplifying_graph(mode: TerrainBlend) -> TerrainPipeline {
    let mut pipeline: TerrainPipeline = serde_json::from_str(include_str!(
        "../../../../testdata/terrain/tone-reference/nonamplifying-pipeline.json"
    ))
    .unwrap();
    let TerrainOperation::BlendV1 { mode: stored, .. } = &mut pipeline.nodes[11].operation else {
        panic!()
    };
    *stored = mode;
    pipeline
}

fn plan(p: &TerrainPipeline, s: &Surface) -> CompiledTerrainPlan {
    CompiledTerrainPlan::procedural(p, &s.grid, TerrainQuality::Final, "tone-fixture-v1").unwrap()
}
fn compare(full: &TerrainTile, part: &TerrainTile, tolerance: f32) {
    for y in 0..part.window.height {
        for x in 0..part.window.width {
            let a = ((part.window.y - full.window.y + y as i64) * full.window.width as i64
                + part.window.x
                - full.window.x
                + x as i64) as usize;
            let b = (y * part.window.width + x) as usize;
            assert_eq!(
                full.valid[a],
                part.valid[b],
                "valid at {},{}",
                part.window.x + x as i64,
                part.window.y + y as i64
            );
            assert_eq!(full.filled[a], part.filled[b]);
            if !full.valid[a] {
                continue;
            }
            let pairs: Vec<_> = match (&full.values, &part.values) {
                (TerrainValues::ScalarShade(v), TerrainValues::ScalarShade(w)) => {
                    vec![(v[a], w[b])]
                }
                (TerrainValues::Color(v), TerrainValues::Color(w)) => {
                    v[a].into_iter().zip(w[b]).collect()
                }
                _ => panic!("unexpected tone types"),
            };
            for (a, b) in pairs {
                assert!(
                    a.is_finite() && b.is_finite() && (a - b).abs() <= tolerance,
                    "{a} != {b}, tolerance {tolerance}"
                );
            }
        }
    }
}
fn windows(s: &Surface, size: u32) -> Vec<GridWindow> {
    let mut result = Vec::new();
    for y in (0..s.grid.height as u32).step_by(size as usize) {
        for x in (0..s.grid.width as u32).step_by(size as usize) {
            result.push(GridWindow {
                x: x as i64,
                y: y as i64,
                width: size.min(s.grid.width as u32 - x),
                height: size.min(s.grid.height as u32 - y),
            });
        }
    }
    result.reverse();
    result
}

#[test]
fn tone_graph_serialization_and_reverse_tiles_preserve_source_and_output() {
    let mut source = Surface::new();
    let original: Vec<_> = source.values.iter().map(|v| v.to_bits()).collect();
    let pipeline = graph(TerrainBlend::Overlay);
    let decoded: TerrainPipeline =
        serde_json::from_str(&serde_json::to_string(&pipeline).unwrap()).unwrap();
    assert_eq!(pipeline, decoded);
    let plan = plan(&decoded, &source);
    let control = TerrainReadControl::new(BUDGET).unwrap();
    let mut engine = TerrainExecutor::new(Backend::Cpu, 8 * 1024 * 1024);
    let whole = source.whole();
    let reference = engine
        .execute_window(&plan, &mut source, whole, &control)
        .unwrap();
    assert!(reference.tile.valid.iter().filter(|&&v| v).count() > 2000);
    for size in [11, 23] {
        for window in windows(&source, size) {
            let result = engine
                .execute_window(&plan, &mut source, window, &control)
                .unwrap();
            compare(&reference.tile, &result.tile, 0.);
            let warm = engine
                .execute_window(&plan, &mut source, window, &control)
                .unwrap();
            compare(&result.tile, &warm.tile, 0.);
            assert!(warm.stats.cache_hits > 0);
        }
    }
    assert_eq!(
        source
            .values
            .iter()
            .map(|v| v.to_bits())
            .collect::<Vec<_>>(),
        original
    );
    drop(reference);
    drop(engine);
    assert_eq!(control.used_bytes(), 0);
}

#[test]
fn actual_metal_nonamplifying_graph_matches_cpu_and_partition_masks() {
    let mut gpu = TerrainExecutor::new(Backend::RequireMetal, 0);
    if !gpu.metal_available() {
        assert!(
            std::env::var_os("CARTO_REQUIRE_GPU").is_none_or(|v| v != "1"),
            "Metal required: {:?}",
            gpu.metal_unavailable_reason()
        );
        eprintln!("skipped #33 actual Metal parity: no Metal device");
        return;
    }
    let mut source = Surface::new();
    let window = source.whole();
    let control = TerrainReadControl::new(BUDGET).unwrap();
    let mut cpu = TerrainExecutor::new(Backend::Cpu, 0);
    for output in 3..=11 {
        let mut pipeline = nonamplifying_graph(TerrainBlend::Normal);
        pipeline.output = input(output);
        let plan = plan(&pipeline, &source);
        let expected = cpu
            .execute_window(&plan, &mut source, window, &control)
            .unwrap();
        let actual = gpu
            .execute_window(&plan, &mut source, window, &control)
            .unwrap();
        assert!(
            actual
                .stats
                .nodes
                .iter()
                .all(|n| n.backend == ActualBackend::Metal)
        );
        assert!(actual.stats.nodes.iter().all(|n| n.fallback.is_none()));
        compare(&expected.tile, &actual.tile, 1e-4);
        for tile in windows(&source, 17) {
            let tiled = gpu
                .execute_window(&plan, &mut source, tile, &control)
                .unwrap();
            compare(&actual.tile, &tiled.tile, 0.);
        }
    }
    drop(cpu);
    drop(gpu);
    assert_eq!(control.used_bytes(), 0);
}

#[test]
fn amplifying_composition_reports_canonical_preparation_and_matches_cpu() {
    let mut auto = TerrainExecutor::new(Backend::Auto, 0);
    if !auto.metal_available() {
        assert!(std::env::var_os("CARTO_REQUIRE_GPU").is_none_or(|v| v != "1"));
        eprintln!("skipped #33 mixed tone composition: no Metal device");
        return;
    }
    let mut source = Surface::new();
    let whole = source.whole();
    let control = TerrainReadControl::new(BUDGET).unwrap();
    let mut cpu = TerrainExecutor::new(Backend::Cpu, 0);
    for mode in [
        TerrainBlend::Normal,
        TerrainBlend::Multiply,
        TerrainBlend::Screen,
        TerrainBlend::Overlay,
    ] {
        let plan = plan(&graph(mode), &source);
        let expected = cpu
            .execute_window(&plan, &mut source, whole, &control)
            .unwrap();
        let actual = auto
            .execute_window(&plan, &mut source, whole, &control)
            .unwrap();
        assert!(
            actual
                .stats
                .nodes
                .iter()
                .any(|n| n.backend == ActualBackend::Cpu && n.fallback.is_some())
        );
        assert!(
            actual
                .stats
                .nodes
                .iter()
                .any(|n| n.backend == ActualBackend::Metal)
        );
        compare(&expected.tile, &actual.tile, 1e-4);
        for window in windows(&source, 17) {
            let tiled = auto
                .execute_window(&plan, &mut source, window, &control)
                .unwrap();
            compare(&actual.tile, &tiled.tile, 0.);
        }
        let mut strict = TerrainExecutor::new(Backend::RequireMetal, 0);
        assert!(
            strict
                .execute_window(&plan, &mut source, whole, &control)
                .is_err()
        );
    }
    drop((cpu, auto));
    assert_eq!(control.used_bytes(), 0);
}
