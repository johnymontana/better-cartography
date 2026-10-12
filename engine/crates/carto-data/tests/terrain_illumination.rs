//! Pinned native DEM -> local light/sky view. CPU/GPU agreement is a parity
//! check; the independent plane/ridge/annulus equations live in illumination_quality.
//! This file does not establish visual acceptance, export quality or performance.
mod terrain_support;

use carto_core::{Crs, terrain::*};
use carto_data::terrain::{
    NativeElevationProvider, TerrainPrepareRequest, TerrainResolver, prepare_elevation_sources,
};
use carto_terrain::{
    TerrainReadControl, TerrainReadError,
    executor::{ActualBackend, Backend, CompiledTerrainPlan, TerrainExecution, TerrainExecutor},
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, path::PathBuf};

const BUDGET: u64 = 128 * 1024 * 1024;
const TOLERANCE: f64 = 1e-4;
const WIDTH: u32 = 97;
const HEIGHT: u32 = 91;
const CLASSIC: &str =
    include_str!("../../../../testdata/terrain/illumination-reference/classic.json");
const LOCAL: &str = include_str!("../../../../testdata/terrain/illumination-reference/local.json");
const SKY: &str = include_str!("../../../../testdata/terrain/illumination-reference/sky.json");

#[derive(Default, Debug, Serialize)]
struct Evidence {
    max_error: [f64; 3], // interior, internal partition seam, outer grid edge
    valid: [usize; 3],
    invalid: [usize; 3],
    metal_windows: usize,
    cpu_fallback_windows: usize,
    reasons: BTreeSet<String>,
}
fn region(x: u32, y: u32, size: u32) -> usize {
    if x == 0 || y == 0 || x + 1 == WIDTH || y + 1 == HEIGHT {
        2
    } else if x % size <= 1 || y % size <= 1 || x % size + 1 == size || y % size + 1 == size {
        1
    } else {
        0
    }
}
fn shade(tile: &TerrainTile) -> &[f32] {
    let TerrainValues::ScalarShade(values) = &tile.values else {
        panic!("expected scalar shade, got {:?}", tile.values)
    };
    values
}
fn compare(
    reference: &TerrainTile,
    actual: &TerrainTile,
    exact: bool,
    size: u32,
    evidence: &mut Evidence,
) {
    let (expected, values) = (shade(reference), shade(actual));
    for y in 0..actual.window.height {
        for x in 0..actual.window.width {
            let gx = actual.window.x as u32 + x;
            let gy = actual.window.y as u32 + y;
            let a = ((gy - reference.window.y as u32) * reference.window.width + gx
                - reference.window.x as u32) as usize;
            let b = (y * actual.window.width + x) as usize;
            let r = region(gx, gy, size);
            assert_eq!(reference.valid[a], actual.valid[b], "validity {gx},{gy}");
            assert_eq!(
                reference.filled[a], actual.filled[b],
                "provenance {gx},{gy}"
            );
            if !actual.valid[b] {
                evidence.invalid[r] += 1;
                continue;
            }
            evidence.valid[r] += 1;
            assert!(values[b].is_finite() && (0.0..=1.0).contains(&values[b]));
            if exact {
                assert_eq!(
                    expected[a].to_bits(),
                    values[b].to_bits(),
                    "partition {gx},{gy}"
                );
            }
            let error = (f64::from(expected[a]) - f64::from(values[b])).abs();
            assert!(error <= TOLERANCE, "CPU/Metal error {error} at {gx},{gy}");
            evidence.max_error[r] = evidence.max_error[r].max(error);
        }
    }
}
fn backend(result: &TerrainExecution) -> ActualBackend {
    assert_eq!(result.stats.nodes.len(), 1);
    assert_eq!(result.stats.cache_hits, 0);
    result.stats.nodes[0].backend
}
fn admission_reason(error: &TerrainReadError) -> &str {
    let TerrainReadError::InvalidConfiguration(message) = error else {
        panic!("unexpected non-admission failure: {error}")
    };
    let reason = message
        .strip_prefix("required Metal execution failed: ")
        .unwrap_or_else(|| panic!("unexpected pre-execution failure: {message}"));
    // Do not let an allocation, provider, command, or new implementation bug
    // become an accepted coastal fallback merely because Auto can run CPU.
    assert!(
        reason == "illumination samples require CPU outside the normal physical-Horn range"
            || reason == "local light height exponent span exceeds exact Metal integer conversion"
            || reason
                == "local light curvature support exceeds the exact Metal integer accumulator"
            || reason == "local light tensor conditioning requires canonical CPU precision"
            || reason == "local light Metal error bound exceeds the normalized parity budget"
            || reason
                == "sky-view interpolation/height spacing exceeds the Metal normalized error budget; use CPU",
        "unrecognized admission failure: {reason}"
    );
    reason
}
fn execute_native(
    plan: &CompiledTerrainPlan,
    provider: &mut NativeElevationProvider,
    window: GridWindow,
    control: &TerrainReadControl,
    engines: &mut [TerrainExecutor; 2],
    require_admitted: bool,
    evidence: &mut Evidence,
) -> TerrainExecution {
    match engines[0].execute_window(plan, provider, window, control) {
        Ok(result) => {
            assert_eq!(backend(&result), ActualBackend::Metal);
            assert!(result.stats.nodes[0].fallback.is_none());
            evidence.metal_windows += 1;
            let automatic = engines[1]
                .execute_window(plan, provider, window, control)
                .unwrap();
            assert_eq!(backend(&automatic), ActualBackend::Metal);
            assert!(automatic.stats.nodes[0].fallback.is_none());
            compare(
                &result.tile,
                &automatic.tile,
                true,
                WIDTH,
                &mut Evidence::default(),
            );
            result
        }
        Err(error) => {
            let reason = admission_reason(&error);
            assert!(
                !require_admitted,
                "pinned Alps recipe must execute Metal: {error}"
            );
            let result = engines[1]
                .execute_window(plan, provider, window, control)
                .unwrap();
            assert_eq!(backend(&result), ActualBackend::Cpu);
            assert_eq!(result.stats.nodes[0].fallback.as_deref(), Some(reason));
            evidence.cpu_fallback_windows += 1;
            evidence.reasons.insert(reason.to_owned());
            result
        }
    }
}
fn pinned_fixture(name: &str, hash: &str, epsg: u32, center: [f64; 2], require_admitted: bool) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../testdata/downloads/terrain")
        .join(name);
    if !path.exists() {
        assert!(
            std::env::var_os("CARTO_REQUIRE_TERRAIN_FIXTURES").is_none_or(|v| v != "1"),
            "required pinned fixture {name} missing"
        );
        eprintln!("skipped #312 {name}: run testdata/terrain/fetch.py --fetch all");
        return;
    }
    let mut engines = [
        TerrainExecutor::new(Backend::RequireMetal, 0),
        TerrainExecutor::new(Backend::Auto, 0),
    ];
    if !engines[0].metal_available() {
        assert!(
            std::env::var_os("CARTO_REQUIRE_GPU").is_none_or(|v| v != "1"),
            "Metal required: {:?}",
            engines[0].metal_unavailable_reason()
        );
        eprintln!("skipped #312 pinned parity: no Metal device");
        return;
    }
    let source_before = std::fs::read(&path).unwrap();
    let control = TerrainReadControl::new(BUDGET).unwrap();
    let grid = ProcessingGrid {
        crs: Crs::Epsg { code: epsg },
        origin: [
            center[0] - f64::from(WIDTH) * 15.,
            center[1] + f64::from(HEIGHT) * 15.,
        ],
        resolution_m: 30.,
        width: WIDTH.into(),
        height: HEIGHT.into(),
    };
    let prepared = prepare_elevation_sources(
        &TerrainPrepareRequest {
            sources: vec![terrain_support::request(&path)],
            grid: grid.clone(),
            preprocessing: terrain_support::preprocessing(),
        },
        &TerrainResolver::default(),
        &control,
    )
    .unwrap();
    assert_eq!(
        prepared.sources()[0].source.revision,
        Some(SourceRevision::Sha256 { value: hash.into() })
    );
    let whole = GridWindow {
        x: 0,
        y: 0,
        width: WIDTH,
        height: HEIGHT,
    };
    let mut cpu = TerrainExecutor::new(Backend::Cpu, 0);
    // Opt-in images are CPU comparison artifacts, not visual test oracles.
    // The baseline uses the same prepared source/grid as both new operators.
    if std::env::var_os("CARTO_ILLUMINATION_OUTPUT_DIR").is_some() {
        let baseline: TerrainPipeline = serde_json::from_str(CLASSIC).unwrap();
        let plan =
            CompiledTerrainPlan::procedural(&baseline, &grid, TerrainQuality::Final, hash).unwrap();
        let mut provider = NativeElevationProvider::open(&prepared, &control).unwrap();
        let result = cpu
            .execute_window(&plan, &mut provider, whole, &control)
            .unwrap();
        save_comparison(
            (name, hash),
            "classic",
            TerrainQuality::Final,
            &baseline,
            &grid,
            &result,
            None,
        );
    }
    for (recipe, json) in [("local", LOCAL), ("sky", SKY)] {
        let pipeline: TerrainPipeline = serde_json::from_str(json).unwrap();
        for quality in [TerrainQuality::Preview, TerrainQuality::Final] {
            // A fresh provider establishes that previously decoded windows are
            // not necessary for this recipe/quality to be deterministic.
            let mut provider = NativeElevationProvider::open(&prepared, &control).unwrap();
            let plan = CompiledTerrainPlan::procedural(&pipeline, &grid, quality, hash).unwrap();
            let full_cpu = cpu
                .execute_window(&plan, &mut provider, whole, &control)
                .unwrap();
            assert!(
                full_cpu.tile.valid.iter().filter(|&&v| v).count() > 3_000,
                "fixture must exercise a substantial valid interior"
            );
            assert!(
                full_cpu.tile.valid.iter().any(|&v| !v),
                "strict global-edge mask"
            );
            assert!(
                full_cpu.tile.filled.iter().all(|&v| !v),
                "no void fill requested"
            );
            let mut evidence = Evidence::default();
            let full_native = execute_native(
                &plan,
                &mut provider,
                whole,
                &control,
                &mut engines,
                require_admitted,
                &mut evidence,
            );
            compare(
                &full_cpu.tile,
                &full_native.tile,
                backend(&full_native) == ActualBackend::Cpu,
                WIDTH,
                &mut evidence,
            );
            for size in [31_u32, 64, 127] {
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
                for window in windows.into_iter().rev() {
                    let tile_cpu = cpu
                        .execute_window(&plan, &mut provider, window, &control)
                        .unwrap();
                    compare(
                        &full_cpu.tile,
                        &tile_cpu.tile,
                        true,
                        size,
                        &mut Evidence::default(),
                    );
                    let tile_native = execute_native(
                        &plan,
                        &mut provider,
                        window,
                        &control,
                        &mut engines,
                        require_admitted,
                        &mut evidence,
                    );
                    compare(
                        &tile_cpu.tile,
                        &tile_native.tile,
                        backend(&tile_native) == ActualBackend::Cpu,
                        size,
                        &mut evidence,
                    );
                    // A full-window fallback may coexist with a small admitted
                    // tile. Exact same-backend identity applies only when both
                    // windows actually used the same producer.
                    if backend(&full_native) == backend(&tile_native) {
                        compare(
                            &full_native.tile,
                            &tile_native.tile,
                            true,
                            size,
                            &mut Evidence::default(),
                        );
                    }
                }
            }
            eprintln!(
                "#312 pinned fixture={name} sha256={hash} recipe={recipe} quality={quality:?} grid=97x91@30m tolerance={TOLERANCE} evidence={evidence:?} peak_terrain_bytes={}",
                control.peak_bytes()
            );
            if require_admitted {
                assert_eq!(evidence.cpu_fallback_windows, 0);
            }
            save_comparison(
                (name, hash),
                recipe,
                quality,
                &pipeline,
                &grid,
                &full_cpu,
                Some(&evidence),
            );
            assert!(control.peak_bytes() <= BUDGET);
        }
    }
    assert_eq!(
        std::fs::read(path).unwrap(),
        source_before,
        "source was mutated"
    );
    drop(cpu);
    drop(engines);
    drop(prepared);
    assert_eq!(control.used_bytes(), 0, "all job leases released");
}
#[test]
fn pinned_mattertal_local_light_and_sky_are_actual_metal_and_partition_invariant() {
    pinned_fixture(
        "alps-mattertal.tif",
        "0ee8f04da39053d213332b5f4762e4ac319069af7690c790e768f7d03c94a27e",
        2056,
        [2_610_231.674_980_7, 1_112_622.393_979_41],
        true,
    );
}
#[test]
fn pinned_somme_local_light_and_sky_report_precision_refusal_without_weakening_parity() {
    pinned_fixture(
        "coast-somme.tif",
        "543227ec9bfdd0706d1162f3c7c6b462399cc57434be57f14d2b14c10e8c5e24",
        32631,
        [400_516.640_577_58, 5_559_449.833_407],
        false,
    );
}

