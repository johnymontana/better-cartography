//! Native source integration with fixed analytical expectations and independent
//! address/validity comparisons, including allocation lifetimes.
mod terrain_support;
use carto_core::terrain::{GridWindow, TerrainValues};
use carto_data::terrain::{NativeElevationProvider, TerrainResolver, prepare_elevation_sources};
use carto_terrain::{ElevationProvider, TerrainReadControl, TerrainReadError};
use terrain_support::*;

fn heights(tile: &carto_core::terrain::TerrainTile) -> &[f32] {
    let TerrainValues::Elevation(v) = &tile.values else {
        panic!("expected physical elevation")
    };
    v
}

#[test]
fn arbitrary_window_order_and_halos_match_the_full_physical_grid() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("plane.tif");
    let raw = (0..32 * 24)
        .map(|i| -100.0 + 0.5 * (i % 32) as f32 - 0.25 * (i / 32) as f32)
        .collect();
    write_raster(&path, 32, 24, raw, None);
    let control = TerrainReadControl::new(16 * 1024 * 1024).unwrap();
    let prepared = prepare_elevation_sources(
        &prepare(&[&path], 32, 24),
        &TerrainResolver::default(),
        &control,
    )
    .unwrap();
    let mut provider = NativeElevationProvider::open(&prepared, &control).unwrap();
    let full = provider
        .read(
            GridWindow {
                x: 0,
                y: 0,
                width: 32,
                height: 24,
            },
            &control,
        )
        .unwrap();
    for (ox, oy) in [(16, 12), (0, 12), (16, 0), (0, 0)] {
        let part = provider
            .read(
                GridWindow {
                    x: ox - 2,
                    y: oy - 2,
                    width: 20,
                    height: 16,
                },
                &control,
            )
            .unwrap();
        for y in 0..16 {
            for x in 0..20 {
                let (gx, gy) = (ox - 2 + x, oy - 2 + y);
                let pi = (y * 20 + x) as usize;
                if (0..32).contains(&gx) && (0..24).contains(&gy) {
                    let fi = (gy * 32 + gx) as usize;
                    assert_eq!(part.valid[pi], full.valid[fi], "validity {gx},{gy}");
                    assert_eq!(part.filled[pi], full.filled[fi]);
                    if part.valid[pi] {
                        assert_eq!(heights(&part)[pi].to_bits(), heights(&full)[fi].to_bits());
                        assert_eq!(
                            heights(&part)[pi],
                            -100.0 + 0.5 * gx as f32 - 0.25 * gy as f32
                        );
                    }
                } else {
                    assert!(
                        !part.valid[pi],
                        "off-grid halo {gx},{gy} must remain missing"
                    );
                }
            }
        }
    }
    assert!(control.peak_bytes() <= control.max_bytes());
    drop(full);
    drop(provider);
    drop(prepared);
    assert_eq!(
        control.used_bytes(),
        0,
        "all retained windows and preparation leases must release"
    );
}

#[test]
fn ordered_mosaic_composes_last_valid_physical_sources_without_seam_interpolation() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.tif");
    let b = dir.path().join("b.tif");
    write_raster(&a, 16, 16, vec![10.0; 256], None);
    let mut values = vec![20.0; 256];
    values[6 * 16 + 6] = -9999.0;
    write_raster(&b, 16, 16, values, Some(-9999.0));
    for (paths, expected_regular) in [
        (vec![a.as_path(), b.as_path()], 20.0),
        (vec![b.as_path(), a.as_path()], 10.0),
    ] {
        let control = TerrainReadControl::new(16 * 1024 * 1024).unwrap();
        let prepared = prepare_elevation_sources(
            &prepare(&paths, 16, 16),
            &TerrainResolver::default(),
            &control,
        )
        .unwrap();
        let mut provider = NativeElevationProvider::open(&prepared, &control).unwrap();
        let tile = provider
            .read(
                GridWindow {
                    x: 4,
                    y: 4,
                    width: 5,
                    height: 5,
                },
                &control,
            )
            .unwrap();
        assert!(tile.valid.iter().all(|v| *v));
        assert!(tile.filled.iter().all(|v| !*v));
        assert_eq!(heights(&tile)[0], expected_regular);
        assert_eq!(
            heights(&tile)[2 * 5 + 2],
            10.0,
            "last source's raw nodata falls through to prior valid source"
        );
    }
}

