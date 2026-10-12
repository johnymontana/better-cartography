//! Pinned native provider → generalization → shading/scale integration (#32).
//! Every reported pixel comes from the shared metre-valued provider and executor.
mod terrain_support;
use carto_core::{Crs, terrain::*};
use carto_data::terrain::{
    NativeElevationProvider, PreparedElevationSources, TerrainPrepareRequest, TerrainResolver,
    TerrainSourceRequest, prepare_elevation_sources,
};
use carto_terrain::{
    TerrainReadControl, TerrainReadError,
    executor::{ActualBackend, Backend, CompiledTerrainPlan, TerrainExecutor},
};
use std::path::{Path, PathBuf};
use terrain_support::preprocessing;
const BUDGET: u64 = 128 * 1024 * 1024;
const SHADE_TOLERANCE: f64 = 1e-4;
const ELEVATION_TOLERANCE_M: f64 = 0.002;
fn node(operation: TerrainOperation) -> TerrainNode {
    TerrainNode {
        id: TerrainNodeId::new(),
        enabled: true,
        bypass: None,
        operation,
    }
}
fn single(operation: TerrainOperation) -> TerrainPipeline {
    let n = node(operation);
    TerrainPipeline {
        version: PIPELINE_VERSION,
        output: TerrainInput::Node { id: n.id },
        nodes: vec![n],
    }
}
fn cases() -> Vec<(String, TerrainPipeline, f64)> {
    let mut result = vec![
        (
            "gaussian-elevation".into(),
            single(TerrainOperation::GaussianV1 {
                elevation: TerrainInput::OriginalElevation,
                sigma_m: 45.0,
                truncate_sigma: 3.0,
            }),
            25_000.0,
        ),
        (
            "bilateral-elevation".into(),
            single(TerrainOperation::BilateralV1 {
                elevation: TerrainInput::OriginalElevation,
                spatial_sigma_m: 45.0,
                range_sigma_m: 30.0,
                truncate_sigma: 3.0,
            }),
            25_000.0,
        ),
        (
            "diffusion-elevation".into(),
            single(TerrainOperation::PeronaMalikV1 {
                elevation: TerrainInput::OriginalElevation,
                diffusion_sigma_m: 60.0,
                gradient_threshold: 0.8,
            }),
            25_000.0,
        ),
    ];
    for json in [
        include_str!("../../carto-session/src/terrain/presets/classic-25000-v1.json"),
        include_str!("../../carto-session/src/terrain/presets/classic-500000-v1.json"),
        include_str!("../../carto-session/src/terrain/presets/swiss-25000-v1.json"),
        include_str!("../../carto-session/src/terrain/presets/swiss-500000-v1.json"),
    ] {
        let preset: TerrainPreset = serde_json::from_str(json).unwrap();
        preset.validate().unwrap();
        let mut pipeline = preset.pipeline;
        let TerrainOperation::ShadeToColorV1 { shade } = pipeline.nodes.last().unwrap().operation
        else {
            panic!("preset must end in explicit color conversion")
        };
        pipeline.output = shade; // Compare physical shade before display transfer.
        result.push((preset.id, pipeline, preset.map_scale_denominator));
    }
    result
}
fn scalar(tile: &TerrainTile) -> &[f32] {
    match &tile.values {
        TerrainValues::Elevation(v) | TerrainValues::ScalarShade(v) => v,
        _ => panic!("scalar output expected"),
    }
}
fn whole(grid: &ProcessingGrid) -> GridWindow {
    GridWindow {
        x: 0,
        y: 0,
        width: grid.width as u32,
        height: grid.height as u32,
    }
}
fn prepare(
    path: &Path,
    grid: ProcessingGrid,
    unit: VerticalUnit,
    control: &TerrainReadControl,
) -> PreparedElevationSources {
    let mut source = TerrainSourceRequest::linked(path.to_str().unwrap());
    source.vertical_unit = Some(unit);
    prepare_elevation_sources(
        &TerrainPrepareRequest {
            sources: vec![source],
            grid,
            preprocessing: preprocessing(),
        },
        &TerrainResolver::default(),
        control,
    )
    .unwrap()
}
#[derive(Default)]
struct RegionError {
    valid: u64,
    invalid: u64,
    maximum: f64,
    sum_squared: f64,
}
impl RegionError {
    fn report(&self) -> String {
        format!(
            "valid={} invalid={} max={:.9} rmse={:.9}",
            self.valid,
            self.invalid,
            self.maximum,
            if self.valid == 0 {
                0.0
            } else {
                (self.sum_squared / self.valid as f64).sqrt()
            }
        )
    }
}
fn compare(
    actual: &TerrainTile,
    expected: &TerrainTile,
    tile_size: u32,
    exact: bool,
    regions: &mut [RegionError; 3],
) {
    let elevation = matches!(actual.values, TerrainValues::Elevation(_));
    for row in 0..actual.window.height {
        for col in 0..actual.window.width {
            let x = actual.window.x as u32 + col;
            let y = actual.window.y as u32 + row;
            let i = (row * actual.window.width + col) as usize;
            let j = (y * expected.window.width + x) as usize;
            // Outer rim takes precedence; internal tile boundaries get both
            // adjacent pixels, independent of whether this sample was valid.
            let edge = x == 0
                || y == 0
                || x + 1 == expected.window.width
                || y + 1 == expected.window.height;
            let seam = (x > 0 && x.is_multiple_of(tile_size))
                || (y > 0 && y.is_multiple_of(tile_size))
                || (x + 1 < expected.window.width && (x + 1).is_multiple_of(tile_size))
                || (y + 1 < expected.window.height && (y + 1).is_multiple_of(tile_size));
            let region = &mut regions[if edge {
                2
            } else if seam {
                1
            } else {
                0
            }];
            assert_eq!(actual.valid[i], expected.valid[j], "valid mask at{x},{y}");
            assert_eq!(
                actual.filled[i], expected.filled[j],
                "filled mask at{x},{y}"
            );
            if !actual.valid[i] {
                region.invalid += 1;
                continue;
            }
            let (a, b) = (scalar(actual)[i], scalar(expected)[j]);
            if exact {
                assert_eq!(a.to_bits(), b.to_bits(), "native CPU partition at{x},{y}");
            }
            let error = (f64::from(a) - f64::from(b)).abs();
            assert!(
                error.is_finite()
                    && error
                        <= if elevation {
                            ELEVATION_TOLERANCE_M
                        } else {
                            SHADE_TOLERANCE
                        },
                "native output at{x},{y}: actual={a},expected={b},error={error}"
            );
            region.valid += 1;
            region.maximum = region.maximum.max(error);
            region.sum_squared += error * error;
        }
    }
}
fn tiled_windows(grid: &ProcessingGrid, size: u32) -> Vec<GridWindow> {
    let mut windows = Vec::new();
    for y in (0..grid.height as u32).step_by(size as usize) {
        for x in (0..grid.width as u32).step_by(size as usize) {
            windows.push(GridWindow {
                x: i64::from(x),
                y: i64::from(y),
                width: size.min(grid.width as u32 - x),
                height: size.min(grid.height as u32 - y),
            });
        }
    }
    windows.reverse();
    windows
}
fn fixture_path(name: &str) -> Option<PathBuf> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../testdata/downloads/terrain")
        .join(name);
    if path.exists() {
        return Some(path);
    }
    assert!(
        std::env::var_os("CARTO_REQUIRE_TERRAIN_FIXTURES").is_none_or(|v| v != "1"),
        "required terrain fixture {name} missing; run testdata/terrain/fetch.py --verify all"
    );
    eprintln!(
        "skipped pinned generalization fixture {name}: run testdata/terrain/fetch.py --fetch all"
    );
    None
}

