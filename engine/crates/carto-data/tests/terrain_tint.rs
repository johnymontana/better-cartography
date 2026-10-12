//! Real DEM -> typed tint graph -> premultiplied float color. These checks do
//! not stand in for #35 display-list integration, #315 DPI exports or the cartographer review.
mod terrain_support;
use carto_core::{Crs, terrain::*};
use carto_data::terrain::{
    NativeElevationProvider, TerrainPrepareRequest, TerrainResolver, prepare_elevation_sources,
};
use carto_terrain::{
    TerrainReadControl,
    executor::{ActualBackend, Backend, CompiledTerrainPlan, TerrainExecutor},
};
use std::path::PathBuf;

#[test]
fn pinned_mountain_and_coast_tint_graphs_match_cpu_and_reverse_partitions() {
    let mut gpu = TerrainExecutor::new(Backend::RequireMetal, 0);
    if !gpu.metal_available() {
        assert!(
            std::env::var_os("CARTO_REQUIRE_GPU").is_none_or(|v| v != "1"),
            "Metal required: {:?}",
            gpu.metal_unavailable_reason()
        );
        eprintln!("skipped #314 real tint parity: no Metal device");
        return;
    }
    for (graph_name, backend, json) in [
        (
            "continuous-metal",
            Backend::RequireMetal,
            include_str!("../../../../testdata/terrain/tint-reference/continuous.json"),
        ),
        (
            "stepped-metal",
            Backend::RequireMetal,
            include_str!("../../../../testdata/terrain/tint-reference/stepped.json"),
        ),
        (
            "shade-modulation-auto",
            Backend::Auto,
            include_str!("../../../../testdata/terrain/tint-reference/shade-composition.json"),
        ),
    ] {
        gpu = TerrainExecutor::new(backend, 0);
        let mut pipeline: TerrainPipeline = serde_json::from_str(json).unwrap();
        // Exercise varying coverage, not just the opaque catalogue example.
        for node in &mut pipeline.nodes {
            if let TerrainOperation::TintV1 { stops, .. } = &mut node.operation {
                for (i, stop) in stops.iter_mut().enumerate() {
                    stop.srgb[3] = 0.2 + i as f64 * 0.1;
                }
            }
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
            let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../../testdata/downloads/terrain")
                .join(name);
            if !path.exists() {
                assert!(
                    std::env::var_os("CARTO_REQUIRE_TERRAIN_FIXTURES").is_none_or(|v| v != "1"),
                    "required fixture {name} missing"
                );
                eprintln!("skipped #314 pinned {name}: run testdata/terrain/fetch.py --fetch all");
                continue;
            }
            let source_before = std::fs::read(&path).unwrap();
            let control = TerrainReadControl::new(128 * 1024 * 1024).unwrap();
            let grid = ProcessingGrid {
                crs: Crs::Epsg { code: epsg },
                origin: [center[0] - 64.5 * 30., center[1] + 65.5 * 30.],
                resolution_m: 30.,
                width: 129,
                height: 131,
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
            let mut provider = NativeElevationProvider::open(&prepared, &control).unwrap();
            let plan =
                CompiledTerrainPlan::procedural(&pipeline, &grid, TerrainQuality::Final, hash)
                    .unwrap();
            let whole = GridWindow {
                x: 0,
                y: 0,
                width: 129,
                height: 131,
            };
            let mut cpu = TerrainExecutor::new(Backend::Cpu, 0);
            let expected = cpu
                .execute_window(&plan, &mut provider, whole, &control)
                .unwrap();
            let full_gpu = gpu
                .execute_window(&plan, &mut provider, whole, &control)
                .unwrap();
            assert!(expected.tile.valid.iter().filter(|&&v| v).count() > 10_000);
            let mut maximum = [0.0_f64; 3];
            let mut valid = [0_usize; 3];
            let mut invalid = [0_usize; 3];
            for size in [31_u32, 64, 127] {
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
                    let result = gpu
                        .execute_window(&plan, &mut provider, window, &control)
                        .unwrap();
                    if backend == Backend::RequireMetal {
                        assert!(
                            result
                                .stats
                                .nodes
                                .iter()
                                .all(|n| n.backend == ActualBackend::Metal && n.fallback.is_none())
                        );
                    } else {
                        assert!(
                            result
                                .stats
                                .nodes
                                .iter()
                                .any(|n| n.backend == ActualBackend::Cpu && n.fallback.is_some())
                        );
                        assert!(
                            result
                                .stats
                                .nodes
                                .iter()
                                .any(|n| n.backend == ActualBackend::Metal)
                        );
                    }
                    let (
                        TerrainValues::Color(reference),
                        TerrainValues::Color(full),
                        TerrainValues::Color(actual),
                    ) = (
                        &expected.tile.values,
                        &full_gpu.tile.values,
                        &result.tile.values,
                    )
                    else {
                        panic!()
                    };
                    for y in 0..window.height {
                        for x in 0..window.width {
                            let gx = window.x as u32 + x;
                            let gy = window.y as u32 + y;
                            let a = (gy * whole.width + gx) as usize;
                            let b = (y * window.width + x) as usize;
                            let region = if gx == 0
                                || gy == 0
                                || gx + 1 == whole.width
                                || gy + 1 == whole.height
                            {
                                2
                            } else if gx % size <= 1
                                || gy % size <= 1
                                || gx % size + 1 == size
                                || gy % size + 1 == size
                            {
                                1
                            } else {
                                0
                            };
                            assert_eq!(expected.tile.valid[a], result.tile.valid[b]);
                            assert_eq!(full_gpu.tile.valid[a], result.tile.valid[b]);
                            assert_eq!(expected.tile.filled[a], result.tile.filled[b]);
                            if !result.tile.valid[b] {
                                invalid[region] += 1;
                                continue;
                            }
                            valid[region] += 1;
                            assert_eq!(full[a], actual[b], "Metal partition changed at {gx},{gy}");
                            for channel in 0..4 {
                                let error =
                                    f64::from((reference[a][channel] - actual[b][channel]).abs());
                                assert!(
                                    error.is_finite() && error <= 1e-4,
                                    "{name} at {gx},{gy}: {error}"
                                );
                                maximum[region] = maximum[region].max(error);
                            }
                            assert!(
                                actual[b][..3]
                                    .iter()
                                    .all(|v| *v >= 0. && *v <= actual[b][3])
                            );
                        }
                    }
                }
            }
            // Tint remains valid at the source-supported processing rim. Missing
            // 3x3 shade support preserves tint rather than cutting a dark seam.
            assert!(valid[0] > 10_000 && valid[1] > 100 && valid[2] > 0);
            if graph_name == "shade-modulation-auto" {
                let tint_id = pipeline
                    .nodes
                    .iter()
                    .find_map(|node| {
                        matches!(node.operation, TerrainOperation::TintV1 { .. }).then_some(node.id)
                    })
                    .unwrap();
                let mut tint_only = pipeline.clone();
                tint_only.output = TerrainInput::Node { id: tint_id };
                let tint_plan =
                    CompiledTerrainPlan::procedural(&tint_only, &grid, TerrainQuality::Final, hash)
                        .unwrap();
                let tint = cpu
                    .execute_window(&tint_plan, &mut provider, whole, &control)
                    .unwrap();
                let (TerrainValues::Color(tint_color), TerrainValues::Color(shaded)) =
                    (&tint.tile.values, &full_gpu.tile.values)
                else {
                    panic!()
                };
                assert_eq!(tint.tile.valid, full_gpu.tile.valid);
                for (i, (t, s)) in tint_color.iter().zip(shaded).enumerate() {
                    assert!((t[3] - s[3]).abs() <= 1e-4, "alpha changed at {i}");
                    if tint.tile.valid[i]
                        && (!(129..129 * 130).contains(&i) || i % 129 == 0 || i % 129 == 128)
                    {
                        for channel in 0..4 {
                            assert!(
                                (t[channel] - s[channel]).abs() <= 1e-4,
                                "missing shade darkened original tint at {i}"
                            );
                        }
                    }
                }
            }
            assert_eq!(source_before, std::fs::read(&path).unwrap());
            for (i, region) in ["interior", "seam", "outer"].into_iter().enumerate() {
                eprintln!(
                    "tint {graph_name} {name} {region}: valid={} invalid={} max_abs={}",
                    valid[i], invalid[i], maximum[i]
                );
            }
            drop((expected, full_gpu, provider, prepared, cpu));
            gpu.clear_cache();
            assert_eq!(control.used_bytes(), 0);
        }
    }
}