#[test]
fn mixed_resolution_overlap_uses_stored_order_and_missing_coarse_support_falls_through() {
    let dir = tempfile::tempdir().unwrap();
    let fine = dir.path().join("fine-10m.tif");
    let coarse = dir.path().join("coarse-20m.tif");
    write_raster(
        &fine,
        32,
        32,
        (0..32 * 32)
            .map(|i| 10.0 + (i % 32) as f32 * 0.5 + (i / 32) as f32 * 0.25)
            .collect(),
        None,
    );
    write_raster(
        &coarse,
        16,
        16,
        (0..16 * 16)
            .map(|i| if i % 16 < 8 { 50.0 } else { -9999.0 })
            .collect(),
        Some(-9999.0),
    );
    let mut ds = gdal::Dataset::open_ex(
        &coarse,
        gdal::DatasetOptions {
            open_flags: gdal::GdalOpenFlags::GDAL_OF_UPDATE,
            ..Default::default()
        },
    )
    .unwrap();
    ds.set_geo_transform(&[2_600_000.0, 20.0, 0.0, 1_200_000.0, 0.0, -20.0])
        .unwrap();
    ds.close().unwrap();
    for coarse_last in [true, false] {
        let sources = if coarse_last {
            [&fine, &coarse]
        } else {
            [&coarse, &fine]
        };
        let control = TerrainReadControl::new(16 * 1024 * 1024).unwrap();
        let prepared = prepare_elevation_sources(
            &prepare(&[sources[0], sources[1]], 32, 32),
            &TerrainResolver::default(),
            &control,
        )
        .unwrap();
        let resolutions: Vec<_> = prepared
            .sources()
            .iter()
            .map(|source| source.source.geo_transform.unwrap()[1])
            .collect();
        assert_eq!(
            resolutions,
            if coarse_last {
                vec![10.0, 20.0]
            } else {
                vec![20.0, 10.0]
            }
        );
        let mut provider = NativeElevationProvider::open(&prepared, &control).unwrap();
        for x in [6, 12, 20, 28] {
            let tile = provider
                .read(
                    GridWindow {
                        x,
                        y: 12,
                        width: 1,
                        height: 1,
                    },
                    &control,
                )
                .unwrap();
            assert_eq!(tile.valid, [true]);
            assert_eq!(tile.filled, [false]);
            // The left coarse support is a constant50m; the right support is
            // entirely missing and must reveal the independently known fine plane.
            let expected = if coarse_last && x < 16 {
                50.0
            } else {
                13.0 + x as f32 * 0.5
            };
            assert_eq!(
                heights(&tile),
                &[expected],
                "order coarse_last={coarse_last}, x={x}"
            );
        }
    }
}