#[test]
fn pinned_alps_and_coast_generalization_presets_preserve_cpu_backend_partition_semantics() {
    let mut gpu = TerrainExecutor::new(Backend::RequireMetal, 0);
    if !gpu.metal_available() {
        assert!(
            std::env::var_os("CARTO_REQUIRE_GPU").is_none_or(|v| v != "1"),
            "Metal required: {:?}",
            gpu.metal_unavailable_reason()
        );
        eprintln!("skipped pinned generalization CPU/Metal parity: no Metal device");
        return;
    }
    for (name, hash, epsg, center) in [
        (
            "alps-mattertal.tif",
            "0ee8f04da39053d213332b5f4762e4ac319069af7690c790e768f7d03c94a27e",
            2056,
            [2_610_231.674_980_7, 1_112_622.393_979_41],
        ),
        (
            "coast-somme.tif",
            "543227ec9bfdd0706d1162f3c7c6b462399cc57434be57f14d2b14c10e8c5e24",
            32631,
            [400_516.640_577_58, 5_559_449.833_407],
        ),
    ] {
        let Some(path) = fixture_path(name) else {
            continue;
        };
        let control = TerrainReadControl::new(BUDGET).unwrap();
        let grid = ProcessingGrid {
            crs: Crs::Epsg { code: epsg },
            origin: [center[0] - 64.5 * 30.0, center[1] + 65.5 * 30.0],
            resolution_m: 30.0,
            width: 129,
            height: 131,
        };
        let prepared = prepare(&path, grid.clone(), VerticalUnit::Metres, &control);
        assert_eq!(
            prepared.sources()[0].source.revision,
            Some(SourceRevision::Sha256 { value: hash.into() }),
            "{name} fixture hash changed"
        );
        let mut native = NativeElevationProvider::open(&prepared, &control).unwrap();
        for (algorithm, pipeline, scale) in cases() {
            let plan = CompiledTerrainPlan::procedural_with_scale(
                &pipeline,
                &grid,
                TerrainQuality::Final,
                hash,
                scale,
            )
            .unwrap();
            let reference = TerrainExecutor::new(Backend::Cpu, 0)
                .execute_window(&plan, &mut native, whole(&grid), &control)
                .unwrap();
            assert!(
                reference.tile.valid.iter().filter(|&&v| v).count() > 5_000,
                "{name}/{algorithm}: no substantial valid comparison"
            );
            if matches!(reference.tile.values, TerrainValues::ScalarShade(_)) {
                write_evidence(
                    name,
                    hash,
                    &algorithm,
                    &pipeline,
                    scale,
                    &grid,
                    &reference.tile,
                );
            }
            // The coastal DEM has valid zero sea-level samples. Smoothing can
            // produce tiny nonzero heights outside HornV1's frozen Metal
            // precision admission. Keep that refusal: these coastal *graphs*
            // test explicit Auto fallback, separately from strict Metal filter
            // acceptance above and all strict Metal Alps graphs.
            let coastal_shade = name == "coast-somme.tif"
                && matches!(reference.tile.values, TerrainValues::ScalarShade(_));
            if coastal_shade && algorithm == "classic-generalization-v1-25000" {
                let failure = gpu
                    .execute_window(&plan, &mut native, whole(&grid), &control)
                    .err()
                    .expect("tiny coastal heights must retain strict Horn Metal refusal");
                assert!(
                    matches!(failure, TerrainReadError::InvalidConfiguration(ref message)
                    if message.contains("physical Horn V1 exceeds admitted Metal precision range")),
                    "unexpected native refusal: {failure}"
                );
            }
            let mut auto = TerrainExecutor::new(Backend::Auto, 0);
            let accelerated = if coastal_shade { &mut auto } else { &mut gpu };
            let accelerated_full = accelerated
                .execute_window(&plan, &mut native, whole(&grid), &control)
                .unwrap();
            if coastal_shade {
                if algorithm == "classic-generalization-v1-25000" {
                    assert!(accelerated_full.stats.nodes.iter().any(|n| {
                        n.backend == ActualBackend::Cpu
                            && n.fallback.as_deref().is_some_and(|reason| {
                                reason.contains(
                                    "physical Horn V1 exceeds admitted Metal precision range",
                                )
                            })
                    }));
                }
                assert!(
                    accelerated_full
                        .stats
                        .nodes
                        .iter()
                        .any(|n| n.backend == ActualBackend::Metal)
                );
            } else {
                assert!(
                    accelerated_full
                        .stats
                        .nodes
                        .iter()
                        .all(|n| n.backend == ActualBackend::Metal)
                );
            }
            let mut whole_regions = std::array::from_fn(|_| RegionError::default());
            compare(
                &accelerated_full.tile,
                &reference.tile,
                31,
                false,
                &mut whole_regions,
            );
            let mut cpu_regions = std::array::from_fn(|_| RegionError::default());
            let mut gpu_regions = std::array::from_fn(|_| RegionError::default());
            let mut cpu = TerrainExecutor::new(Backend::Cpu, 256 * 1024);
            for size in [31, 64, 127] {
                for window in tiled_windows(&grid, size) {
                    let result = cpu
                        .execute_window(&plan, &mut native, window, &control)
                        .unwrap();
                    compare(&result.tile, &reference.tile, size, true, &mut cpu_regions);
                    drop(result);
                    let result = accelerated
                        .execute_window(&plan, &mut native, window, &control)
                        .unwrap();
                    if !coastal_shade {
                        assert!(
                            result
                                .stats
                                .nodes
                                .iter()
                                .all(|n| n.backend == ActualBackend::Metal),
                            "{name}/{algorithm}: backend fallback is not actual Metal acceptance"
                        );
                    }
                    compare(&result.tile, &reference.tile, size, false, &mut gpu_regions);
                    let mut partition_regions = std::array::from_fn(|_| RegionError::default());
                    // Auto admission is window-dependent: an all-land tile can
                    // use Metal while the full window needs CPU for sea-level
                    // samples. Demand exact masks and the unchanged numerical
                    // gate there, not same-backend bits across different paths.
                    compare(
                        &result.tile,
                        &accelerated_full.tile,
                        size,
                        !coastal_shade,
                        &mut partition_regions,
                    );
                }
            }
            assert!(gpu_regions[0].valid > 5_000 && gpu_regions[1].valid > 100);
            assert!(
                gpu_regions[2].invalid > 0 && gpu_regions[2].valid == 0,
                "strict global-edge validity changed"
            );
            for (region, stats) in ["interior", "seam", "outer"].into_iter().zip(gpu_regions) {
                eprintln!(
                    "native-generalization {name} {algorithm} {} {region}: {}",
                    if coastal_shade {
                        "Auto-with-admission"
                    } else {
                        "RequireMetal"
                    },
                    stats.report()
                );
            }
        }
        gpu.clear_cache();
        drop(native);
        drop(prepared);
        assert_eq!(control.used_bytes(), 0);
    }
}

