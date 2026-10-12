//! Full native generation uses the real prepared elevation provider; analytical
//! planes and holes supply an independent geometry/height oracle.
mod terrain_support;
use carto_core::{LayerId, derived_terrain::*, terrain::GridWindow};
use carto_data::{Database, derived_vector::*, terrain::*};
use carto_terrain::TerrainReadControl;
use terrain_support::*;

type Rows = Vec<(i64, String, String, i64, f64, bool, Vec<u8>)>;
fn rows(db: &Database, table: &str) -> Rows {
    db.conn().prepare(&format!("SELECT rowid,feature_key,geometry_signature,level_index,elevation_m,is_index,ST_AsWKB(geom) FROM {table} ORDER BY rowid")).unwrap()
      .query_map([], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?))).unwrap().collect::<Result<_,_>>().unwrap()
}
fn input(prepared: &PreparedElevationSources) -> DerivedTerrainInput {
    DerivedTerrainInput {
        source_layer: LayerId::new(),
        sources: prepared
            .sources()
            .iter()
            .map(|s| s.source.clone())
            .collect(),
        grid: prepared.grid().clone(),
        preprocessing: prepared.preprocessing().clone(),
        managed_files: prepared
            .sources()
            .iter()
            .map(|s| {
                s.source
                    .preparation
                    .as_ref()
                    .unwrap()
                    .dependency_manifest
                    .clone()
            })
            .collect(),
    }
}
#[test]
fn native_contours_full_and_tiled_are_identical_in_metres_and_feet() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ramp.tif");
    write_raster(
        &path,
        17,
        13,
        (0..17 * 13)
            .map(|i| -100. + 25. * (i % 17) as f32)
            .collect(),
        None,
    );
    let control = TerrainReadControl::new(64 * 1024 * 1024).unwrap();
    let prepared = prepare_elevation_sources(
        &prepare(&[&path], 17, 13),
        &TerrainResolver::default(),
        &control,
    )
    .unwrap();
    let original = input(&prepared);
    let aoi = GridWindow {
        x: 0,
        y: 0,
        width: 17,
        height: 13,
    };
    let db = Database::open_in_memory().unwrap();
    for (units, interval) in [
        (ContourUnit::Metres, 50.),
        (ContourUnit::InternationalFeet, 100.),
    ] {
        let settings = ContourSettings {
            unit: units,
            interval,
            ..Default::default()
        };
        let mut expected = None;
        for size in [1, 3, 7, 256] {
            let mut provider = NativeElevationProvider::open(&prepared, &control).unwrap();
            let table = format!(
                "__carto_derived_{}_{}",
                if units == ContourUnit::Metres {
                    "m"
                } else {
                    "ft"
                },
                size
            );
            let mut candidate = prepare_contours(
                db.try_clone().unwrap(),
                table.clone(),
                original.clone(),
                aoi,
                settings.clone(),
                &mut provider,
                &control,
                ContourLimits {
                    tile_size: size,
                    max_points_per_feature: 10000,
                    ..Default::default()
                },
            )
            .unwrap();
            assert!(!db.list_tables().unwrap().iter().any(|t| t.name == table));
            candidate.commit().unwrap();
            let actual = rows(&db, &table);
            assert!(!actual.is_empty());
            for (index, row) in actual.iter().enumerate() {
                assert_eq!(row.0, index as i64);
                assert_eq!(row.4, settings.elevation_m(row.3).unwrap());
                assert_eq!(row.5, settings.is_index(row.3));
                // Every coordinate satisfies the independently known x-height
                // equation; seam vertices lie on the same exact vertical line.
                for xy in row.6[9..].chunks_exact(16) {
                    let x = f64::from_le_bytes(xy[..8].try_into().unwrap());
                    assert!((-100. + 2.5 * (x - 2_600_005.) - row.4).abs() < 1e-8);
                }
            }
            if let Some(expected) = &expected {
                assert_eq!(&actual, expected);
            } else {
                expected = Some(actual);
            }
            // Deliberately do not publish: the committed orphan must be removed.
            drop(candidate);
            assert!(!db.list_tables().unwrap().iter().any(|t| t.name == table));
        }
    }
    let settings = ContourSettings::default();
    let identity = contour_fingerprint(&original, aoi, &settings).unwrap();
    let mut clone = original.clone();
    clone.source_layer = LayerId::new();
    assert_eq!(
        identity,
        contour_fingerprint(&clone, aoi, &settings).unwrap()
    );
    clone.sources.reverse(); // One source preserves identity; physical settings do not.
    clone.grid.resolution_m = 20.;
    assert_ne!(
        identity,
        contour_fingerprint(&clone, aoi, &settings).unwrap()
    );
}
#[test]
fn nodata_gap_cancellation_and_disk_limit_never_publish_partial_tables() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("hole.tif");
    let mut values: Vec<_> = (0..9 * 9).map(|i| (i % 9) as f32 * 10.).collect();
    values[4 * 9 + 4] = -9999.;
    write_raster(&path, 9, 9, values, Some(-9999.));
    let control = TerrainReadControl::new(64 * 1024 * 1024).unwrap();
    let prepared = prepare_elevation_sources(
        &prepare(&[&path], 9, 9),
        &TerrainResolver::default(),
        &control,
    )
    .unwrap();
    let mut provider = NativeElevationProvider::open(&prepared, &control).unwrap();
    let db = Database::open_in_memory().unwrap();
    let aoi = GridWindow {
        x: 0,
        y: 0,
        width: 9,
        height: 9,
    };
    let settings = ContourSettings {
        interval: 100.,
        base: 40.,
        simplification: ContourSimplification::DouglasPeuckerV1 { tolerance_m: 1000. },
        ..Default::default()
    };
    let mut candidate = prepare_contours(
        db.try_clone().unwrap(),
        "__carto_derived_hole".into(),
        input(&prepared),
        aoi,
        settings.clone(),
        &mut provider,
        &control,
        ContourLimits {
            tile_size: 2,
            max_points_per_feature: 10000,
            ..Default::default()
        },
    )
    .unwrap();
    candidate.commit().unwrap();
    assert_eq!(rows(&db, "__carto_derived_hole").len(), 2);
    drop(candidate);
    assert!(
        prepare_contours(
            db.try_clone().unwrap(),
            "__carto_derived_limited".into(),
            input(&prepared),
            aoi,
            settings.clone(),
            &mut provider,
            &control,
            ContourLimits {
                max_spool_bytes: 1,
                ..Default::default()
            }
        )
        .is_err()
    );
    assert!(db.list_tables().unwrap().is_empty());
    control
        .cancellation_token()
        .store(true, std::sync::atomic::Ordering::Release);
    assert!(
        prepare_contours(
            db.try_clone().unwrap(),
            "__carto_derived_cancelled".into(),
            input(&prepared),
            aoi,
            settings,
            &mut provider,
            &control,
            ContourLimits::default()
        )
        .is_err()
    );
    assert!(db.list_tables().unwrap().is_empty());
}