#[test]
fn serialized_assumptions_and_fill_policy_regenerate_identical_filled_provenance() {
    use carto_core::{
        Crs,
        terrain::{BoundedIdwV1, TerrainSource},
    };
    use carto_data::terrain::TerrainPrepareRequest;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fill-roundtrip.tif");
    let mut values: Vec<_> = (0..16 * 16)
        .map(|i| 2.0 * (i % 16) as f32 - 3.0 * (i / 16) as f32)
        .collect();
    values[8 * 16 + 8] = -9999.0;
    write_raster(&path, 16, 16, values, Some(-9999.0));
    let mut request = prepare(&[&path], 16, 16);
    request.sources[0].horizontal_crs = Some(Crs::Epsg { code: 2056 });
    request.sources[0].provenance.dataset = "Analytical plane with one missing cell".into();
    request.sources[0].provenance.attribution = "Generated test fixture".into();
    let control = TerrainReadControl::new(32 * 1024 * 1024).unwrap();
    {
        let original =
            prepare_elevation_sources(&request, &TerrainResolver::default(), &control).unwrap();
        let mut original = NativeElevationProvider::open(&original, &control).unwrap();
        let tile = original
            .read(
                GridWindow {
                    x: 8,
                    y: 8,
                    width: 1,
                    height: 1,
                },
                &control,
            )
            .unwrap();
        assert_eq!(tile.valid, [false], "void fill must be opt-in");
        assert_eq!(tile.filled, [false]);
    }
    request.preprocessing.void_fill = Some(BoundedIdwV1 {
        max_hole_area_m2: 100.0,
        max_hole_radius_m: 8.0,
        search_radius_m: 10.1,
        power: 2.0,
        min_neighbors: 4,
        max_neighbors: 4,
    });
    let encoded = serde_json::to_value(&request).unwrap();
    let restored: TerrainPrepareRequest = serde_json::from_value(encoded.clone()).unwrap();
    assert_eq!(serde_json::to_value(&restored).unwrap(), encoded);
    let first = prepare_elevation_sources(&request, &TerrainResolver::default(), &control).unwrap();
    let second =
        prepare_elevation_sources(&restored, &TerrainResolver::default(), &control).unwrap();
    let source = &first.sources()[0].source;
    let restored_source: TerrainSource =
        serde_json::from_str(&serde_json::to_string(source).unwrap()).unwrap();
    assert_eq!(&restored_source, source);
    for field in ["vertical_unit", "horizontal_crs"] {
        assert!(
            restored_source
                .provenance
                .assumptions
                .iter()
                .any(|assumption| assumption.field == field && !assumption.reason.is_empty())
        );
    }
    assert_eq!(source.provenance, second.sources()[0].source.provenance);
    let first_stage = first.staging_root().to_path_buf();
    let second_stage = second.staging_root().to_path_buf();
    let mut first_provider = NativeElevationProvider::open(&first, &control).unwrap();
    let mut second_provider = NativeElevationProvider::open(&second, &control).unwrap();
    let window = GridWindow {
        x: 4,
        y: 4,
        width: 8,
        height: 8,
    };
    let a = first_provider.read(window, &control).unwrap();
    let b = second_provider.read(window, &control).unwrap();
    assert_eq!(a.valid, b.valid);
    assert_eq!(a.filled, b.filled);
    assert!(a.valid.iter().all(|valid| *valid));
    for y in 0..8 {
        for x in 0..8 {
            let i = y * 8 + x;
            assert_eq!(a.filled[i], x == 4 && y == 4);
            assert_eq!(heights(&a)[i], 2.0 * (x + 4) as f32 - 3.0 * (y + 4) as f32);
            assert_eq!(heights(&a)[i].to_bits(), heights(&b)[i].to_bits());
        }
    }
    drop((a, b, first_provider, second_provider, first, second));
    assert!(
        !first_stage.exists() && !second_stage.exists(),
        "completed snapshot staging must release with its last owner"
    );
    assert_eq!(control.used_bytes(), 0);
}

#[test]
fn relative_vrt_children_keep_the_parent_context_and_cannot_change_a_prepared_result() {
    let dir = tempfile::tempdir().unwrap();
    let nested = dir.path().join("nested");
    std::fs::create_dir(&nested).unwrap();
    let child = nested.join("child.tif");
    let vrt = nested.join("parent.vrt");
    write_raster(&child, 16, 16, vec![12.0; 256], None);
    std::fs::write(&vrt, relative_vrt("child.tif", 16, 16)).unwrap();
    let control = TerrainReadControl::new(16 * 1024 * 1024).unwrap();
    let prepared = prepare_elevation_sources(
        &prepare(&[&vrt], 16, 16),
        &TerrainResolver::default(),
        &control,
    )
    .unwrap();
    let mut provider = NativeElevationProvider::open(&prepared, &control).unwrap();
    let window = GridWindow {
        x: 5,
        y: 5,
        width: 2,
        height: 2,
    };
    let tile = provider.read(window, &control).unwrap();
    assert_eq!(heights(&tile), &[12.0; 4]);
    drop(tile);
    drop(provider);
    write_raster(&child, 16, 16, vec![42.0; 256], None);
    // A prepared snapshot can retain immutable old bytes or explicitly reject a
    // changed linked dependency. Reading the new bytes under the old identity fails.
    match NativeElevationProvider::open(&prepared, &control)
        .and_then(|mut p| p.read(window, &control))
    {
        Ok(tile) => assert_eq!(heights(&tile), &[12.0; 4]),
        Err(error) => assert!(
            matches!(error, TerrainReadError::SourceChanged(_)),
            "{error}"
        ),
    }
    let next = prepare_elevation_sources(
        &prepare(&[&vrt], 16, 16),
        &TerrainResolver::default(),
        &control,
    )
    .unwrap();
    let mut next = NativeElevationProvider::open(&next, &control).unwrap();
    assert_eq!(heights(&next.read(window, &control).unwrap()), &[42.0; 4]);
}

