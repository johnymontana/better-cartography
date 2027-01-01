//! Analytic fixtures correspond to testdata/m5.5/study-areas.csv.
//! Checks use measures calculated independently of the overlay algorithm.
use super::*;
use carto_core::{Crs, VectorStyle};
use carto_data::quote_ident;

fn fixture() -> (Session, LayerId, SecondaryLayer) {
    let db = Database::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE parcels AS SELECT 'A' AS code, 5 AS pop, NULL::VARCHAR AS district,
        ST_GeomFromText('POLYGON ((0 0,10 0,10 10,0 10,0 0))')::GEOMETRY('EPSG:3857') AS geom;
        CREATE TABLE masks AS SELECT 'B' AS code, 15 AS pop, NULL::VARCHAR AS district,
        ST_GeomFromText('POLYGON ((5 0,15 0,15 10,5 10,5 0))')::GEOMETRY('EPSG:3857') AS geom",
    )
    .unwrap();
    let mut s = Session::new("Study area");
    s.db = Some(db);
    let mut add = |name: &str| {
        let layer = Layer::vector(
            name,
            VectorSource::Table {
                table: name.into(),
                geometry_column: "geom".into(),
                crs: Crs::WEB_MERCATOR,
                derived: None,
            },
            VectorStyle::default_polygon(),
        );
        let id = layer.id;
        s.project.attach(None, usize::MAX, layer).unwrap();
        id
    };
    let primary = add("parcels");
    let other = SecondaryLayer {
        layer: add("masks"),
        key_column: "code".into(),
    };
    (s, primary, other)
}

fn request(source: LayerId, operation: SpatialOperation) -> DerivedRequest {
    DerivedRequest {
        source,
        key_column: "code".into(),
        keys: None,
        name: "Publication".into(),
        replace: None,
        repair: false,
        sample: None,
        process: Some(SpatialProcess {
            processing_epsg: 3857,
            decimal_places: if matches!(
                operation,
                SpatialOperation::Buffer { .. }
                    | SpatialOperation::Measure { .. }
                    | SpatialOperation::NearestJoin { .. }
                    | SpatialOperation::Nearest { .. }
            ) {
                None
            } else {
                Some(3)
            },
            operation,
        }),
    }
}

fn table(s: &Session, id: LayerId) -> String {
    quote_ident(
        &extract_input(s.project().layer(id).unwrap(), "bc_id")
            .unwrap()
            .table,
    )
}

fn publish(s: &mut Session, source: LayerId, operation: SpatialOperation) -> DerivedResult {
    let review = s.derived_prepare(request(source, operation)).unwrap();
    assert!(review.conflicts.is_empty());
    let json = serde_json::to_string(&review).unwrap();
    s.derived_apply(&serde_json::from_str(&json).unwrap())
        .unwrap()
}