fn write_evidence(
    name: &str,
    hash: &str,
    algorithm: &str,
    pipeline: &TerrainPipeline,
    scale: f64,
    grid: &ProcessingGrid,
    tile: &TerrainTile,
) {
    let Some(directory) = std::env::var_os("CARTO_GENERALIZATION_OUTPUT_DIR") else {
        return;
    };
    let directory = PathBuf::from(directory);
    std::fs::create_dir_all(&directory).unwrap();
    let stem = format!("{}-{algorithm}", name.trim_end_matches(".tif"));
    let mut rgba = Vec::with_capacity(tile.valid.len() * 4);
    for (&value, &valid) in scalar(tile).iter().zip(&tile.valid) {
        let linear = f64::from(value).clamp(0.0, 1.0);
        let srgb = if linear <= 0.0031308 {
            12.92 * linear
        } else {
            1.055 * linear.powf(1.0 / 2.4) - 0.055
        };
        let grey = (srgb * 255.0).round() as u8;
        rgba.extend_from_slice(&[grey, grey, grey, if valid { 255 } else { 0 }]);
    }
    let file = std::fs::File::create(directory.join(format!("{stem}.png"))).unwrap();
    let mut encoder = png::Encoder::new(file, tile.window.width, tile.window.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .write_header()
        .unwrap()
        .write_image_data(&rgba)
        .unwrap();
    let recipe = serde_json::json!({"source_fixture":name,"source_sha256":hash,"source_attribution_manifest":"testdata/terrain/sources.json","processing_grid":grid,"pipeline":pipeline,"map_scale_denominator":scale,"backend":"cpu","quality":"final","display_transfer":"linear grayscale to sRGB, invalid pixels transparent","purpose":"algorithm comparison; not map canvas/export or cartographer acceptance"});
    std::fs::write(
        directory.join(format!("{stem}.json")),
        serde_json::to_vec_pretty(&recipe).unwrap(),
    )
    .unwrap();
}