#[test]
fn retained_output_is_budgeted_and_cancelled_reads_publish_no_tile() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("constant.tif");
    write_raster(&path, 32, 32, vec![-7.0; 1024], None);
    let control = TerrainReadControl::new(16 * 1024 * 1024).unwrap();
    let prepared = prepare_elevation_sources(
        &prepare(&[&path], 32, 32),
        &TerrainResolver::default(),
        &control,
    )
    .unwrap();
    let mut provider = NativeElevationProvider::open(&prepared, &control).unwrap();
    let before = control.used_bytes();
    let window = GridWindow {
        x: 8,
        y: 8,
        width: 8,
        height: 8,
    };
    let tile = provider.read(window, &control).unwrap();
    assert!(
        tile.reserved_bytes() >= 64 * 4,
        "returned height storage needs an owned reservation"
    );
    assert!(control.used_bytes() >= before + tile.reserved_bytes());
    drop(tile);
    assert!(
        matches!(
            provider.read(
                GridWindow {
                    x: 0,
                    y: 0,
                    width: 8192,
                    height: 8192
                },
                &control
            ),
            Err(TerrainReadError::BudgetExceeded { .. })
        ),
        "oversized output must fail before allocating or publishing a partial tile"
    );
    control.cancel();
    assert!(matches!(
        provider.read(window, &control),
        Err(TerrainReadError::Cancelled)
    ));
    drop(provider);
    drop(prepared);
    assert_eq!(control.used_bytes(), 0);
}

fn write_tiled_plane(path: &std::path::Path, width: usize, height: usize) {
    use gdal::{
        DriverManager,
        raster::{Buffer, RasterCreationOptions},
        spatial_ref::SpatialRef,
    };
    let mut ds = DriverManager::get_driver_by_name("GTiff")
        .unwrap()
        .create_with_band_type_with_options::<f32, _>(
            path,
            width,
            height,
            1,
            &RasterCreationOptions::from_iter(["TILED=YES", "BLOCKXSIZE=256", "BLOCKYSIZE=256"]),
        )
        .unwrap();
    ds.set_spatial_ref(&SpatialRef::from_epsg(2056).unwrap())
        .unwrap();
    ds.set_geo_transform(&[2_600_000.0, 10.0, 0.0, 1_200_000.0, 0.0, -10.0])
        .unwrap();
    ds.rasterband(1)
        .unwrap()
        .write(
            (0, 0),
            (width, height),
            &mut Buffer::new(
                (width, height),
                (0..width * height)
                    .map(|i| -100.0 + (i % width) as f32 * 0.25)
                    .collect(),
            ),
        )
        .unwrap();
    ds.close().unwrap();
}

#[test]
fn warm_native_blocks_evict_before_scratch_reservation_under_the_same_cold_read_budget() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tiled-budget.tif");
    write_tiled_plane(&path, 768, 256);
    let preparation = TerrainReadControl::new(16 * 1024 * 1024).unwrap();
    let prepared = prepare_elevation_sources(
        &prepare(&[&path], 768, 256),
        &TerrainResolver::default(),
        &preparation,
    )
    .unwrap();
    // One 256² decoded block and its native decode scratch fit. Retaining a
    // previous decoded block must not make an otherwise valid read fail.
    let control = TerrainReadControl::new(2 * 1024 * 1024).unwrap();
    let mut warm = NativeElevationProvider::open(&prepared, &control).unwrap();
    for x in [16, 272, 528, 272, 16, 528] {
        let window = GridWindow {
            x,
            y: 16,
            width: 1,
            height: 1,
        };
        let cold_control = TerrainReadControl::new(control.max_bytes()).unwrap();
        let mut cold = NativeElevationProvider::open(&prepared, &cold_control).unwrap();
        let expected = cold.read(window, &cold_control).unwrap();
        let actual = warm.read(window, &control).unwrap_or_else(|error| {
            panic!("warm read {x} fails while the same cold read fits: {error}")
        });
        assert_eq!(actual.valid, [true]);
        assert_eq!(heights(&actual), &[-100.0 + x as f32 * 0.25]);
        assert_eq!(heights(&actual), heights(&expected));
        assert!(control.peak_bytes() <= control.max_bytes());
    }
    drop(warm);
    assert_eq!(control.used_bytes(), 0);
}