#[test]
fn empty_result_is_valid_and_invalid_interval_never_opens_publication() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flat.tif");
    write_raster(&path, 4, 4, vec![100.; 16], None);
    let control = TerrainReadControl::new(64 * 1024 * 1024).unwrap();
    let prepared = prepare_elevation_sources(
        &prepare(&[&path], 4, 4),
        &TerrainResolver::default(),
        &control,
    )
    .unwrap();
    let mut provider = NativeElevationProvider::open(&prepared, &control).unwrap();
    let db = Database::open_in_memory().unwrap();
    let aoi = GridWindow {
        x: 0,
        y: 0,
        width: 4,
        height: 4,
    };
    for interval in [0., -1., f64::NAN, f64::INFINITY] {
        assert!(
            prepare_contours(
                db.try_clone().unwrap(),
                "__carto_derived_invalid".into(),
                input(&prepared),
                aoi,
                ContourSettings {
                    interval,
                    ..Default::default()
                },
                &mut provider,
                &control,
                ContourLimits::default()
            )
            .is_err()
        );
        assert!(db.list_tables().unwrap().is_empty());
    }
    let mut candidate = prepare_contours(
        db.try_clone().unwrap(),
        "__carto_derived_empty".into(),
        input(&prepared),
        aoi,
        ContourSettings::default(),
        &mut provider,
        &control,
        ContourLimits::default(),
    )
    .unwrap();
    assert_eq!(candidate.descriptor().feature_count, 0);
    candidate.commit().unwrap();
    assert!(rows(&db, "__carto_derived_empty").is_empty());
    candidate.accept_publication();
    drop(candidate);
    assert_eq!(db.list_tables().unwrap().len(), 1);
}

