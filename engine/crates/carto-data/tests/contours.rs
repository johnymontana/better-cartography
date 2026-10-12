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
