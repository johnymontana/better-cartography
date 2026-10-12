use carto_core::{Crs, terrain::*};
use carto_session::{terrain::*, terrain_execution::*};
use carto_terrain::{
    HillshadeParams,
    executor::{ActualBackend, benchmark::classic_pipeline},
};
use gdal::{DriverManager, raster::Buffer, spatial_ref::SpatialRef};
use std::path::{Path, PathBuf};
fn prepare(
    path: &Path,
    grid: ProcessingGrid,
    control: &TerrainReadControl,
) -> PreparedElevationSources {
    let mut source = TerrainSourceRequest::linked(path.to_str().unwrap());
    source.vertical_unit = Some(VerticalUnit::Metres);
    prepare_elevation_sources(
        &TerrainPrepareRequest {
            sources: vec![source],
            grid,
            preprocessing: TerrainPreprocessing {
                resampling: TerrainResampling::FootprintCubicV1(FootprintCubicV1 {
                    max_axis_samples: 256,
                    max_contributors: 65536,
                    max_stencil_residual_px: 0.01,
                }),
                void_fill: None,
            },
        },
        &TerrainResolver::default(),
        control,
    )
    .unwrap()
}
#[test]
fn prepared_native_tiff_executes_without_publishing_a_document() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("dem.tif");
    let mut ds = DriverManager::get_driver_by_name("GTiff")
        .unwrap()
        .create_with_band_type::<f32, _>(&path, 32, 32, 1)
        .unwrap();
    ds.set_spatial_ref(&SpatialRef::from_epsg(2056).unwrap())
        .unwrap();
    ds.set_geo_transform(&[2600000.0, 10.0, 0.0, 1200000.0, 0.0, -10.0])
        .unwrap();
    ds.rasterband(1)
        .unwrap()
        .write(
            (0, 0),
            (32, 32),
            &mut Buffer::new((32, 32), vec![-5.0; 1024]),
        )
        .unwrap();
    ds.close().unwrap();
    let original = std::fs::read(&path).unwrap();
    let control = TerrainReadControl::new(32 * 1024 * 1024).unwrap();
    let grid = ProcessingGrid {
        crs: Crs::Epsg { code: 2056 },
        origin: [2600020.0, 1199980.0],
        resolution_m: 10.0,
        width: 24,
        height: 24,
    };
    let prepared = prepare(&path, grid, &control);
    let pipeline = classic_pipeline(HillshadeParams::default(), true);
    let plan =
        compile_prepared(&prepared, pipeline.clone(), 25000.0, TerrainQuality::Final).unwrap();
    let changed_scale =
        compile_prepared(&prepared, pipeline, 50000.0, TerrainQuality::Final).unwrap();
    assert_ne!(plan.identity(), changed_scale.identity());
    // Full document identity retains scale intent, but Classic has no scale
    // parameter: changing scale must not discard its unaffected numeric cache.
    {
        let mut provider = NativeElevationProvider::open(&prepared, &control).unwrap();
        let mut executor = TerrainExecutor::new(Backend::Cpu, 1024 * 1024);
        let window = GridWindow {
            x: 0,
            y: 0,
            width: 24,
            height: 24,
        };
        let first = executor
            .execute_window(&plan, &mut provider, window, &control)
            .unwrap();
        let changed = executor
            .execute_window(&changed_scale, &mut provider, window, &control)
            .unwrap();
        assert_eq!(changed.stats.cache_hits, 2);
        assert_eq!(changed.tile.values, first.tile.values);
        assert_eq!(changed.tile.valid, first.tile.valid);
        assert_eq!(changed.tile.filled, first.tile.filled);
    }
    let mut count = 0;
    execute_prepared_classic(&prepared, 7, Backend::Cpu, &control, |result| {
        assert!(result.tile.valid.iter().all(|v| *v));
        if let TerrainValues::Color(values) = &result.tile.values {
            assert!(
                values
                    .iter()
                    .all(|v| (v[0] - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-6)
            );
            count += values.len();
        }
        Ok(())
    })
    .unwrap();
    assert_eq!(count, 576);
    assert_eq!(std::fs::read(path).unwrap(), original);
    drop(prepared);
    assert_eq!(control.used_bytes(), 0);
}
#[test]
fn pinned_real_dem_cpu_full_and_metal_tiled_parity() {
    let mut gpu = TerrainExecutor::new(Backend::RequireMetal, 0);
    if !gpu.metal_available() {
        assert!(
            std::env::var_os("CARTO_REQUIRE_GPU").is_none_or(|v| v != "1"),
            "Metal required: {:?}",
            gpu.metal_unavailable_reason()
        );
        eprintln!("skipped pinned_real_dem_cpu_full_and_metal_tiled_parity: no Metal device");
        return;
    }
    for (name, hash, epsg, center) in [
        (
            "alps-mattertal.tif",
            "0ee8f04da39053d213332b5f4762e4ac319069af7690c790e768f7d03c94a27e",
            2056,
            [2610231.6749807, 1112622.39397941],
        ),
        (
            "coast-somme.tif",
            "543227ec9bfdd0706d1162f3c7c6b462399cc57434be57f14d2b14c10e8c5e24",
            32631,
            [400516.64057758, 5559449.833407],
        ),
    ] {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../testdata/downloads/terrain")
            .join(name);
        if !path.exists() {
            eprintln!("skipped pinned {name}: run testdata/terrain/fetch.py --fetch all");
            continue;
        }
        let control = TerrainReadControl::new(128 * 1024 * 1024).unwrap();
        let grid = ProcessingGrid {
            crs: Crs::Epsg { code: epsg },
            origin: [center[0] - 64.5 * 30.0, center[1] + 65.5 * 30.0],
            resolution_m: 30.0,
            width: 129,
            height: 131,
        };
        let prepared = prepare(&path, grid, &control);
        assert_eq!(
            prepared.sources()[0].source.revision,
            Some(SourceRevision::Sha256 { value: hash.into() })
        );
        let plan = compile_prepared(
            &prepared,
            classic_pipeline(HillshadeParams::default(), true),
            25000.0,
            TerrainQuality::Final,
        )
        .unwrap();
        let mut provider = NativeElevationProvider::open(&prepared, &control).unwrap();
        let cpu = TerrainExecutor::new(Backend::Cpu, 0)
            .execute_window(
                &plan,
                &mut provider,
                GridWindow {
                    x: 0,
                    y: 0,
                    width: 129,
                    height: 131,
                },
                &control,
            )
            .unwrap();
        let TerrainValues::Color(reference) = &cpu.tile.values else {
            panic!()
        };
        assert!(cpu.tile.valid.iter().filter(|v| **v).count() > reference.len() * 9 / 10);
        assert!(reference.iter().any(|v| v[0] != reference[0][0]));
        let mut maximum_error = 0.0f32;
        for size in [63u32, 127] {
            for y in (0..131).step_by(size as usize) {
                for x in (0..129).step_by(size as usize) {
                    let w = GridWindow {
                        x,
                        y,
                        width: size.min((129 - x) as u32),
                        height: size.min((131 - y) as u32),
                    };
                    let output = gpu
                        .execute_window(&plan, &mut provider, w, &control)
                        .unwrap();
                    assert!(
                        output
                            .stats
                            .nodes
                            .iter()
                            .all(|n| n.backend == ActualBackend::Metal)
                    );
                    let TerrainValues::Color(values) = &output.tile.values else {
                        panic!()
                    };
                    for row in 0..w.height {
                        for col in 0..w.width {
                            let i = (row * w.width + col) as usize;
                            let j = (y + row as i64) as usize * 129 + (x + col as i64) as usize;
                            assert_eq!(output.tile.valid[i], cpu.tile.valid[j]);
                            assert_eq!(output.tile.filled[i], cpu.tile.filled[j]);
                            maximum_error =
                                maximum_error.max((values[i][0] - reference[j][0]).abs());
                            assert!(
                                (values[i][0] - reference[j][0]).abs() <= 1e-4,
                                "{name} cell {j}"
                            );
                        }
                    }
                }
            }
        }
        eprintln!("{name}: maximum CPU/Metal shade error {maximum_error}");
        drop(cpu);
        drop(provider);
        drop(prepared);
        assert_eq!(control.used_bytes(), 0);
    }
}