#[test]
fn warm_native_blocks_evict_before_a_larger_output_allocation_that_fits_cold() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tiled-output-budget.tif");
    write_tiled_plane(&path, 768, 512);
    let preparation = TerrainReadControl::new(16 * 1024 * 1024).unwrap();
    let prepared = prepare_elevation_sources(
        &prepare(&[&path], 768, 512),
        &TerrainResolver::default(),
        &preparation,
    )
    .unwrap();
    let control = TerrainReadControl::new(4 * 1024 * 1024).unwrap();
    let mut warm = NativeElevationProvider::open(&prepared, &control).unwrap();
    for (x, y) in [(16, 16), (272, 16), (16, 272), (272, 272)] {
        let tile = warm
            .read(
                GridWindow {
                    x,
                    y,
                    width: 1,
                    height: 1,
                },
                &control,
            )
            .unwrap();
        assert_eq!(tile.valid, [true]);
        assert_eq!(heights(&tile), &[-100.0 + x as f32 * 0.25]);
    }
    let window = GridWindow {
        x: 0,
        y: 0,
        width: 768,
        height: 512,
    };
    let cold_control = TerrainReadControl::new(control.max_bytes()).unwrap();
    let mut cold = NativeElevationProvider::open(&prepared, &cold_control).unwrap();
    let expected = cold.read(window, &cold_control).unwrap();
    let actual = warm.read(window, &control).unwrap_or_else(|error| {
        panic!("optional warm cache prevents a larger output that fits cold: {error}")
    });
    assert!(actual.valid.iter().all(|valid| *valid));
    for (i, (&value, &reference)) in heights(&actual).iter().zip(heights(&expected)).enumerate() {
        assert_eq!(value, -100.0 + (i % 768) as f32 * 0.25);
        assert_eq!(value.to_bits(), reference.to_bits());
    }
    assert!(control.peak_bytes() <= control.max_bytes());
    drop(actual);
    drop(warm);
    assert_eq!(control.used_bytes(), 0);
}

#[test]
fn native_coarse_grids_suppress_out_of_band_stripes_without_losing_the_dc_height() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("coarse-stripes.tif");
    // The 0.45-cycle/source-pixel signal is above every destination Nyquist
    // below. The independent expectation is its DC height, with the same
    // prespecified 0.12 alias bound used by the pure analytical quality gate.
    write_raster(
        &path,
        512,
        512,
        (0..512 * 512)
            .map(|i| 17.0 + (std::f64::consts::TAU * (0.45 * (i % 512) as f64 + 0.25)).sin() as f32)
            .collect(),
        None,
    );
    for reduction in [2, 4, 8, 32] {
        let mut request = prepare(&[&path], 8, 8);
        request.grid.origin = [2_601_280.0, 1_198_720.0];
        request.grid.resolution_m = 10.0 * f64::from(reduction);
        let control = TerrainReadControl::new(16 * 1024 * 1024).unwrap();
        let prepared =
            prepare_elevation_sources(&request, &TerrainResolver::default(), &control).unwrap();
        let mut provider = NativeElevationProvider::open(&prepared, &control).unwrap();
        let full = provider
            .read(
                GridWindow {
                    x: 0,
                    y: 0,
                    width: 8,
                    height: 8,
                },
                &control,
            )
            .unwrap();
        assert!(full.valid.iter().all(|valid| *valid));
        for value in heights(&full) {
            assert!(
                (value - 17.0).abs() < 0.12,
                "reduction{reduction}: alias survived as height{value}"
            );
        }
        for x in [4, 0] {
            let part = provider
                .read(
                    GridWindow {
                        x,
                        y: 0,
                        width: 4,
                        height: 8,
                    },
                    &control,
                )
                .unwrap();
            assert!(part.valid.iter().all(|valid| *valid));
            for y in 0..8 {
                for px in 0..4 {
                    assert_eq!(
                        heights(&part)[y * 4 + px].to_bits(),
                        heights(&full)[y * 8 + x as usize + px].to_bits()
                    );
                }
            }
        }
    }
}

