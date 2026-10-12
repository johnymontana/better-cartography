//! Native generation oracle: physical quadratic derivatives, original support,
//! complete cell coverage, stable feature IDs, typed units and private staging.
mod terrain_support;
use carto_core::{
    LayerId,
    derived_terrain::*,
    terrain::{GridWindow, VerticalUnit},
};
use carto_data::{Database, derived_vector::*, terrain::*};
use carto_terrain::TerrainReadControl;
use terrain_support::*;

type Rows = Vec<(
    i64,
    String,
    String,
    i32,
    String,
    String,
    Option<f64>,
    Option<f64>,
    bool,
    i64,
    f64,
    Vec<u8>,
)>;
fn rows(db: &Database, table: &str) -> Rows {
    db.conn().prepare(&format!("SELECT rowid,feature_key,geometry_signature,class_id,class_kind,class_label,lower_deg,upper_deg,wraps,cell_count,area_m2,ST_AsWKB(geom) FROM {table} ORDER BY rowid")).unwrap()
        .query_map([],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?,r.get(7)?,r.get(8)?,r.get(9)?,r.get(10)?,r.get(11)?)))
        .unwrap().collect::<Result<_,_>>().unwrap()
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
fn limits(size: u32) -> ClassLimits {
    ClassLimits {
        tile_size: size,
        max_points_per_feature: 10_000,
        ..Default::default()
    }
}

