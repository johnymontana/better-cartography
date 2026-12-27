//! Exercise the file reader, real DuckDB tables, the shared projection path
//! and a second GPX parser (GDAL's GPX reader when available).
use carto_data::{
    Database,
    local::{FieldChoice, LocalChoice, LocalFile, LocalSelection, gpx::*},
};
use std::{
    path::Path,
    sync::{Arc, atomic::AtomicBool},
};

fn inspect(bytes: &[u8]) -> Result<LocalFile, carto_data::DataError> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.gpx");
    std::fs::write(&path, bytes).unwrap();
    LocalFile::inspect(&path, &AtomicBool::default())
}
fn fixture() -> LocalFile {
    inspect(include_bytes!("../../../../testdata/intake/walk.gpx")).unwrap()
}
fn choice(file: &LocalFile, i: usize) -> LocalChoice {
    serde_json::from_value(serde_json::json!({
        "index":i,"accept_warnings":true,
        "fields":file.report.layers[i].fields.iter().map(|f|FieldChoice{name:f.name.clone(),policy:f.suggested.unwrap()}).collect::<Vec<_>>()
    })).unwrap()
}
fn spec(kind: GpxKind) -> GpxExport {
    let point = kind == GpxKind::Waypoint;
    GpxExport {
        layer_id: "12345678-0000-0000-0000-000000000000".parse().unwrap(),
        revision: 1,
        table: "walk".into(),
        geometry: "geom".into(),
        crs: "EPSG:4326".into(),
        extension_count: 1,
        mapping: GpxMapping {
            kind,
            name: Some("name".into()),
            order: Some("gpx_order".into()),
            vertices: (!point).then(|| "gpx_vertices".into()),
            row_ids: None,
            elevation: point.then(|| "ele_m".into()),
            time: point.then(|| "time".into()),
            z_metres: false,
            extensions: GpxPolicy::Omit,
        },
    }
}