#[test]
fn projected_overlays_preserve_parent_keys_and_exact_attributes() {
    use SpatialOperation::*;
    let (mut s, source, second) = fixture();
    for op in [
        Clip {
            other: second.clone(),
        },
        Difference {
            other: second.clone(),
        },
        Intersect {
            other: second.clone(),
            prefix: "mask_".into(),
        },
    ] {
        let intersection = matches!(op, Intersect { .. });
        let result = publish(&mut s, source, op);
        let table = table(&s, result.layer);
        let sql =
            format!("SELECT bc_left_ids,bc_right_ids,code,pop,ST_Area(bc_geometry) FROM {table}");
        let (left, right, code, pop, area): (String, String, String, i32, f64) = s
            .database()
            .unwrap()
            .conn()
            .query_row(&sql, [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })
            .unwrap();
        assert_eq!(
            (left.as_str(), right.as_str(), code.as_str(), pop, area),
            (r#"["A"]"#, r#"["B"]"#, "A", 5, 50.)
        );
        if intersection {
            let value: i32 = s
                .database()
                .unwrap()
                .conn()
                .query_row(&format!("SELECT mask_pop FROM {table}"), [], |r| r.get(0))
                .unwrap();
            assert_eq!(value, 15);
        }
        let rerun = s.derived_list().unwrap().pop().unwrap().request;
        let report = s.derived_prepare(rerun).unwrap();
        assert_eq!(report.changed, 0);
        assert!(report.conflicts.is_empty());
    }
    s.database()
        .unwrap()
        .execute_batch("UPDATE masks SET pop=22")
        .unwrap();
    for result in s.derived_list().unwrap() {
        assert!(result.stale);
        let [left, mask] = result.parents.as_slice() else {
            panic!("Each overlay has two parents");
        };
        assert_eq!(left.layer, source);
        assert_eq!(left.saved, result.snapshot);
        assert_eq!(left.current.as_ref(), Some(&left.saved));
        assert!(!left.changed);
        assert_eq!(mask.layer, second.layer);
        assert_ne!(mask.current.as_ref().unwrap(), &mask.saved);
        assert!(mask.changed);
    }
}

#[test]
fn line_clip_keeps_both_parts_and_empty_intersections_are_explicit() {
    let (mut s, source, other) = fixture();
    s.database().unwrap().execute_batch("
        UPDATE parcels SET geom=ST_GeomFromText('LINESTRING(-5 5,15 5)')::GEOMETRY('EPSG:3857');
        UPDATE masks SET geom=ST_GeomFromText('POLYGON((0 0,10 0,10 10,0 10,0 0),(4 4,4 6,6 6,6 4,4 4))')::GEOMETRY('EPSG:3857')").unwrap();
    let result = publish(
        &mut s,
        source,
        SpatialOperation::Clip {
            other: other.clone(),
        },
    );
    let metrics: (f64, u64) = s
        .database()
        .unwrap()
        .conn()
        .query_row(
            &format!(
                "SELECT ST_Length(bc_geometry),ST_NGeometries(bc_geometry) FROM {}",
                table(&s, result.layer)
            ),
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(metrics, (8., 2));
    s.database().unwrap().execute_batch("UPDATE parcels SET geom=ST_GeomFromText('LINESTRING(0 20,15 20)')::GEOMETRY('EPSG:3857')").unwrap();
    let empty = publish(
        &mut s,
        source,
        SpatialOperation::Intersect {
            other,
            prefix: "mask_".into(),
        },
    );
    assert_eq!(empty.report.rows, 0);
    assert!(!empty.report.warnings.is_empty());
}

#[test]
fn compatible_merge_explicit_reductions_null_group_and_filter() {
    let (mut s, source, other) = fixture();
    let merged = publish(&mut s, source, SpatialOperation::Merge { other });
    assert_eq!(merged.report.rows, 2);
    s.database()
        .unwrap()
        .execute_batch("INSERT INTO parcels SELECT * FROM masks")
        .unwrap();
    let mut filtered = request(
        source,
        SpatialOperation::Extract {
            filter: Some(FieldFilter {
                field: "pop".into(),
                comparison: Comparison::Greater,
                value: Some("6".into()),
            }),
        },
    );
    assert_eq!(s.derived_prepare(filtered.clone()).unwrap().rows, 1);
    filtered.keys = Some(vec!["A".into()]);
    let result = s.derived_prepare(filtered).unwrap();
    assert_eq!(result.rows, 0);
    assert!(result.conflicts.is_empty());
    let aggregates = [
        Reduction::Count,
        Reduction::Sum,
        Reduction::Mean,
        Reduction::Min,
        Reduction::Max,
    ]
    .into_iter()
    .enumerate()
    .map(|(i, function)| Aggregate {
        field: Some("pop".into()),
        function,
        output: format!("v{i}"),
    })
    .collect();
    let result = publish(
        &mut s,
        source,
        SpatialOperation::Dissolve {
            group_by: vec!["district".into()],
            aggregates,
        },
    );
    assert_eq!(result.report.rows, 1);
    let sql = format!(
        "SELECT bc_left_ids FROM {} WHERE district IS NULL AND v0=2 AND v1=20 AND v2=10 AND v3=5 AND v4=15 AND ST_Area(bc_geometry)=150",
        table(&s, result.layer)
    );
    let ids: String = s
        .database()
        .unwrap()
        .conn()
        .query_row(&sql, [], |r| r.get(0))
        .unwrap();
    assert_eq!(ids, r#"["A","B"]"#);
}

#[test]
fn spatial_refusals_cancellation_and_portable_recipe_round_trip() {
    let (mut s, source, other) = fixture();
    let input = request(
        source,
        SpatialOperation::Intersect {
            other: other.clone(),
            prefix: "right_".into(),
        },
    );
    let mut angular = input.clone();
    angular.process.as_mut().unwrap().processing_epsg = 4326;
    assert!(s.derived_estimate(angular).is_err());
    let stop = Arc::new(AtomicBool::new(false));
    let preview = s
        .capture_derived(input.clone())
        .unwrap()
        .prepare(stop.clone())
        .unwrap();
    stop.store(true, Ordering::Release);
    assert!(matches!(
        s.insert_derived(preview),
        Err(SessionError::Cancelled)
    ));
    assert!(s.derived_list().unwrap().is_empty());
    let preview = s.derived_prepare(input.clone()).unwrap();
    let result = s.derived_apply(&preview).unwrap();
    s.undo().unwrap();
    assert!(s.project().layer(result.layer).is_none());
    s.redo().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Overlay.bcarto");
    s.save_package(&path).unwrap();
    drop(s);
    let s = Session::open_package(&path).unwrap();
    let saved = s.derived_list().unwrap().remove(0);
    assert_eq!(saved.request.process, input.process);
    assert!(!saved.stale);
    s.database()
        .unwrap()
        .execute_batch("ALTER TABLE parcels ADD COLUMN right_pop INT")
        .unwrap();
    assert!(
        s.derived_prepare(input.clone())
            .unwrap_err()
            .to_string()
            .contains("collision")
    );
    assert!(
        s.derived_prepare(request(source, SpatialOperation::Merge { other }))
            .is_err()
    );
    s.database().unwrap().execute_batch("UPDATE masks SET geom=ST_GeomFromText('POLYGON((0 0,2 2,2 0,0 2,0 0))')::GEOMETRY('EPSG:3857')").unwrap();
    assert!(
        s.derived_prepare(input)
            .unwrap_err()
            .to_string()
            .contains("invalid features")
    );
    assert!(s.derived_list().unwrap()[0].stale);
}

mod distance_tests;
mod location_tests;
