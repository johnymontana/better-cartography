//! #313 + #314 integration. The oracle sums a literal 7×7 Gaussian directly;
//! it does not call the production feather, shade or tint kernels.
use carto_core::{Crs, LayerId, terrain::*};
use carto_terrain::{
    BudgetedTerrainTile, ElevationProvider, TerrainReadControl, TerrainReadError,
    executor::{ActualBackend, Backend, CompiledTerrainPlan, TerrainExecution, TerrainExecutor},
    masks::VectorMaskProvider,
};

type Result<T> = std::result::Result<T, TerrainReadError>;
const WIDTH: u32 = 41;
const HEIGHT: u32 = 35;
const CACHE: u64 = 8 * 1024 * 1024;
const BUDGET: u64 = 32 * 1024 * 1024;

fn grid() -> ProcessingGrid {
    ProcessingGrid {
        crs: Crs::Epsg { code: 2056 },
        origin: [2_600_000., 1_200_000.],
        resolution_m: 1.,
        width: WIDTH.into(),
        height: HEIGHT.into(),
    }
}
fn whole() -> GridWindow {
    GridWindow {
        x: 0,
        y: 0,
        width: WIDTH,
        height: HEIGHT,
    }
}
fn id(n: u128) -> TerrainNodeId {
    TerrainNodeId(format!("{n:032x}").parse().unwrap())
}
fn input(n: u128) -> TerrainInput {
    TerrainInput::Node { id: id(n) }
}
fn lake() -> LayerId {
    LayerId("00000000-0000-0000-0000-000000000031".parse().unwrap())
}
fn inside(x: i64, y: i64) -> bool {
    (0..i64::from(WIDTH)).contains(&x) && (0..i64::from(HEIGHT)).contains(&y)
}
fn elevation_valid(x: i64, y: i64) -> bool {
    inside(x, y) && (x, y) != (8, 8)
}
fn mask_valid(x: i64, y: i64) -> bool {
    inside(x, y) && (x, y) != (33, 20)
}
fn coverage(x: i64, y: i64, revision: u8) -> f64 {
    let shift = if revision == 1 { 0 } else { 4 };
    if (12 + shift..28 + shift).contains(&x) && (10..25).contains(&y) {
        1.
    } else {
        0.
    }
}
struct Dem(ProcessingGrid);
impl ElevationProvider for Dem {
    fn grid(&self) -> &ProcessingGrid {
        &self.0
    }
    fn read(&mut self, w: GridWindow, c: &TerrainReadControl) -> Result<BudgetedTerrainTile> {
        c.check_cancelled()?;
        let n = w.checked_cells().unwrap();
        let memory = c.reserve_bytes(n as u64 * 6)?;
        let mut values = Vec::with_capacity(n);
        let mut valid = Vec::with_capacity(n);
        let mut filled = Vec::with_capacity(n);
        for y in w.y..w.y + i64::from(w.height) {
            for x in w.x..w.x + i64::from(w.width) {
                let good = elevation_valid(x, y);
                values.push(if good { (x - 4) as f32 } else { f32::NAN });
                valid.push(good);
                filled.push(good && (x, y) == (9, 20));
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
struct Lake {
    revision: u8,
    reads: usize,
}
impl VectorMaskProvider for Lake {
    fn validate_grid(&self, actual: &ProcessingGrid) -> Result<()> {
        assert_eq!(actual, &grid());
        Ok(())
    }
    fn revision(&self, layer: LayerId, filter: Option<&str>) -> Option<[u8; 32]> {
        assert_eq!(layer, lake());
        assert_eq!(filter, Some("keep = true"));
        Some([self.revision; 32])
    }
    fn read(
        &mut self,
        layer: LayerId,
        filter: Option<&str>,
        w: GridWindow,
        c: &TerrainReadControl,
    ) -> Result<BudgetedTerrainTile> {
        assert_eq!(self.revision(layer, filter), Some([self.revision; 32]));
        c.check_cancelled()?;
        self.reads += 1;
        let n = w.checked_cells().unwrap();
        let memory = c.reserve_bytes(n as u64 * 6)?;
        let mut values = Vec::with_capacity(n);
        let mut valid = Vec::with_capacity(n);
        let mut filled = Vec::with_capacity(n);
        for y in w.y..w.y + i64::from(w.height) {
            for x in w.x..w.x + i64::from(w.width) {
                let good = mask_valid(x, y);
                values.push(if good {
                    coverage(x, y, self.revision) as f32
                } else {
                    0.
                });
                valid.push(good);
                filled.push(good && (x, y) == (12, 16));
            }
        }
        BudgetedTerrainTile::new(
            TerrainTile {
                window: w,
                values: TerrainValues::Mask(values),
                valid,
                filled,
            },
            memory,
        )
    }
}
fn pipeline(strength: f64) -> TerrainPipeline {
    let operations = vec![
        TerrainOperation::Classic {
            elevation: TerrainInput::OriginalElevation,
            algorithm: ClassicAlgorithm::HornLambertV1,
            azimuth_deg: 315.,
            altitude_deg: 45.,
            z_factor: 1.,
        },
        // Independent constant shade oracle while retaining real physical nodata/support.
        TerrainOperation::LevelsV1 {
            shade: input(1),
            input_range: [0., 1.],
            gamma: 1.,
            output_range: [0.25, 0.25],
        },
        TerrainOperation::VectorMaskV1 {
            layer: lake(),
            filter: Some("keep = true".into()),
        },
        TerrainOperation::FeatherMaskV1 {
            mask: input(3),
            sigma_m: 1.,
        },
        TerrainOperation::FlattenShadeV1 {
            shade: input(2),
            mask: input(4),
        },
        TerrainOperation::TintV1 {
            elevation: TerrainInput::OriginalElevation,
            reference_m: -4.,
            stepped: false,
            stops: vec![
                TerrainTintStop {
                    elevation_m: 0.,
                    srgb: [1., 0., 0., 0.],
                },
                TerrainTintStop {
                    elevation_m: 16.,
                    srgb: [1., 0., 0., 0.5],
                },
                TerrainTintStop {
                    elevation_m: 32.,
                    srgb: [0., 0., 1., 0.5],
                },
            ],
        },
        TerrainOperation::ModulateColorV1 {
            color: input(6),
            shade: input(5),
            strength,
        },
    ];
    TerrainPipeline {
        version: PIPELINE_VERSION,
        nodes: operations
            .into_iter()
            .enumerate()
            .map(|(i, operation)| TerrainNode {
                id: id(i as u128 + 1),
                enabled: true,
                bypass: None,
                operation,
            })
            .collect(),
        output: input(7),
    }
}
fn plan(strength: f64) -> CompiledTerrainPlan {
    CompiledTerrainPlan::procedural(
        &pipeline(strength),
        &grid(),
        TerrainQuality::Final,
        "literal-tint-mask-dem-v1",
    )
    .unwrap()
}
fn tint_oracle(x: i64) -> [f32; 4] {
    if x <= 16 {
        let alpha = x as f32 / 32.;
        [alpha, 0., 0., alpha]
    } else {
        let t = ((x - 16) as f32 / 16.).min(1.);
        [0.5 * (1. - t), 0., 0.5 * t, 0.5]
    }
}
fn oracle(x: i64, y: i64, revision: u8, strength: f64) -> ([f32; 4], bool, bool) {
    if !elevation_valid(x, y) {
        return ([0.; 4], false, false);
    }
    let mut color = tint_oracle(x);
    let mut filled = (x, y) == (9, 20);
    let shade_valid = (-1..=1).all(|dy| (-1..=1).all(|dx| elevation_valid(x + dx, y + dy)))
        && (-3..=3).all(|dy| (-3..=3).all(|dx| mask_valid(x + dx, y + dy)));
    if strength > 0. && shade_valid {
        let mut weighted = 0.;
        let mut weight = 0.;
        for dy in -3..=3 {
            for dx in -3..=3 {
                let w = (-0.5 * (dx * dx + dy * dy) as f64).exp();
                weight += w;
                weighted += w * coverage(x + dx, y + dy, revision);
            }
        }
        let shade = 0.25 + 0.75 * weighted / weight;
        let factor = (1. - strength) + strength * shade;
        for channel in &mut color[..3] {
            *channel = (f64::from(*channel) * factor) as f32;
        }
        filled |= (x - 9).abs() <= 1 && (y - 20).abs() <= 1;
        filled |= (x - 12).abs() <= 3 && (y - 16).abs() <= 3;
    }
    (color, true, filled)
}
fn assert_oracle(tile: &TerrainTile, revision: u8, strength: f64) {
    let TerrainValues::Color(colors) = &tile.values else {
        panic!("expected color");
    };
    for (i, actual) in colors.iter().enumerate() {
        let x = tile.window.x + (i % tile.window.width as usize) as i64;
        let y = tile.window.y + (i / tile.window.width as usize) as i64;
        let (expected, valid, filled) = oracle(x, y, revision, strength);
        assert_eq!(tile.valid[i], valid, "valid at {x},{y}");
        assert_eq!(tile.filled[i], filled, "filled at {x},{y}");
        assert_eq!(
            actual[3].to_bits(),
            expected[3].to_bits(),
            "alpha at {x},{y}"
        );
        for channel in 0..3 {
            assert!(
                (actual[channel] - expected[channel]).abs() <= 2e-7,
                "RGB at {x},{y}: {actual:?} != {expected:?}"
            );
            assert!(actual[channel] >= 0. && actual[channel] <= actual[3]);
        }
        if valid {
            let unshaded = tint_oracle(x);
            for channel in 0..3 {
                assert!(
                    actual[channel] + 2e-7 >= 0.25 * unshaded[channel],
                    "feather dark fringe at {x},{y}"
                );
                assert!(actual[channel] <= unshaded[channel] + 2e-7);
            }
        }
    }
}
fn backend(result: &TerrainExecution, node: u128) -> ActualBackend {
    result
        .stats
        .nodes
        .iter()
        .find(|n| n.node == id(node).0.to_string())
        .unwrap()
        .backend
}
fn assert_partition(full: &TerrainTile, part: &TerrainTile) {
    let (TerrainValues::Color(a), TerrainValues::Color(b)) = (&full.values, &part.values) else {
        panic!()
    };
    for (i, rgba) in b.iter().enumerate() {
        let x = part.window.x + (i % part.window.width as usize) as i64;
        let y = part.window.y + (i / part.window.width as usize) as i64;
        let j = (y * i64::from(WIDTH) + x) as usize;
        assert_eq!(rgba.map(f32::to_bits), a[j].map(f32::to_bits));
        assert_eq!(part.valid[i], full.valid[j]);
        assert_eq!(part.filled[i], full.filled[j]);
    }
}
#[test]
fn feathered_lake_preserves_partial_alpha_nodata_provenance_and_reverse_partitions() {
    let c = TerrainReadControl::new(BUDGET).unwrap();
    let mut dem = Dem(grid());
    let mut lake = Lake {
        revision: 1,
        reads: 0,
    };
    let mut executor = TerrainExecutor::new(Backend::Cpu, CACHE);
    let p = plan(1.);
    let full = executor
        .execute_window_with_masks(&p, &mut dem, &mut lake, whole(), &c)
        .unwrap();
    assert_oracle(&full.tile, 1, 1.);
    let TerrainValues::Color(colors) = &full.tile.values else {
        panic!()
    };
    // Complete lake support is neutral; the modulation must not square alpha.
    assert_eq!(
        colors[(18 * WIDTH + 20) as usize].map(f32::to_bits),
        tint_oracle(20).map(f32::to_bits)
    );
    // A valid color next to DEM nodata or invalid polygon support survives unchanged.
    for (x, y) in [(7, 8), (33, 20), (0, 16)] {
        assert_eq!(
            colors[(y * WIDTH + x) as usize].map(f32::to_bits),
            tint_oracle(i64::from(x)).map(f32::to_bits)
        );
    }
    for size in [7, 13] {
        let mut windows = Vec::new();
        for y in (0..HEIGHT).step_by(size as usize) {
            for x in (0..WIDTH).step_by(size as usize) {
                windows.push(GridWindow {
                    x: x.into(),
                    y: y.into(),
                    width: size.min(WIDTH - x),
                    height: size.min(HEIGHT - y),
                });
            }
        }
        for w in windows.into_iter().rev() {
            let part = executor
                .execute_window_with_masks(&p, &mut dem, &mut lake, w, &c)
                .unwrap();
            assert_partition(&full.tile, &part.tile);
        }
    }
    drop(full);
    executor.clear_cache();
    assert_eq!(c.used_bytes(), 0);
}
#[test]
fn polygon_revision_reuses_cpu_color_and_shade_then_restores_cached_composite() {
    let c = TerrainReadControl::new(BUDGET).unwrap();
    let mut dem = Dem(grid());
    let mut lake = Lake {
        revision: 1,
        reads: 0,
    };
    let mut executor = TerrainExecutor::new(Backend::Cpu, CACHE);
    let p = plan(1.);
    let original = executor
        .execute_window_with_masks(&p, &mut dem, &mut lake, whole(), &c)
        .unwrap();
    lake.revision = 2;
    let changed = executor
        .execute_window_with_masks(&p, &mut dem, &mut lake, whole(), &c)
        .unwrap();
    assert_oracle(&changed.tile, 2, 1.);
    for n in [1, 2, 6] {
        assert_eq!(backend(&changed, n), ActualBackend::Cache);
    }
    for n in [3, 4, 5, 7] {
        assert_eq!(backend(&changed, n), ActualBackend::Cpu);
    }
    assert_ne!(changed.tile.values, original.tile.values);
    assert_eq!(lake.reads, 2);
    drop(changed);
    lake.revision = 1;
    let restored = executor
        .execute_window_with_masks(&p, &mut dem, &mut lake, whole(), &c)
        .unwrap();
    assert_eq!(restored.stats.cache_hits, 7);
    assert_eq!(restored.tile.values, original.tile.values);
    assert_eq!(lake.reads, 2);
    drop(restored);
    drop(original);
    executor.clear_cache();
    assert_eq!(c.used_bytes(), 0);
}
#[test]
fn auto_distinguishes_canonical_cpu_from_metal_ancestors_without_losing_polygon_cache() {
    let mut executor = TerrainExecutor::new(Backend::Auto, CACHE);
    if !executor.metal_available() {
        assert!(
            std::env::var_os("CARTO_REQUIRE_GPU").is_none_or(|v| v != "1"),
            "Metal required"
        );
        eprintln!("skipped tint/mask backend identity test: no Metal device");
        return;
    }
    let c = TerrainReadControl::new(BUDGET).unwrap();
    let mut dem = Dem(grid());
    let mut lake = Lake {
        revision: 1,
        reads: 0,
    };
    let sensitive = plan(1.);
    assert!(sensitive.requires_canonical_cpu_preparation());
    let original = executor
        .execute_window_with_masks(&sensitive, &mut dem, &mut lake, whole(), &c)
        .unwrap();
    assert_oracle(&original.tile, 1, 1.);
    for n in 1..=6 {
        assert_eq!(backend(&original, n), ActualBackend::Cpu);
    }
    assert_eq!(backend(&original, 7), ActualBackend::Metal);
    lake.revision = 2;
    let changed = executor
        .execute_window_with_masks(&sensitive, &mut dem, &mut lake, whole(), &c)
        .unwrap();
    assert_oracle(&changed.tile, 2, 1.);
    for n in [1, 2, 6] {
        assert_eq!(backend(&changed, n), ActualBackend::Cache);
    }
    for n in [3, 4, 5] {
        assert_eq!(backend(&changed, n), ActualBackend::Cpu);
    }
    assert_eq!(backend(&changed, 7), ActualBackend::Metal);
    drop(changed);
    lake.revision = 1;
    let warm = executor
        .execute_window_with_masks(&sensitive, &mut dem, &mut lake, whole(), &c)
        .unwrap();
    assert_eq!(warm.stats.cache_hits, 7);
    drop(warm);
    let identity = plan(0.);
    assert!(!identity.requires_canonical_cpu_preparation());
    let identity_result = executor
        .execute_window_with_masks(&identity, &mut dem, &mut lake, whole(), &c)
        .unwrap();
    assert_oracle(&identity_result.tile, 1, 0.);
    assert_eq!(backend(&identity_result, 3), ActualBackend::Cache);
    for n in [1, 2, 4, 5, 6, 7] {
        assert_eq!(backend(&identity_result, n), ActualBackend::Metal);
    }
    assert_eq!(lake.reads, 2);
    drop(identity_result);
    // Restoring the sensitive graph must find its earlier CPU-produced ancestors,
    // not the same-node Metal entries from the zero-strength graph.
    let restored = executor
        .execute_window_with_masks(&sensitive, &mut dem, &mut lake, whole(), &c)
        .unwrap();
    assert_eq!(restored.stats.cache_hits, 7);
    assert_eq!(restored.tile.values, original.tile.values);
    assert_eq!(restored.tile.valid, original.tile.valid);
    assert_eq!(restored.tile.filled, original.tile.filled);
    drop(restored);
    drop(original);
    executor.clear_cache();
    assert_eq!(c.used_bytes(), 0);
}