#[test]
fn physical_classes_match_literal_angles_and_full_tiled_rows_exactly() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("bowl.tif");
    write_raster(
        &path,
        17,
        13,
        (0..17 * 13)
            .map(|i| {
                let x = (i % 17) as f32 - 8.;
                let y = (i / 17) as f32 - 6.;
                x * x + y * y
            })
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
    let frozen = input(&prepared);
    let aoi = GridWindow {
        x: 0,
        y: 0,
        width: 17,
        height: 13,
    };
    let db = Database::open_in_memory().unwrap();
    for settings in [ClassSettings::slope(), ClassSettings::aspect()] {
        let mut expected = None;
        for size in [1, 3, 7, 256] {
            let table = format!("__carto_derived_classes_{size}");
            let mut provider = NativeElevationProvider::open(&prepared, &control).unwrap();
            let mut candidate = prepare_classes(
                db.try_clone().unwrap(),
                table.clone(),
                frozen.clone(),
                aoi,
                settings.clone(),
                &mut provider,
                &control,
                limits(size),
            )
            .unwrap();
            assert!(!db.list_tables().unwrap().iter().any(|t| t.name == table));
            let revision = candidate.descriptor().content_revision.clone();
            candidate.commit().unwrap();
            let actual = rows(&db, &table);
            assert!(!actual.is_empty());
            for (i, r) in actual.iter().enumerate() {
                assert_eq!(r.0, i as i64);
                assert_eq!(r.10, r.9 as f64 * 100.);
                let definition = settings.definition(r.3 as u16).unwrap();
                assert_eq!(r.4, definition.kind);
                assert_eq!(r.5, definition.label);
                assert_eq!(r.6, definition.lower_deg);
                assert_eq!(r.7, definition.upper_deg);
                assert_eq!(r.8, definition.wraps);
                let valid: bool = db
                    .conn()
                    .query_row(
                        &format!("SELECT ST_IsValid(geom) FROM {table} WHERE rowid=?"),
                        [r.0],
                        |r| r.get(0),
                    )
                    .unwrap();
                assert!(valid);
            }
            assert_eq!(actual.iter().map(|r| r.9).sum::<i64>(), 15 * 11);
            for y in 0..13 {
                for x in 0..17 {
                    let found: Vec<i32> = db
                        .conn()
                        .prepare(&format!(
                            "SELECT class_id FROM {table} WHERE ST_Contains(geom,ST_Point(?,?))"
                        ))
                        .unwrap()
                        .query_map(
                            [2_600_005. + x as f64 * 10., 1_199_995. - y as f64 * 10.],
                            |r| r.get(0),
                        )
                        .unwrap()
                        .collect::<Result<_, _>>()
                        .unwrap();
                    if x == 0 || y == 0 || x == 16 || y == 12 {
                        assert!(found.is_empty());
                        continue;
                    }
                    // Independent analytic derivatives of z=(x-8)^2+(y-6)^2,
                    // with north-up rows and a ten-metre cell spacing.
                    let p = (x as f64 - 8.) / 5.;
                    let q = -(y as f64 - 6.) / 5.;
                    let angle = if settings.kind == ClassKind::Slope {
                        Some(p.hypot(q).atan().to_degrees())
                    } else if p == 0. && q == 0. {
                        None
                    } else {
                        Some((-p).atan2(-q).to_degrees().rem_euclid(360.))
                    };
                    let code = match angle {
                        None => settings.flat_code().unwrap() as i32,
                        Some(v) => {
                            let mut bin = if settings.kind == ClassKind::Aspect {
                                settings.range_count() - 1
                            } else {
                                0
                            };
                            for (i, lower) in settings
                                .boundaries_deg
                                .iter()
                                .enumerate()
                                .take(settings.range_count())
                            {
                                if v >= *lower {
                                    bin = i;
                                }
                            }
                            bin as i32
                        }
                    };
                    assert_eq!(found, vec![code], "{x},{y} {angle:?}");
                }
            }
            if let Some((rows, hash)) = &expected {
                assert_eq!(&actual, rows);
                assert_eq!(&revision, hash);
            } else {
                expected = Some((actual, revision));
            }
            if size == 256 {
                // A crop owns whole cells and may read the source halo outside
                // that AOI; it must not invent an extra missing border.
                let mut crop = prepare_classes(
                    db.try_clone().unwrap(),
                    "__carto_derived_crop".into(),
                    frozen.clone(),
                    GridWindow {
                        x: 4,
                        y: 3,
                        width: 6,
                        height: 5,
                    },
                    settings.clone(),
                    &mut provider,
                    &control,
                    limits(2),
                )
                .unwrap();
                crop.commit().unwrap();
                let cell_count: i64 = db
                    .conn()
                    .query_row(
                        "SELECT sum(cell_count) FROM __carto_derived_crop",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap();
                assert_eq!(cell_count, 30);
                let difference:f64=db.conn().query_row(&format!("WITH a AS (SELECT class_id,ST_Union_Agg(geom) geom FROM {table} GROUP BY class_id), b AS (SELECT class_id,ST_Union_Agg(geom) geom FROM __carto_derived_crop GROUP BY class_id) SELECT sum(ST_Area(ST_Difference(b.geom,ST_Intersection(a.geom,ST_MakeEnvelope(2600040,1199920,2600100,1199970))))+ST_Area(ST_Difference(ST_Intersection(a.geom,ST_MakeEnvelope(2600040,1199920,2600100,1199970)),b.geom))) FROM a JOIN b USING(class_id)"),[],|r|r.get(0)).unwrap();
                assert_eq!(difference, 0.);
                drop(crop);
            }
            drop(candidate);
            assert!(!db.list_tables().unwrap().iter().any(|t| t.name == table));
        }
    }
    let settings = ClassSettings::slope();
    let mut cloned = frozen.clone();
    cloned.source_layer = LayerId::new();
    assert_eq!(
        class_fingerprint(&frozen, aoi, &settings).unwrap(),
        class_fingerprint(&cloned, aoi, &settings).unwrap()
    );
    assert_ne!(
        class_fingerprint(&frozen, aoi, &settings).unwrap(),
        class_fingerprint(&frozen, aoi, &ClassSettings::aspect()).unwrap()
    );
}

#[test]
fn native_units_missing_support_and_failed_generation_never_publish_partial_rows() {
    let directory = tempfile::tempdir().unwrap();
    let control = TerrainReadControl::new(64 * 1024 * 1024).unwrap();
    let db = Database::open_in_memory().unwrap();
    let mut expected = None;
    for (unit, multiplier, name) in [
        (VerticalUnit::Metres, 30.48, "metres"),
        (VerticalUnit::InternationalFeet, 100., "feet"),
    ] {
        let path = directory.path().join(format!("{name}.tif"));
        write_raster(
            &path,
            9,
            9,
            (0..81)
                .map(|i| {
                    if i == 40 {
                        -9999.
                    } else {
                        (i % 9) as f32 * multiplier
                    }
                })
                .collect(),
            Some(-9999.),
        );
        let mut request = prepare(&[&path], 9, 9);
        request.sources[0].vertical_unit = Some(unit);
        let prepared =
            prepare_elevation_sources(&request, &TerrainResolver::default(), &control).unwrap();
        let frozen = input(&prepared);
        let aoi = GridWindow {
            x: 0,
            y: 0,
            width: 9,
            height: 9,
        };
        let table = format!("__carto_derived_{name}");
        let mut provider = NativeElevationProvider::open(&prepared, &control).unwrap();
        let mut candidate = prepare_classes(
            db.try_clone().unwrap(),
            table.clone(),
            frozen.clone(),
            aoi,
            ClassSettings::slope(),
            &mut provider,
            &control,
            limits(2),
        )
        .unwrap();
        candidate.commit().unwrap();
        let actual = rows(&db, &table);
        assert_eq!(actual.iter().map(|r| r.9).sum::<i64>(), 49 - 9);
        assert!(actual.iter().all(|r| r.3 == 4));
        if let Some(expected) = &expected {
            assert_eq!(&actual, expected);
        } else {
            expected = Some(actual);
        }
        drop(candidate);
        for work_limits in [
            ClassLimits {
                max_output_bytes: 1,
                ..limits(2)
            },
            ClassLimits {
                max_spool_bytes: 1,
                ..limits(2)
            },
        ] {
            assert!(
                prepare_classes(
                    db.try_clone().unwrap(),
                    table.clone(),
                    frozen.clone(),
                    aoi,
                    ClassSettings::slope(),
                    &mut provider,
                    &control,
                    work_limits
                )
                .is_err()
            );
            assert!(db.list_tables().unwrap().is_empty());
        }
        let cancelled = TerrainReadControl::new(64 * 1024 * 1024).unwrap();
        cancelled
            .cancellation_token()
            .store(true, std::sync::atomic::Ordering::Release);
        assert!(
            prepare_classes(
                db.try_clone().unwrap(),
                table.clone(),
                frozen,
                aoi,
                ClassSettings::slope(),
                &mut provider,
                &cancelled,
                limits(2)
            )
            .is_err()
        );
        assert_eq!(cancelled.used_bytes(), 0);
        assert!(db.list_tables().unwrap().is_empty());
    }
}

#[test]
fn pinned_alps_slope_and_aspect_keep_identical_geometry_across_processing_tiles() {
    use sha2::{Digest, Sha256};
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../testdata/downloads/terrain/alps-mattertal.tif");
    if !path.exists() {
        assert!(
            std::env::var_os("CARTO_REQUIRE_TERRAIN_FIXTURES").is_none_or(|v| v != "1"),
            "required Alps fixture missing; run testdata/terrain/fetch.py --fetch alps-mattertal"
        );
        eprintln!(
            "skipped pinned Alps classes: run testdata/terrain/fetch.py --fetch alps-mattertal"
        );
        return;
    }
    assert_eq!(
        format!("{:x}", Sha256::digest(std::fs::read(&path).unwrap())),
        "0ee8f04da39053d213332b5f4762e4ac319069af7690c790e768f7d03c94a27e"
    );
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
    for settings in [ClassSettings::slope(), ClassSettings::aspect()] {
        let mut expected = None;
        for size in [16, 31, 256] {
            let mut provider = NativeElevationProvider::open(&prepared, &control).unwrap();
            let table = format!("__carto_derived_alps_classes_{size}");
            let mut output = prepare_classes(
                db.try_clone().unwrap(),
                table.clone(),
                input(&prepared),
                GridWindow {
                    x: 0,
                    y: 0,
                    width: 96,
                    height: 96,
                },
                settings.clone(),
                &mut provider,
                &control,
                limits(size),
            )
            .unwrap();
            output.commit().unwrap();
            let actual = rows(&db, &table);
            assert!(!actual.is_empty());
            assert!(actual.iter().all(|r| r.9 > 0 && r.10 == r.9 as f64 * 900.));
            assert!(actual.iter().map(|r| r.9).sum::<i64>() <= 94 * 94);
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
}

#[test]
fn flat_aspect_is_a_real_class_while_all_nodata_is_an_empty_generation() {
    let directory = tempfile::tempdir().unwrap();
    let control = TerrainReadControl::new(64 * 1024 * 1024).unwrap();
    let db = Database::open_in_memory().unwrap();
    for missing in [false, true] {
        let path = directory
            .path()
            .join(if missing { "missing.tif" } else { "flat.tif" });
        write_raster(
            &path,
            7,
            7,
            vec![if missing { -9999. } else { 0. }; 49],
            Some(-9999.),
        );
        let prepared = prepare_elevation_sources(
            &prepare(&[&path], 7, 7),
            &TerrainResolver::default(),
            &control,
        )
        .unwrap();
        let mut provider = NativeElevationProvider::open(&prepared, &control).unwrap();
        let mut output = prepare_classes(
            db.try_clone().unwrap(),
            "__carto_derived_flat".into(),
            input(&prepared),
            GridWindow {
                x: 0,
                y: 0,
                width: 7,
                height: 7,
            },
            ClassSettings::aspect(),
            &mut provider,
            &control,
            limits(2),
        )
        .unwrap();
        assert_eq!(output.descriptor().feature_count, u64::from(!missing));
        output.commit().unwrap();
        let actual = rows(&db, "__carto_derived_flat");
        if missing {
            assert!(actual.is_empty());
        } else {
            assert_eq!(actual.len(), 1);
            assert_eq!(actual[0].3, 8);
            assert_eq!(actual[0].4, "flat");
            assert_eq!((actual[0].6, actual[0].7), (None, None));
            assert_eq!(actual[0].9, 25);
        }
        drop(output);
        assert!(db.list_tables().unwrap().is_empty());
    }
}
