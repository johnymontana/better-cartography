use super::*;
use crate::Database;
use gdal::vector::LayerAccess;

fn layer(table: &str) -> ExportTable {
    ExportTable {
        layer_id: table.into(),
        name: table.into(),
        row_ids: None,
        fields: vec![
            ExportField {
                source: "code".into(),
                name: "identifier".into(),
            },
            ExportField {
                source: "n".into(),
                name: "count".into(),
            },
        ],
    }
}
fn source(table: &str) -> ExportSource {
    ExportSource {
        table: table.into(),
        geometry: "geom".into(),
        crs: "EPSG:4326".into(),
        derived: false,
    }
}

#[test]
fn geopackage_delivers_spatial_and_attribute_tables_together() {
    let db = Database::open_local_candidate(None).unwrap();
    db.execute_batch("CREATE TABLE sites AS SELECT * FROM (VALUES ('001',3::BIGINT,ST_Point(-110,43)), ('南',NULL,ST_Point(-111,44))) AS t(code,n,geom); CREATE TABLE notes AS SELECT code,n,NULL::GEOMETRY AS geom FROM sites").unwrap();
    let request = DataExportRequest {
        format: DataFormat::Geopackage,
        discard_zm: false,
        csv: None,
        target_crs: None,
        layers: vec![layer("sites"), layer("notes")],
    };
    let plan = request
        .prepare(
            db.capture_read_snapshot().unwrap(),
            &[source("sites"), source("notes")],
            4,
            2,
            Arc::default(),
        )
        .unwrap();
    assert_eq!(plan.report().layers[1].null_geometry, 2);
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("delivery.gpkg");
    plan.write_candidate(&output).unwrap();
    let ds = gdal::Dataset::open(output).unwrap();
    assert_eq!(ds.layer_count(), 2);
    let mut points = ds.layer_by_name("sites").unwrap();
    assert_eq!(points.feature_count(), 2);
    assert_eq!(points.spatial_ref().unwrap().auth_code().unwrap(), 4326);
    let mut rows = points.features();
    let first = rows.next().unwrap();
    assert_eq!(first.field_as_string(0).unwrap().unwrap(), "001");
    assert_eq!(first.field_as_integer64(1).unwrap(), Some(3));
    assert_eq!(first.geometry().unwrap().get_point(0), (-110., 43., 0.));
    let second = rows.next().unwrap();
    assert_eq!(second.field_as_string(0).unwrap().unwrap(), "南");
    assert!(second.field(1).unwrap().is_none());
    let attrs = ds.layer_by_name("notes").unwrap();
    assert_eq!(attrs.feature_count(), 2);
    assert_eq!(attrs.defn().geom_fields().count(), 0);
}

#[test]
fn export_losses_are_disclosed_and_conversions_are_strict() {
    let db = Database::open_local_candidate(None).unwrap();
    db.execute_batch("CREATE TABLE sites AS SELECT '001' AS code, 1::BIGINT AS n, [1,2] AS tags, ST_GeomFromText('LINESTRING ZM(1 2 3 4, 2 3 4 5)') AS geom").unwrap();
    let mut request = DataExportRequest {
        format: DataFormat::Csv,
        discard_zm: false,
        csv: Some(CsvGeometry::Wkt),
        target_crs: None,
        layers: vec![layer("sites")],
    };
    let prepare = |request: &DataExportRequest| {
        request.prepare(
            db.capture_read_snapshot().unwrap(),
            &[source("sites")],
            4,
            2,
            Arc::default(),
        )
    };
    assert!(prepare(&request).is_err());
    request.discard_zm = true;
    let plan = prepare(&request).unwrap();
    let report = &plan.report().layers[0];
    assert_eq!((report.z_rows, report.m_rows), (1, 1));
    assert_eq!(report.omitted, vec!["tags (INTEGER[])"]);
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("lines.csv");
    plan.write_candidate(&output).unwrap();
    assert!(
        std::fs::read_to_string(output)
            .unwrap()
            .contains("LINESTRING (1 2,2 3)")
    );
    request.csv = Some(CsvGeometry::Xy);
    assert!(prepare(&request).is_err());
    request.csv = Some(CsvGeometry::Attributes);
    request.layers[0].fields.push(ExportField {
        source: "tags".into(),
        name: "tags".into(),
    });
    assert!(prepare(&request).is_err());
}