#[test]
fn gpx_rejects_dtd_malformed_coordinates_and_broken_paths() {
    let head = r#"<gpx xmlns="http://www.topografix.com/GPX/1/1" version="1.1" creator="test">"#;
    for body in [
        r#"<wpt lat="91" lon="1"/>"#,
        r#"<wpt lat="1"/>"#,
        r#"<wpt lat="1" lon="NaN"/>"#,
        r#"<wpt lat="1" lon="2"><name>x</name><name>y</name></wpt>"#,
        r#"<wpt lat="1" lon="2"><time>2020-01-01T12:00:00</time></wpt>"#,
        r#"<trk><trkpt lat="1" lon="1"/></trk>"#,
        r#"<wpt lat="1" lon="2">"#,
    ] {
        assert!(inspect(format!("{head}{body}</gpx>").as_bytes()).is_err());
    }
    let hostile = format!(
        r#"<!DOCTYPE gpx [<!ENTITY x SYSTEM "https://example.invalid/x">]>{head}<wpt lat="0" lon="0"><name>&x;</name></wpt></gpx>"#
    );
    assert!(inspect(hostile.as_bytes()).is_err());
    let nested = format!(
        r#"{head}<wpt lat="0" lon="0"><extensions>{}{}</extensions></wpt></gpx>"#,
        "<a>".repeat(50),
        "</a>".repeat(50)
    );
    assert!(inspect(nested.as_bytes()).is_err());
    let single = inspect(
        format!(r#"{head}<trk><trkseg><trkpt lat="0" lon="0"/></trkseg></trk></gpx>"#).as_bytes(),
    )
    .unwrap();
    assert!(single.report.layers[0].blocked.is_some());
    assert_eq!(single.report.layers[1].rows, 1);
    let f = fixture();
    assert_eq!(
        f.report
            .layers
            .iter()
            .map(|l| (l.name.as_str(), l.rows))
            .collect::<Vec<_>>(),
        [
            ("Waypoints", 2),
            ("Routes", 1),
            ("Tracks", 1),
            ("Route points", 2),
            ("Track points", 4)
        ]
    );
    let mut selected = choice(&f, 2);
    selected.fields.remove(0);
    assert!(
        f.verify(&LocalSelection {
            refresh: None,
            version: 1,
            digest: f.report.digest.clone(),
            layers: vec![selected]
        })
        .is_err()
    );
}

#[test]
fn gpx_mapping_keeps_point_values_segment_identity_and_extensions_offline() {
    let file = fixture();
    let stop = Arc::default();
    for (i, kind) in [GpxKind::Waypoint, GpxKind::Route, GpxKind::Track]
        .into_iter()
        .enumerate()
    {
        let db = Database::open_local_candidate(None).unwrap();
        let mut export = spec(kind);
        file.materialize(&db, "walk", &choice(&file, i), &stop)
            .unwrap();
        let (report, xml) = export.generate(&db, stop.clone()).unwrap();
        let text = String::from_utf8(xml.clone()).unwrap();
        assert!(!text.contains("example.invalid"));
        assert_eq!(report.elevations, 1);
        assert_eq!(report.timestamps, 1);
        assert_eq!(report.unmapped, ["gpx_id"]);
        assert!(inspect(&xml).is_ok());
        match kind {
            GpxKind::Waypoint => {
                assert!(text.contains("<ele>0</ele><name>North &amp; West</name>"));
                export.mapping.row_ids = Some(vec![1]);
                let (r, one) = export.generate(&db, stop.clone()).unwrap();
                assert_eq!(r.features, 1);
                let one = String::from_utf8(one).unwrap();
                assert!(one.contains("2020-01-01T12:34:56.25-07:00"));
                assert!(one.contains("São João") && !one.contains("<ele>"));
                export.mapping.row_ids = Some(vec![100]);
                assert!(export.generate(&db, stop.clone()).is_err());
            }
            GpxKind::Route => {
                assert!(text.contains("<rte><name>Lake &amp; hill</name>"));
                assert_eq!(text.matches("<rtept ").count(), 2);
                db.execute_batch(
                    "UPDATE walk SET geom=ST_GeomFromText('LINESTRING (-110 44,-111 45)')",
                )
                .unwrap();
                assert!(export.generate(&db, stop.clone()).is_err());
            }
            GpxKind::Track => {
                assert_eq!(report.segments, 2);
                assert_eq!(report.positions, 4);
                assert_eq!(text.matches("<trkseg>").count(), 2);
                export.mapping.kind = GpxKind::Route;
                assert!(export.generate(&db, stop.clone()).is_err());
            }
        }
        export.mapping.extensions = GpxPolicy::Reject;
        assert!(
            export
                .generate(&db, stop.clone())
                .unwrap_err()
                .to_string()
                .contains("extensions")
        );
    }
}

#[test]
fn gpx_projected_z_is_opt_in_and_m_is_disclosed() {
    let db = Database::open_local_candidate(None).unwrap();
    db.execute_batch("CREATE TABLE walk AS SELECT ST_GeomFromText('POINT ZM (111319.49079327357 0 7 77)') AS geom").unwrap();
    let mut export = spec(GpxKind::Waypoint);
    export.mapping.name = None;
    export.mapping.order = None;
    export.mapping.time = None;
    export.mapping.elevation = None;
    export.crs = "EPSG:3857".into();
    let (report, bytes) = export.generate(&db, Arc::default()).unwrap();
    assert_eq!(report.operation.target_crs, "EPSG:4326");
    assert!(report.warnings.iter().any(|w| w.contains("Z is omitted")));
    assert!(report.warnings.iter().any(|w| w.contains("M is omitted")));
    assert!(!String::from_utf8(bytes).unwrap().contains("<ele>"));
    export.mapping.z_metres = true;
    let (_, xml) = export.generate(&db, Arc::default()).unwrap();
    let path = tempfile::tempdir().unwrap();
    let target = path.path().join("point.gpx");
    std::fs::write(&target, &xml).unwrap();
    assert!(String::from_utf8(xml).unwrap().contains("<ele>7</ele>"));
    if gdal::DriverManager::get_driver_by_name("GPX").is_ok() {
        use gdal::vector::LayerAccess;
        let independent = gdal::Dataset::open(Path::new(&target)).unwrap();
        let mut waypoints = independent.layer_by_name("waypoints").unwrap();
        let feature = waypoints.features().next().unwrap();
        let (x, y, _) = feature.geometry().unwrap().get_point(0);
        assert!((x - 1.).abs() < 1e-9 && y.abs() < 1e-9);
    }
    export.crs = "EPSG:999999".into();
    assert!(export.generate(&db, Arc::default()).is_err());
    assert!(
        export
            .generate(&db, Arc::new(AtomicBool::new(true)))
            .is_err()
    );
    db.execute_batch("UPDATE walk SET geom=ST_GeomFromText('POLYGON ((0 0,1 0,1 1,0 0))')")
        .unwrap();
    export.crs = "EPSG:4326".into();
    assert!(export.generate(&db, Arc::default()).is_err());
}