fn save_comparison(
    fixture: (&str, &str),
    recipe: &str,
    quality: TerrainQuality,
    pipeline: &TerrainPipeline,
    grid: &ProcessingGrid,
    execution: &TerrainExecution,
    evidence: Option<&Evidence>,
) {
    let Some(directory) = std::env::var_os("CARTO_ILLUMINATION_OUTPUT_DIR") else {
        return;
    };
    let directory = PathBuf::from(directory);
    std::fs::create_dir_all(&directory).unwrap();
    let quality_name = match quality {
        TerrainQuality::Preview => "preview",
        TerrainQuality::Final => "final",
    };
    let stem = format!(
        "{}-{recipe}-{quality_name}",
        fixture.0.trim_end_matches(".tif")
    );
    let mut rgba = Vec::with_capacity(execution.tile.valid.len() * 4);
    let mut float_digest = Sha256::new();
    for (&value, &valid) in shade(&execution.tile).iter().zip(&execution.tile.valid) {
        float_digest.update(value.to_le_bytes());
        float_digest.update([u8::from(valid)]);
        if !valid {
            rgba.extend_from_slice(&[0; 4]);
            continue;
        }
        assert!(value.is_finite() && (0.0..=1.0).contains(&value));
        let linear = f64::from(value);
        let srgb = if linear <= 0.0031308 {
            12.92 * linear
        } else {
            1.055 * linear.powf(1.0 / 2.4) - 0.055
        };
        let grey = (srgb * 255.).round() as u8;
        rgba.extend_from_slice(&[grey, grey, grey, 255]);
    }
    let png_path = directory.join(format!("{stem}.png"));
    let mut encoder = png::Encoder::new(std::fs::File::create(&png_path).unwrap(), WIDTH, HEIGHT);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .write_header()
        .unwrap()
        .write_image_data(&rgba)
        .unwrap();
    let record = serde_json::json!({
        "source_fixture":fixture.0, "source_sha256":fixture.1,
        "source_attribution_manifest":"testdata/terrain/sources.json",
        "processing_grid":grid, "pipeline":pipeline, "quality":quality_name,
        "rendered_backend":"cpu", "execution_stats":execution.stats,
        "parity_evidence":evidence, "parity_tolerance":TOLERANCE,
        "float_and_valid_sha256":format!("{:x}",float_digest.finalize()),
        "png_sha256":format!("{:x}",Sha256::digest(std::fs::read(&png_path).unwrap())),
        "display_transfer":"linear grayscale to sRGB; invalid pixels canonical transparent black",
        "purpose":"algorithm comparison only; not map canvas/export or cartographer acceptance"
    });
    std::fs::write(
        directory.join(format!("{stem}.json")),
        serde_json::to_vec_pretty(&record).unwrap(),
    )
    .unwrap();
}
