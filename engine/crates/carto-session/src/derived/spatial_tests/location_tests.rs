//! A lies strictly inside B, C and D. Boundary touches B alone. None
//! lies outside all masks. E never contributes and C has a null population.
use super::*;
use crate::LabelOverride;
use carto_core::measurement::MeasurementMethod;

fn points() -> (Session, LayerId, SecondaryLayer) {
    let (s, source, other) = fixture();
    s.database().unwrap().execute_batch("
        UPDATE parcels SET geom=ST_Point(10,5)::GEOMETRY('EPSG:3857');
        INSERT INTO parcels VALUES('Boundary',1,NULL,ST_Point(5,5)::GEOMETRY('EPSG:3857')),
          ('None',2,NULL,ST_Point(20,5)::GEOMETRY('EPSG:3857'));
        INSERT INTO masks VALUES
        ('C',NULL,NULL,ST_GeomFromText('POLYGON((8 1,18 1,18 8,8 8,8 1))')::GEOMETRY('EPSG:3857')),
        ('D',21,NULL,ST_GeomFromText('POLYGON((9 3,12 3,12 8,9 8,9 3))')::GEOMETRY('EPSG:3857')),
        ('E',30,NULL,ST_GeomFromText('POLYGON((30 1,33 1,33 5,30 5,30 1))')::GEOMETRY('EPSG:3857'))").unwrap();
    (s, source, other)
}

fn operation(other: &SecondaryLayer, output: LocationOutput) -> SpatialOperation {
    SpatialOperation::ByLocation {
        other: other.clone(),
        predicate: SpatialPredicate::CoveredBy,
        output,
    }
}

fn summary(other: &SecondaryLayer, keep_unmatched: bool) -> SpatialOperation {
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
    operation(
        other,
        LocationOutput::Summary {
            aggregates,
            keep_unmatched,
        },
    )
}

fn location(report: &DerivedReport) -> &LocationReview {
    report.process.as_ref().unwrap().location.as_ref().unwrap()
}

fn count(s: &Session, layer: LayerId, condition: &str) -> u64 {
    s.database()
        .unwrap()
        .conn()
        .query_row(
            &format!("SELECT count(*) FROM {} WHERE {condition}", table(s, layer)),
            [],
            |r| r.get(0),
        )
        .unwrap()
}

#[test]
fn boundaries_and_overlap_multiplicity_are_explicit() {
    use SpatialPredicate::*;
    let (mut s, source, other) = points();
    for (predicate, ids) in [
        (Within, vec!["A"]),
        (CoveredBy, vec!["A", "Boundary"]),
        (Touches, vec!["Boundary"]),
        (Intersects, vec!["A", "Boundary"]),
        (Covers, vec![]),
    ] {
        let op = SpatialOperation::ByLocation {
            other: other.clone(),
            predicate,
            output: LocationOutput::Extract,
        };
        let review = s.derived_prepare(request(source, op)).unwrap();
        assert_eq!(location(&review).selected_keys, ids);
        assert_eq!(review.rows, ids.len() as u64);
        for (index, id) in location(&review).selected_row_ids.iter().enumerate() {
            let key: String = s
                .database()
                .unwrap()
                .conn()
                .query_row("SELECT code FROM parcels WHERE rowid=?", [*id], |r| {
                    r.get(0)
                })
                .unwrap();
            assert_eq!(key, ids[index]);
        }
    }
    let pairs = operation(
        &other,
        LocationOutput::OneToMany {
            prefix: "zone_".into(),
            keep_unmatched: true,
        },
    );
    let report = publish(&mut s, source, pairs);
    let preview = location(&report.report);
    assert_eq!(
        (
            preview.matched,
            preview.multiple,
            preview.pairs,
            preview.unmatched,
            preview.unused_secondary
        ),
        (2, 1, 4, 1, 1)
    );
    assert_eq!(report.report.rows, 5);
    assert_eq!(
        count(
            &s,
            report.layer,
            "code='A' AND zone_code IN ('B','C','D') AND bc_match_count=3"
        ),
        3
    );
    assert_eq!(
        count(
            &s,
            report.layer,
            "code='None' AND bc_right_ids='[]' AND zone_code IS NULL"
        ),
        1
    );
    let filtered = operation(
        &other,
        LocationOutput::OneToMany {
            prefix: "zone_".into(),
            keep_unmatched: false,
        },
    );
    assert_eq!(
        s.derived_prepare(request(source, filtered)).unwrap().rows,
        4
    );
}

#[test]
fn summary_keeps_zero_counts_and_separates_null_fields() {
    let (mut s, source, other) = points();
    let result = publish(&mut s, source, summary(&other, true));
    assert_eq!(result.report.rows, 3);
    assert_eq!(
        location(&result.report).nulls,
        [NullSummary {
            field: "pop".into(),
            excluded: 1
        }]
    );
    assert_eq!(
        count(
            &s,
            result.layer,
            r#"code='A' AND bc_right_ids='["B","C","D"]' AND bc_match_count=3 AND v0=2 AND v1=36 AND v2=18 AND v3=15 AND v4=21"#
        ),
        1
    );
    assert_eq!(
        count(
            &s,
            result.layer,
            "code='None' AND bc_match_count=0 AND v0=0 AND v1 IS NULL AND v2 IS NULL AND v3 IS NULL AND v4 IS NULL"
        ),
        1
    );
    assert_eq!(
        s.derived_prepare(request(source, summary(&other, false)))
            .unwrap()
            .rows,
        2
    );
    let default: LocationOutput =
        serde_json::from_str(r#"{"mode":"summary","aggregates":[]}"#).unwrap();
    assert!(matches!(
        default,
        LocationOutput::Summary {
            keep_unmatched: true,
            ..
        }
    ));
    let conflict = operation(
        &other,
        LocationOutput::Summary {
            aggregates: vec![Aggregate {
                field: None,
                function: Reduction::Count,
                output: "Code".into(),
            }],
            keep_unmatched: true,
        },
    );
    assert!(
        s.derived_prepare(request(source, conflict))
            .unwrap_err()
            .to_string()
            .contains("collision")
    );
    s.database()
        .unwrap()
        .execute_batch("INSERT INTO masks SELECT * FROM masks WHERE code='B'")
        .unwrap();
    assert!(
        s.derived_prepare(request(source, summary(&other, true)))
            .is_err()
    );
}

#[test]
fn nearest_join_reports_all_ties_and_selects_attributes_by_text_key() {
    let (mut s, source, other) = points();
    let op = |method, limit, keep_unmatched| SpatialOperation::NearestJoin {
        other: other.clone(),
        method,
        unit: DistanceUnit::Metres,
        maximum: Some(limit),
        prefix: "zone_".into(),
        keep_unmatched,
    };
    let plan = op(MeasurementMethod::Planar, 0., true);
    let result = publish(&mut s, source, plan);
    let distance = result
        .report
        .process
        .as_ref()
        .unwrap()
        .distance
        .as_ref()
        .unwrap();
    assert_eq!((distance.tied, distance.unmatched), (1, 1));
    assert_eq!(
        count(
            &s,
            result.layer,
            r#"code='A' AND bc_right_ids='["B","C","D"]' AND bc_nearest='B' AND zone_pop=15 AND bc_ties=3 AND bc_distance=0"#
        ),
        1
    );
    assert_eq!(
        count(
            &s,
            result.layer,
            "code='None' AND zone_pop IS NULL AND bc_distance IS NULL AND bc_ties=0"
        ),
        1
    );
    let strict = op(MeasurementMethod::Planar, 1.99, false);
    assert_eq!(s.derived_prepare(request(source, strict)).unwrap().rows, 2);
    let inclusive = publish(&mut s, source, op(MeasurementMethod::Planar, 2., false));
    assert_eq!(
        count(
            &s,
            inclusive.layer,
            "code='None' AND zone_code='C' AND bc_distance=2"
        ),
        1
    );
    let unsupported = op(MeasurementMethod::Ellipsoidal, 2., true);
    assert!(
        s.derived_prepare(request(source, unsupported))
            .unwrap_err()
            .to_string()
            .contains("planar")
    );
}

#[test]
fn cancelled_and_reopened_joins_protect_manual_edits() {
    let (mut s, source, other) = points();
    let input = request(source, summary(&other, true));
    let token = Arc::new(AtomicBool::new(false));
    let prepared = s
        .capture_derived(input.clone())
        .unwrap()
        .prepare(token.clone())
        .unwrap();
    token.store(true, Ordering::Release);
    assert!(matches!(
        s.insert_derived(prepared),
        Err(SessionError::Cancelled)
    ));
    s.set_layer_locked(&other.layer.to_string(), true).unwrap();
    assert!(s.derived_prepare(input.clone()).is_err());
    s.set_layer_locked(&other.layer.to_string(), false).unwrap();
    let result = publish(&mut s, source, summary(&other, true));
    s.undo().unwrap();
    assert!(s.project().layer(result.layer).is_none());
    s.redo().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Spatial join.bcarto");
    s.save_package(&path).unwrap();
    drop(s);
    let mut s = Session::open_package(&path).unwrap();
    let request = s.derived_list().unwrap().remove(0).request;
    assert_eq!(s.derived_prepare(request.clone()).unwrap().changed, 0);
    let id: i64 = s
        .database()
        .unwrap()
        .conn()
        .query_row(
            &format!(
                "SELECT rowid FROM {} WHERE code='A'",
                table(&s, result.layer)
            ),
            [],
            |r| r.get(0),
        )
        .unwrap();
    s.set_label_override(
        &result.layer.to_string(),
        id,
        LabelOverride {
            text: Some("Keep".into()),
            ..Default::default()
        },
    )
    .unwrap();
    s.database()
        .unwrap()
        .execute_batch("UPDATE masks SET pop=100 WHERE code='D'")
        .unwrap();
    assert!(s.derived_list().unwrap()[0].stale);
    let blocked = s.derived_prepare(request).unwrap();
    assert_eq!(blocked.affected_labels, 1);
    assert!(s.derived_apply(&blocked).is_err());
    assert_eq!(count(&s, result.layer, "code='A' AND v1=36"), 1);
}