#[test]
fn native_64_127_256_513_partitions_negative_halo_and_cold_reopen_match_full_grid() {
    const WIDTH: u32 = 517;
    const HEIGHT: u32 = 519;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("partition.tif");
    let raw: Vec<_> = (0..WIDTH * HEIGHT)
        .map(|i| {
            let (x, y) = (i % WIDTH, i / WIDTH);
            if (250..260).contains(&x) && (250..260).contains(&y) {
                -9999.0
            } else {
                -200.0 + x as f32 * 0.25 - y as f32 * 0.5
            }
        })
        .collect();
    write_raster(
        &path,
        WIDTH as usize,
        HEIGHT as usize,
        raw.clone(),
        Some(-9999.0),
    );
    let control = TerrainReadControl::new(32 * 1024 * 1024).unwrap();
    let prepared = prepare_elevation_sources(
        &prepare(&[&path], u64::from(WIDTH), u64::from(HEIGHT)),
        &TerrainResolver::default(),
        &control,
    )
    .unwrap();
    let mut provider = NativeElevationProvider::open(&prepared, &control).unwrap();
    let full = provider
        .read(
            GridWindow {
                x: 0,
                y: 0,
                width: WIDTH,
                height: HEIGHT,
            },
            &control,
        )
        .unwrap();
    for (i, expected) in raw.iter().enumerate() {
        if *expected != -9999.0 && full.valid[i] {
            assert!((heights(&full)[i] - expected).abs() < 0.001);
        }
        if *expected == -9999.0 {
            assert!(!full.valid[i]);
        }
    }
    drop(provider);
    for side in [64_u32, 127, 256, 513] {
        let mut addresses = Vec::new();
        for oy in (0..HEIGHT).step_by(side as usize) {
            for ox in (0..WIDTH).step_by(side as usize) {
                addresses.push((ox, oy));
            }
        }
        addresses.reverse();
        // Reopen from the immutable descriptor between partition sizes, and
        // revisit one early window after traversing the whole source backwards.
        let mut provider = NativeElevationProvider::open(&prepared, &control).unwrap();
        addresses.push((0, 0));
        for (ox, oy) in addresses {
            let window = GridWindow {
                x: i64::from(ox) - 2,
                y: i64::from(oy) - 2,
                width: side.min(WIDTH - ox) + 4,
                height: side.min(HEIGHT - oy) + 4,
            };
            let tile = provider.read(window, &control).unwrap();
            for y in 0..window.height {
                for x in 0..window.width {
                    let (gx, gy) = (window.x + i64::from(x), window.y + i64::from(y));
                    let ti = (y * window.width + x) as usize;
                    if gx < 0 || gy < 0 || gx >= i64::from(WIDTH) || gy >= i64::from(HEIGHT) {
                        assert!(!tile.valid[ti]);
                        continue;
                    }
                    let fi = gy as usize * WIDTH as usize + gx as usize;
                    assert_eq!(
                        tile.valid[ti], full.valid[fi],
                        "side{side} validity {gx},{gy}"
                    );
                    assert_eq!(tile.filled[ti], full.filled[fi]);
                    if tile.valid[ti] {
                        assert_eq!(
                            heights(&tile)[ti].to_bits(),
                            heights(&full)[fi].to_bits(),
                            "side{side} value {gx},{gy}"
                        );
                    }
                }
            }
        }
    }
    assert!(control.peak_bytes() <= control.max_bytes());
    drop(full);
    drop(prepared);
    assert_eq!(control.used_bytes(), 0);
}

#[test]
fn rotated_nonsquare_source_affine_preserves_an_independent_world_coordinate_plane() {
    use gdal::{DriverManager, raster::Buffer, spatial_ref::SpatialRef};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rotated.tif");
    let affine = [2_600_000.0, 7.0, 3.0, 1_200_000.0, 2.0, -11.0];
    let mut ds = DriverManager::get_driver_by_name("GTiff")
        .unwrap()
        .create_with_band_type::<f32, _>(&path, 64, 64, 1)
        .unwrap();
    ds.set_spatial_ref(&SpatialRef::from_epsg(2056).unwrap())
        .unwrap();
    ds.set_geo_transform(&affine).unwrap();
    let values = (0..64 * 64)
        .map(|i| {
            let (u, v) = ((i % 64) as f64 + 0.5, (i / 64) as f64 + 0.5);
            (100.0 + 0.01 * (7.0 * u + 3.0 * v) + 0.02 * (2.0 * u - 11.0 * v)) as f32
        })
        .collect();
    ds.rasterband(1)
        .unwrap()
        .write((0, 0), (64, 64), &mut Buffer::new((64, 64), values))
        .unwrap();
    ds.close().unwrap();
    let mut preparation = prepare(&[&path], 16, 16);
    preparation.grid.origin = [2_600_120.0, 1_199_920.0];
    let control = TerrainReadControl::new(32 * 1024 * 1024).unwrap();
    let prepared =
        prepare_elevation_sources(&preparation, &TerrainResolver::default(), &control).unwrap();
    let mut provider = NativeElevationProvider::open(&prepared, &control).unwrap();
    let tile = provider
        .read(
            GridWindow {
                x: 0,
                y: 0,
                width: 16,
                height: 16,
            },
            &control,
        )
        .unwrap();
    assert!(tile.valid.iter().all(|v| *v));
    for y in 0..16 {
        for x in 0..16 {
            let world_x = 120.0 + (f64::from(x) + 0.5) * 10.0;
            let world_y = -80.0 - (f64::from(y) + 0.5) * 10.0;
            let expected = 100.0 + 0.01 * world_x + 0.02 * world_y;
            assert!(
                (f64::from(heights(&tile)[y as usize * 16 + x as usize]) - expected).abs() < 0.02,
                "world plane at{x},{y}"
            );
        }
    }
}

