//! Tint V1 source, partition, alpha and real-device acceptance.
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
                    (-100.0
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
fn plan(p: &TerrainPipeline, s: &Surface) -> CompiledTerrainPlan {
    CompiledTerrainPlan::procedural(p, &s.grid, TerrainQuality::Final, "tint-fixture-v1").unwrap()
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
                _ => panic!("unexpected tint types"),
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

fn fixture(stepped: bool) -> TerrainPipeline {
    serde_json::from_str(if stepped {
        include_str!("../../../../testdata/terrain/tint-reference/stepped.json")
    } else {
        include_str!("../../../../testdata/terrain/tint-reference/continuous.json")
    })
    .unwrap()
}
#[test]
fn tint_serialized_ramps_keep_negative_heights_valid_and_reverse_tiles_exact() {
    let mut source = Surface::new();
    let original: Vec<_> = source.values.iter().map(|v| v.to_bits()).collect();
    let control = TerrainReadControl::new(BUDGET).unwrap();
    let whole = source.whole();
    let mut engine = TerrainExecutor::new(Backend::Cpu, 8 * 1024 * 1024);
    for stepped in [false, true] {
        let pipeline = fixture(stepped);
        let decoded =
            serde_json::from_str::<TerrainPipeline>(&serde_json::to_string(&pipeline).unwrap())
                .unwrap();
        assert_eq!(decoded, pipeline);
        let plan = plan(&decoded, &source);
        let full = engine
            .execute_window(&plan, &mut source, whole, &control)
            .unwrap();
        assert_eq!(full.tile.valid, source.valid);
        assert_eq!(full.tile.filled, source.filled);
        let TerrainValues::Color(colors) = &full.tile.values else {
            panic!()
        };
        for (i, color) in colors.iter().enumerate() {
            assert_eq!(color[3], if source.valid[i] { 1. } else { 0. });
            assert!(color.iter().all(|v| v.is_finite()));
        }
        for size in [11, 23] {
            for window in windows(&source, size) {
                let part = engine
                    .execute_window(&plan, &mut source, window, &control)
                    .unwrap();
                compare(&full.tile, &part.tile, 0.);
                let warm = engine
                    .execute_window(&plan, &mut source, window, &control)
                    .unwrap();
                compare(&part.tile, &warm.tile, 0.);
                assert!(warm.stats.cache_hits > 0);
            }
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
    drop(engine);
    assert_eq!(control.used_bytes(), 0);
}
#[test]
fn tint_actual_metal_matches_cpu_through_reference_shifts_alpha_and_exact_steps() {
    let mut gpu = TerrainExecutor::new(Backend::RequireMetal, 0);
    if !gpu.metal_available() {
        assert!(
            std::env::var_os("CARTO_REQUIRE_GPU").is_none_or(|v| v != "1"),
            "Metal required"
        );
        eprintln!("skipped tint actual Metal parity: no Metal device");
        return;
    }
    let mut source = Surface::new();
    let whole = source.whole();
    let control = TerrainReadControl::new(BUDGET).unwrap();
    let mut cpu = TerrainExecutor::new(Backend::Cpu, 0);
    for stepped in [false, true] {
        for reference in [0., 100., -125.5] {
            let mut pipeline = fixture(stepped);
            let TerrainOperation::TintV1 {
                reference_m, stops, ..
            } = &mut pipeline.nodes[0].operation
            else {
                panic!()
            };
            *reference_m = reference;
            stops[0].srgb = [1., 0., 0., 0.];
            stops[1].srgb = [0., 0., 1., 0.5];
            let plan = plan(&pipeline, &source);
            assert!(!plan.requires_canonical_cpu_preparation());
            let full = cpu
                .execute_window(&plan, &mut source, whole, &control)
                .unwrap();
            let actual = gpu
                .execute_window(&plan, &mut source, whole, &control)
                .unwrap();
            assert!(
                actual
                    .stats
                    .nodes
                    .iter()
                    .all(|n| n.backend == ActualBackend::Metal && n.fallback.is_none())
            );
            compare(&full.tile, &actual.tile, 1e-4);
            for window in windows(&source, 17) {
                let part = gpu
                    .execute_window(&plan, &mut source, window, &control)
                    .unwrap();
                compare(&actual.tile, &part.tile, 0.);
            }
        }
    }
    drop(cpu);
    drop(gpu);
    assert_eq!(control.used_bytes(), 0);
}
#[test]
fn tint_and_relief_modulation_preserve_alpha_nodata_and_source_at_tile_edges() {
    let mut pipeline: TerrainPipeline = serde_json::from_str(include_str!(
        "../../../../testdata/terrain/tint-reference/shade-composition.json"
    ))
    .unwrap();
    // Exercise transparent and translucent color, not just an opaque palette.
    let TerrainOperation::TintV1 { stops, .. } = &mut pipeline.nodes[0].operation else {
        panic!()
    };
    stops[0].srgb[3] = 0.;
    stops[1].srgb[3] = 0.;
    for stop in &mut stops[2..] {
        stop.srgb[3] = 0.5;
    }
    let mut source = Surface::new();
    let original: Vec<_> = source.values.iter().map(|v| v.to_bits()).collect();
    let whole = source.whole();
    let control = TerrainReadControl::new(BUDGET).unwrap();
    let mut cpu = TerrainExecutor::new(Backend::Cpu, 0);
    let mut color_pipeline = pipeline.clone();
    color_pipeline.output = TerrainInput::Node {
        id: pipeline.nodes[0].id,
    };
    let color = cpu
        .execute_window(
            &plan(&color_pipeline, &source),
            &mut source,
            whole,
            &control,
        )
        .unwrap();
    let mut shade_pipeline = pipeline.clone();
    shade_pipeline.output = TerrainInput::Node {
        id: pipeline.nodes[1].id,
    };
    let shade = cpu
        .execute_window(
            &plan(&shade_pipeline, &source),
            &mut source,
            whole,
            &control,
        )
        .unwrap();
    let TerrainValues::Color(colors) = &color.tile.values else {
        panic!()
    };
    let TerrainValues::ScalarShade(shades) = &shade.tile.values else {
        panic!()
    };
    assert!(
        colors
            .iter()
            .enumerate()
            .any(|(i, c)| color.tile.valid[i] && c[3] == 0.)
    );
    assert!(colors.iter().any(|c| c[3] > 0. && c[3] < 1.));
    assert!(
        color
            .tile
            .valid
            .iter()
            .zip(&shade.tile.valid)
            .any(|(c, s)| *c && !*s)
    );
    assert!(
        shade
            .tile
            .filled
            .iter()
            .zip(&color.tile.filled)
            .any(|(s, c)| *s && !*c)
    );
    let mut auto = TerrainExecutor::new(Backend::Auto, 0);
    for strength in [0., 0.7, 1.] {
        let TerrainOperation::ModulateColorV1 {
            strength: stored, ..
        } = &mut pipeline.nodes[2].operation
        else {
            panic!()
        };
        *stored = strength;
        let plan = plan(&pipeline, &source);
        assert_eq!(plan.requires_canonical_cpu_preparation(), strength > 0.);
        let full = cpu
            .execute_window(&plan, &mut source, whole, &control)
            .unwrap();
        assert_eq!(
            full.stats.nodes.len(),
            3,
            "strength zero still schedules both branches"
        );
        assert!(
            full.stats
                .nodes
                .iter()
                .any(|n| n.node == pipeline.nodes[1].id.0.to_string())
        );
        assert_eq!(full.tile.valid, source.valid);
        let TerrainValues::Color(actual_colors) = &full.tile.values else {
            panic!()
        };
        for (i, actual) in actual_colors.iter().enumerate() {
            if !color.tile.valid[i] {
                assert_eq!(*actual, [0.; 4]);
                assert!(!full.tile.filled[i]);
                continue;
            }
            assert_eq!(actual[3].to_bits(), colors[i][3].to_bits(), "alpha {i}");
            let contributes = strength > 0. && shade.tile.valid[i];
            assert_eq!(
                full.tile.filled[i],
                color.tile.filled[i] || (contributes && shade.tile.filled[i])
            );
            if !contributes {
                assert_eq!(actual.map(f32::to_bits), colors[i].map(f32::to_bits));
            } else {
                let factor = (1. - strength) + strength * f64::from(shades[i]);
                for (actual, original) in actual[..3].iter().zip(&colors[i][..3]) {
                    assert_eq!(*actual, (f64::from(*original) * factor) as f32);
                }
            }
        }
        for window in windows(&source, 13) {
            let part = cpu
                .execute_window(&plan, &mut source, window, &control)
                .unwrap();
            compare(&full.tile, &part.tile, 0.);
        }
        let actual = auto
            .execute_window(&plan, &mut source, whole, &control)
            .unwrap();
        compare(&full.tile, &actual.tile, 1e-4);
        assert_eq!(
            actual.stats.nodes.iter().any(|n| n.fallback.as_deref()
                == Some("canonical CPU preparation for sensitive transfer precision or exact hard-threshold classification")),
            strength > 0.
        );
        if std::env::var_os("CARTO_REQUIRE_GPU").is_some_and(|v| v == "1") {
            assert!(
                actual
                    .stats
                    .nodes
                    .iter()
                    .any(|n| n.backend == ActualBackend::Metal)
            );
        }
        for window in windows(&source, 17) {
            let part = auto
                .execute_window(&plan, &mut source, window, &control)
                .unwrap();
            compare(&actual.tile, &part.tile, 0.);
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
    drop(color);
    drop(shade);
    drop(cpu);
    drop(auto);
    assert_eq!(control.used_bytes(), 0);
}