#[test]
fn pinned_alps_100m_contours_have_identical_global_geometry_across_native_tile_sizes() {
    use sha2::{Digest, Sha256};
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../testdata/downloads/terrain/alps-mattertal.tif");
    if !path.exists() {
        assert!(
            std::env::var_os("CARTO_REQUIRE_TERRAIN_FIXTURES").is_none_or(|v| v != "1"),
            "required pinned Alps fixture missing; run testdata/terrain/fetch.py --fetch alps-mattertal"
        );
        eprintln!(
            "skipped pinned Alps contours: run testdata/terrain/fetch.py --fetch alps-mattertal"
        );
        return;
    }
    // The committed recipe pins this bounded 512-square original window.
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(
        format!("{:x}", Sha256::digest(&bytes)),
        "0ee8f04da39053d213332b5f4762e4ac319069af7690c790e768f7d03c94a27e"
    );
    drop(bytes);
    let control = TerrainReadControl::new(128 * 1024 * 1024).unwrap();
    let request = TerrainPrepareRequest {
        sources: vec![request(&path)],
        grid: carto_core::terrain::ProcessingGrid {
            crs: carto_core::Crs::Epsg { code: 2056 },
            origin: [2_606_100., 1_118_500.],
            resolution_m: 30.,
            width: 96,
            height: 96,
        },
        preprocessing: preprocessing(),
    };
    let prepared =
        prepare_elevation_sources(&request, &TerrainResolver::default(), &control).unwrap();
    let db = Database::open_in_memory().unwrap();
    let mut expected = None;
    for size in [16, 31, 256] {
        let mut provider = NativeElevationProvider::open(&prepared, &control).unwrap();
        let table = format!("__carto_derived_alps_{size}");
        let mut output = prepare_contours(
            db.try_clone().unwrap(),
            table.clone(),
            input(&prepared),
            GridWindow {
                x: 0,
                y: 0,
                width: 96,
                height: 96,
            },
            ContourSettings::default(),
            &mut provider,
            &control,
            ContourLimits {
                tile_size: size,
                max_points_per_feature: 10000,
                ..Default::default()
            },
        )
        .unwrap();
        output.commit().unwrap();
        let actual = rows(&db, &table);
        assert!(!actual.is_empty());
        assert!(actual.iter().all(|r| r.4 % 100. == 0.));
        assert!(
            db.conn()
                .query_row(
                    &format!("SELECT bool_and(ST_IsValid(geom)) FROM {table}"),
                    [],
                    |r| r.get::<_, bool>(0)
                )
                .unwrap()
        );
        if let Some(expected) = &expected {
            assert_eq!(&actual, expected);
        } else {
            expected = Some(actual);
        }
        drop(output);
    }
}

#[test]
fn exact_level_ridge_has_one_open_geometry_and_stable_ids_across_partitions() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ridge.tif");
    let mut values = vec![-1.; 25];
    values[11..14].fill(0.);
    write_raster(&path, 5, 5, values, None);
    let control = TerrainReadControl::new(64 * 1024 * 1024).unwrap();
    let prepared = prepare_elevation_sources(
        &prepare(&[&path], 5, 5),
        &TerrainResolver::default(),
        &control,
    )
    .unwrap();
    let db = Database::open_in_memory().unwrap();
    let mut expected = None;
    for tile_size in [1, 2, 256] {
        let mut provider = NativeElevationProvider::open(&prepared, &control).unwrap();
        let table = format!("__carto_derived_ridge_{tile_size}");
        let mut result = prepare_contours(
            db.try_clone().unwrap(),
            table.clone(),
            input(&prepared),
            GridWindow {
                x: 0,
                y: 0,
                width: 5,
                height: 5,
            },
            ContourSettings::default(),
            &mut provider,
            &control,
            ContourLimits {
                tile_size,
                max_points_per_feature: 1000,
                ..Default::default()
            },
        )
        .unwrap();
        result.commit().unwrap();
        let actual = rows(&db, &table);
        assert_eq!(actual.len(), 1);
        assert_eq!(actual[0].0, 0);
        let wkb = &actual[0].6;
        assert_eq!(wkb.len(), 9 + 3 * 16);
        for (i, xy) in wkb[9..].chunks_exact(16).enumerate() {
            assert_eq!(
                f64::from_le_bytes(xy[..8].try_into().unwrap()),
                2_600_015. + 10. * i as f64
            );
            assert_eq!(f64::from_le_bytes(xy[8..].try_into().unwrap()), 1_199_975.);
        }
        if let Some(expected) = &expected {
            assert_eq!(&actual, expected);
        } else {
            expected = Some(actual);
        }
    }
}