#[test]
fn real_native_source_window_does_not_issue_per_cell_host_scratch_callbacks() {
    use carto_terrain::{
        NativeResourceAdmission, NativeResourceGrant, NativeResourceRequest, TerrainMemoryBudget,
    };
    use std::sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    };
    #[derive(Default)]
    struct Host {
        calls: AtomicU64,
        used: Arc<AtomicU64>,
    }
    #[derive(Debug)]
    struct Grant {
        used: Arc<AtomicU64>,
        bytes: u64,
    }
    impl NativeResourceGrant for Grant {}
    impl Drop for Grant {
        fn drop(&mut self) {
            self.used.fetch_sub(self.bytes, Ordering::AcqRel);
        }
    }
    impl NativeResourceAdmission for Host {
        fn reserve(
            &self,
            request: NativeResourceRequest,
        ) -> Result<Arc<dyn NativeResourceGrant>, TerrainReadError> {
            self.calls.fetch_add(1, Ordering::AcqRel);
            self.used.fetch_add(request.bytes, Ordering::AcqRel);
            Ok(Arc::new(Grant {
                used: self.used.clone(),
                bytes: request.bytes,
            }))
        }
        fn capacity_epoch(&self, _: u64) -> u64 {
            0
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("host-callback-plane.tif");
    write_raster(
        &path,
        64,
        64,
        (0..64 * 64)
            .map(|i| -100. + 0.5 * (i % 64) as f32 - 0.25 * (i / 64) as f32)
            .collect(),
        None,
    );
    let host = Arc::new(Host::default());
    let budget = TerrainMemoryBudget::new(16 << 20, 64 << 20).unwrap();
    budget.install_resources(host.clone()).unwrap();
    let control = budget.control();
    let prepared = prepare_elevation_sources(
        &prepare(&[&path], 64, 64),
        &TerrainResolver::default(),
        &control,
    )
    .unwrap();
    let mut provider = NativeElevationProvider::open(&prepared, &control).unwrap();
    let before = host.calls.load(Ordering::Acquire);
    let tile = provider
        .read(
            GridWindow {
                x: 4,
                y: 4,
                width: 32,
                height: 32,
            },
            &control,
        )
        .unwrap();
    let callbacks = host.calls.load(Ordering::Acquire) - before;
    println!("1,024 real native samples issued {callbacks} window/cache host callbacks");
    assert!(
        callbacks <= 32,
        "1,024 real native source samples must use bounded window/cache callbacks, observed {callbacks}"
    );
    for y in 0..32 {
        for x in 0..32 {
            let index = y * 32 + x;
            assert!(tile.valid[index] && !tile.filled[index]);
            assert_eq!(
                heights(&tile)[index],
                -100. + 0.5 * (x + 4) as f32 - 0.25 * (y + 4) as f32
            );
        }
    }
    assert_eq!(host.used.load(Ordering::Acquire), control.used_bytes());
    control.cancel();
    assert!(
        host.used.load(Ordering::Acquire) > 0,
        "physical output/cache owners survive logical cancellation"
    );
    drop(tile);
    drop(provider);
    drop(prepared);
    assert_eq!(host.used.load(Ordering::Acquire), 0);
    assert_eq!(control.used_bytes(), 0);
}
