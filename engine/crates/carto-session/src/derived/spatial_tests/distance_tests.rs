//! Independent horizontal XY results in EPSG:3857 near the equator, where
//! the shared sampled scale check accepts the working projection.
use super::*;
use carto_core::measurement::MeasurementMethod::{Ellipsoidal, Planar};

fn buffer(radius: Radius, unit: DistanceUnit, erosion: bool) -> SpatialOperation {
    SpatialOperation::Buffer {
        settings: BufferSettings {
            radius,
            unit,
            segments: 64,
            cap: EndCap::Round,
            join: BufferJoin::Round,
            mitre_limit: 5.,
            dissolve: false,
            allow_erosion: erosion,
        },
    }
}

fn details(report: &DerivedReport) -> &DistanceReview {
    report.process.as_ref().unwrap().distance.as_ref().unwrap()
}

#[test]
fn point_buffer_radius_and_chord_error_are_bounded() {
    use DistanceUnit::*;
    let (mut s, source, _) = fixture();
    s.database()
        .unwrap()
        .execute_batch("UPDATE parcels SET geom=ST_Point(10,10)::GEOMETRY('EPSG:3857')")
        .unwrap();
    let suggested = s.suggest_spatial_crs(source, "code").unwrap();
    assert!(suggested.suggested);
    assert_eq!(suggested.target_crs, "EPSG:32631");
    for (radius, unit, metres) in [
        (Radius::Fixed { value: 10. }, Metres, 10.),
        (
            Radius::Field {
                field: "pop".into(),
            },
            Feet,
            1.524,
        ),
        (
            Radius::Expression {
                expression: "pop * 1.5 + 2.5".into(),
            },
            UsSurveyFeet,
            12000. / 3937.,
        ),
    ] {
        let result = publish(&mut s, source, buffer(radius, unit, false));
        let report = details(&result.report);
        assert!(report.max_chord_error.unwrap() < 0.000754);
        let output = table(&s, result.layer);
        let (area, distance, radius): (f64, f64, f64) = s
            .database()
            .unwrap()
            .conn()
            .query_row(
                &format!(
                    "SELECT ST_Area(bc_geometry),bc_distance,ST_XMax(bc_geometry)-10 FROM {output}"
                ),
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert!((distance * unit.metres() - metres).abs() < 1e-10);
        assert!((radius - metres).abs() < 1e-8);
        assert!((area - std::f64::consts::PI * metres.powi(2)).abs() < 0.04);
        assert_eq!(s.derived_apply(&result.report).unwrap(), result);
        s.undo().unwrap();
        assert!(s.project().layer(result.layer).is_none());
        s.redo().unwrap();
    }
    assert!(
        s.derived_prepare(request(
            source,
            buffer(Radius::Fixed { value: -1. }, Metres, true)
        ))
        .is_err()
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Buffers.bcarto");
    s.save_package(&path).unwrap();
    drop(s);
    let reopened = Session::open_package(&path).unwrap();
    let recipes = reopened.derived_list().unwrap();
    assert_eq!(recipes.len(), 3);
    assert!(recipes.iter().all(|r| !r.stale));
    let next = reopened
        .derived_prepare(recipes[0].request.clone())
        .unwrap();
    assert_eq!(next.changed, 0);
}

#[test]
fn erosion_reports_empty_members_and_invalid_radii_fail_atomically() {
    let (mut s, source, _) = fixture();
    let op = |value| buffer(Radius::Fixed { value }, DistanceUnit::Metres, true);
    let small = publish(&mut s, source, op(-1.));
    let area: f64 = s
        .database()
        .unwrap()
        .conn()
        .query_row(
            &format!(
                "SELECT ST_Area(bc_geometry) FROM {}",
                table(&s, small.layer)
            ),
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(area, 64.);
    let mut large = op(-6.);
    if let SpatialOperation::Buffer { settings } = &mut large {
        settings.dissolve = true;
    }
    let collapsed = s.derived_prepare(request(source, large)).unwrap();
    assert_eq!(collapsed.rows, 0);
    assert_eq!(details(&collapsed).collapsed_keys, ["A"]);
    assert_eq!(collapsed.process.unwrap().empty_omitted, 1);
    let revision = s.revision();
    for expr in [
        "0",
        "pop/0",
        "pop * NULL",
        "random()",
        "(SELECT 1)",
        "pop); DROP TABLE parcels; --",
        "pop, code",
        "unknown+5",
    ] {
        let candidate = buffer(
            Radius::Expression {
                expression: expr.into(),
            },
            DistanceUnit::Metres,
            false,
        );
        assert!(
            s.derived_prepare(request(source, candidate)).is_err(),
            "{expr}"
        );
    }
    assert!(s.derived_prepare(request(source, op(0.))).is_err());
    s.database()
        .unwrap()
        .execute_batch("UPDATE parcels SET pop=NULL")
        .unwrap();
    let candidate = buffer(
        Radius::Field {
            field: "pop".into(),
        },
        DistanceUnit::Feet,
        false,
    );
    assert!(
        s.derived_prepare(request(source, candidate))
            .unwrap_err()
            .to_string()
            .contains("Null buffer distance")
    );
    assert_eq!(s.revision(), revision);
}

#[test]
fn measured_hole_perimeter_and_area_ignore_display_settings() {
    let (mut s, source, _) = fixture();
    s.database().unwrap().execute_batch("UPDATE parcels SET geom=ST_GeomFromText('POLYGON((0 0,10 0,10 10,0 10,0 0),(4 4,4 6,6 6,6 4,4 4))')::GEOMETRY('EPSG:3857')").unwrap();
    let op = SpatialOperation::Measure {
        method: Planar,
        unit: DistanceUnit::Feet,
    };
    let estimate = s.derived_prepare(request(source, op.clone())).unwrap();
    s.project.crs = Crs::WGS84;
    let result = publish(&mut s, source, op);
    assert_eq!(details(&estimate), details(&result.report));
    let (length, area): (f64, f64) = s
        .database()
        .unwrap()
        .conn()
        .query_row(
            &format!("SELECT bc_length,bc_area FROM {}", table(&s, result.layer)),
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert!((length * 0.3048 - 48.).abs() < 1e-8);
    assert!((area * 0.3048_f64.powi(2) - 96.).abs() < 1e-8);
    let record = s
        .derived_prepare(request(
            source,
            SpatialOperation::Measure {
                method: Ellipsoidal,
                unit: DistanceUnit::Metres,
            },
        ))
        .unwrap();
    assert_eq!(details(&record).method, Ellipsoidal);
    assert_eq!(
        details(&record).source_snapshot,
        details(&estimate).source_snapshot
    );
    assert!(details(&record).samples[0].area.unwrap() > 95.);
}

#[test]
fn nearest_distances_disclose_exact_ties_and_unmatched_rows() {
    let (mut s, source, other) = fixture();
    s.database()
        .unwrap()
        .execute_batch(
            "UPDATE parcels SET geom=ST_Point(10,10)::GEOMETRY('EPSG:3857');
    UPDATE masks SET geom=ST_Point(13,14)::GEOMETRY('EPSG:3857');
    INSERT INTO masks VALUES('C',20,NULL,ST_Point(7,6)::GEOMETRY('EPSG:3857'))",
        )
        .unwrap();
    let nearest = |maximum| SpatialOperation::Nearest {
        other: other.clone(),
        method: Planar,
        unit: DistanceUnit::Metres,
        maximum: Some(maximum),
    };
    let result = publish(&mut s, source, nearest(5.));
    let (key, ids, distance, n): (String, String, f64, u64) = s
        .database()
        .unwrap()
        .conn()
        .query_row(
            &format!(
                "SELECT bc_nearest,bc_right_ids,bc_distance,bc_ties FROM {}",
                table(&s, result.layer)
            ),
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap();
    assert_eq!(
        (key.as_str(), ids.as_str(), distance, n),
        ("B", r#"["B","C"]"#, 5., 2)
    );
    let missing = s.derived_prepare(request(source, nearest(4.99))).unwrap();
    assert_eq!(details(&missing).unmatched, 1);
    assert_eq!(details(&missing).samples[0].distance, None);
    s.database()
        .unwrap()
        .execute_batch("UPDATE parcels SET geom=ST_Point(10,10000000)::GEOMETRY('EPSG:3857')")
        .unwrap();
    assert!(s.derived_prepare(request(source, nearest(5.))).is_err());
}
