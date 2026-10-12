//! #31 native preparation → physical fields/shade integration. No source units,
//! warping or nodata conversion are reimplemented here; expectations come from
//! the independent #310 analytical fixtures. Real windows remain hash pinned.
mod terrain_support;

use carto_core::{Crs, terrain::*};
use carto_data::terrain::{
    NativeElevationProvider, PreparedElevationSources, TerrainPrepareRequest, TerrainResolver,
    TerrainSourceRequest, prepare_elevation_sources,
};
use carto_terrain::{
    ElevationProvider, TerrainReadControl,
    executor::{ActualBackend, Backend, CompiledTerrainPlan, TerrainExecutor},
};
use carto_testkit::terrain::{DemFixture, FixtureId, fixture, plane_shade};
use gdal::{DriverManager, raster::Buffer, spatial_ref::SpatialRef};
use std::path::{Path, PathBuf};
use terrain_support::preprocessing;

const BUDGET: u64 = 128 * 1024 * 1024;
const SHADE_TOLERANCE: f64 = 1e-4;
const DEGREE_TOLERANCE: f64 = 1e-4;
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
fn classic() -> TerrainOperation {
    TerrainOperation::Classic {
        elevation: TerrainInput::OriginalElevation,
        algorithm: ClassicAlgorithm::HornLambertV1,
        azimuth_deg: 315.0,
        altitude_deg: 45.0,
        z_factor: 1.0,
    }
}
fn mark() -> TerrainOperation {
    TerrainOperation::Multidirectional {
        elevation: TerrainInput::OriginalElevation,
        algorithm: MultidirectionalAlgorithm::MarkV1,
        altitude_deg: 45.0,
        z_factor: 1.0,
    }
}
fn cases() -> Vec<(&'static str, TerrainPipeline)> {
    let a = node(classic());
    let b = node(mark());
    let blend = node(TerrainOperation::CombineShadeV1 {
        inputs: vec![
            WeightedShade {
                input: TerrainInput::Node { id: a.id },
                weight: 1.0,
            },
            WeightedShade {
                input: TerrainInput::Node { id: b.id },
                weight: 3.0,
            },
        ],
    });
    vec![
        ("classic", single(classic())),
        ("mark", single(mark())),
        (
            "slope",
            single(TerrainOperation::SlopeDegreesV1 {
                elevation: TerrainInput::OriginalElevation,
            }),
        ),
        (
            "aspect",
            single(TerrainOperation::AspectDegreesV1 {
                elevation: TerrainInput::OriginalElevation,
            }),
        ),
        (
            "combine",
            TerrainPipeline {
                version: PIPELINE_VERSION,
                output: TerrainInput::Node { id: blend.id },
                nodes: vec![a, b, blend],
            },
        ),
    ]
}
fn scalar(tile: &TerrainTile) -> &[f32] {
    match &tile.values {
        TerrainValues::Elevation(v)
        | TerrainValues::ScalarShade(v)
        | TerrainValues::SlopeDegrees(v)
        | TerrainValues::AspectDegrees(v) => v,
        other => panic!("unexpected analytical output {other:?}"),
    }
}
fn near(actual: f64, expected: f64, tolerance: f64, context: &str) {
    assert!(
        actual.is_finite() && (actual - expected).abs() <= tolerance,
        "{context}: actual={actual} expected={expected} tolerance={tolerance}"
    );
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
fn write_fixture(path: &Path, fixture: &DemFixture) {
    let mut dataset = DriverManager::get_driver_by_name("GTiff")
        .unwrap()
        .create_with_band_type::<f32, _>(path, fixture.raw.width, fixture.raw.height, 1)
        .unwrap();
    dataset
        .set_spatial_ref(&SpatialRef::from_definition(fixture.metadata.crs).unwrap())
        .unwrap();
    dataset.set_geo_transform(&fixture.metadata.affine).unwrap();
    let mut band = dataset.rasterband(1).unwrap();
    band.set_no_data_value(Some(fixture.metadata.raw_nodata.into()))
        .unwrap();
    band.set_scale(fixture.metadata.band_scale).unwrap();
    band.set_offset(fixture.metadata.band_offset).unwrap();
    band.write(
        (0, 0),
        (fixture.raw.width, fixture.raw.height),
        &mut Buffer::new(
            (fixture.raw.width, fixture.raw.height),
            fixture.raw.values.clone(),
        ),
    )
    .unwrap();
    dataset.close().unwrap();
}

#[test]
fn native_units_scale_rotated_and_nonsquare_sources_share_one_physical_shading_grid() {
    let directory = tempfile::tempdir().unwrap();
    for id in [
        FixtureId::Feet,
        FixtureId::ScaleOffset,
        FixtureId::RotatedPixels,
        FixtureId::NonSquarePixels,
        FixtureId::Coastline,
    ] {
        let source = fixture(id);
        let path = directory.path().join(format!("{}.tif", id.name()));
        write_fixture(&path, &source);
        let center = source
            .metadata
            .centre(source.raw.width / 2, source.raw.height / 2);
        // Keep mapped footprint widths <=1 source pixel, even on the rotated
        // grid. The #29 widened anti-alias kernel is normalized but is not an
        // exact linear interpolant when minifying (10m rotated width is1.4).
        // This test isolates units/CRS/centre alignment and analytical shading;
        // it does not assume an unpromised minification first-moment contract.
        let grid = ProcessingGrid {
            crs: Crs::Epsg { code: 2056 },
            origin: [center[0] - 12.5, center[1] + 12.5],
            resolution_m: 5.0,
            width: 5,
            height: 5,
        };
        let control = TerrainReadControl::new(BUDGET).unwrap();
        let unit = match source.metadata.vertical_unit {
            carto_testkit::terrain::VerticalUnit::Metres => VerticalUnit::Metres,
            carto_testkit::terrain::VerticalUnit::InternationalFeet => {
                VerticalUnit::InternationalFeet
            }
        };
        let prepared = prepare(&path, grid.clone(), unit, &control);
        let mut provider = NativeElevationProvider::open(&prepared, &control).unwrap();
        assert_eq!(provider.grid(), &grid, "{} grid changed", id.name());
        let elevations = provider.read(whole(&grid), &control).unwrap();
        let (east, north) = if id == FixtureId::Coastline {
            (0.25_f64, 0.0_f64)
        } else {
            (0.5_f64, -0.25_f64)
        };
        let offset = if id == FixtureId::Coastline {
            0.0
        } else {
            100.0
        };
        for row in 0..5 {
            for col in 0..5 {
                let i = row * 5 + col;
                // Independent pixel-corner→centre geometry, not grid.center().
                let x = grid.origin[0] + (col as f64 + 0.5) * 5.0;
                let y = grid.origin[1] - (row as f64 + 0.5) * 5.0;
                let expected = offset + east * (x - 2_600_000.0) + north * (y - 1_200_000.0);
                assert!(elevations.valid[i], "{} provider cell {i}", id.name());
                near(scalar(&elevations)[i].into(), expected, 2e-4, id.name());
            }
        }
        drop(elevations);
        let center_window = GridWindow {
            x: 2,
            y: 2,
            width: 1,
            height: 1,
        };
        for (operation, expected, tolerance) in [
            (
                classic(),
                plane_shade(east, north, 315.0, 45.0),
                SHADE_TOLERANCE,
            ),
            (
                TerrainOperation::SlopeDegreesV1 {
                    elevation: TerrainInput::OriginalElevation,
                },
                east.hypot(north).atan().to_degrees(),
                DEGREE_TOLERANCE,
            ),
            (
                TerrainOperation::AspectDegreesV1 {
                    elevation: TerrainInput::OriginalElevation,
                },
                (-east).atan2(-north).to_degrees().rem_euclid(360.0),
                DEGREE_TOLERANCE,
            ),
        ] {
            let pipeline = single(operation);
            let plan =
                CompiledTerrainPlan::procedural(&pipeline, &grid, TerrainQuality::Final, id.name())
                    .unwrap();
            let result = TerrainExecutor::new(Backend::Cpu, 0)
                .execute_window(&plan, &mut provider, center_window, &control)
                .unwrap();
            assert!(result.tile.valid[0] && !result.tile.filled[0]);
            near(
                scalar(&result.tile)[0].into(),
                expected,
                tolerance,
                id.name(),
            );
        }
        drop(provider);
        drop(prepared);
        assert_eq!(control.used_bytes(), 0);
    }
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
    let circular = matches!(actual.values, TerrainValues::AspectDegrees(_));
    let degrees = circular || matches!(actual.values, TerrainValues::SlopeDegrees(_));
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
            let mut error = (f64::from(a) - f64::from(b)).abs();
            if circular {
                error = error.rem_euclid(360.0).min(360.0 - error.rem_euclid(360.0));
            }
            assert!(
                error.is_finite()
                    && error
                        <= if degrees {
                            DEGREE_TOLERANCE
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
    eprintln!("skipped pinned shading fixture {name}: run testdata/terrain/fetch.py --fetch all");
    None
}

#[test]
fn pinned_alps_and_coast_shading_and_degree_fields_have_no_native_or_metal_tile_seams() {
    let mut gpu = TerrainExecutor::new(Backend::RequireMetal, 0);
    if !gpu.metal_available() {
        assert!(
            std::env::var_os("CARTO_REQUIRE_GPU").is_none_or(|v| v != "1"),
            "Metal required: {:?}",
            gpu.metal_unavailable_reason()
        );
        eprintln!("skipped pinned shading CPU/Metal parity: no Metal device");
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
        for (algorithm, pipeline) in cases() {
            let plan =
                CompiledTerrainPlan::procedural(&pipeline, &grid, TerrainQuality::Final, hash)
                    .unwrap();
            let reference = TerrainExecutor::new(Backend::Cpu, 0)
                .execute_window(&plan, &mut native, whole(&grid), &control)
                .unwrap();
            assert!(
                reference.tile.valid.iter().filter(|&&v| v).count() > 5_000,
                "{name}/{algorithm}: no substantial valid comparison"
            );
            let mut cpu_regions = std::array::from_fn(|_| RegionError::default());
            let mut gpu_regions = std::array::from_fn(|_| RegionError::default());
            let mut cpu = TerrainExecutor::new(Backend::Cpu, 256 * 1024);
            for size in [64, 127, 256, 513] {
                for window in tiled_windows(&grid, size) {
                    let result = cpu
                        .execute_window(&plan, &mut native, window, &control)
                        .unwrap();
                    compare(&result.tile, &reference.tile, size, true, &mut cpu_regions);
                    drop(result);
                    let result = gpu
                        .execute_window(&plan, &mut native, window, &control)
                        .unwrap();
                    assert!(
                        result
                            .stats
                            .nodes
                            .iter()
                            .all(|n| n.backend == ActualBackend::Metal),
                        "{name}/{algorithm}: backend fallback is not actual Metal acceptance"
                    );
                    compare(&result.tile, &reference.tile, size, false, &mut gpu_regions);
                }
            }
            assert!(gpu_regions[0].valid > 5_000 && gpu_regions[1].valid > 100);
            assert!(
                gpu_regions[2].invalid > 0 && gpu_regions[2].valid == 0,
                "strict global-edge validity changed"
            );
            for (region, stats) in ["interior", "seam", "outer"].into_iter().zip(gpu_regions) {
                eprintln!(
                    "native-shading {name} {algorithm} {region}: {}",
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
