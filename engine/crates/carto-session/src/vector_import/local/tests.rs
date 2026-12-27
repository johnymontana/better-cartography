use super::*;
use carto_data::local::{FieldChoice, FieldPolicy};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../testdata/intake")
        .join(name)
}

fn all(report: LocalReport) -> LocalSelection {
    LocalSelection {
        version: report.version,
        digest: report.digest,
        layers: report
            .layers
            .into_iter()
            .map(|l| LocalChoice {
                parquet: None,
                sheet: None,
                index: l.index,
                fields: l
                    .fields
                    .into_iter()
                    .map(|f| FieldChoice {
                        name: f.name,
                        policy: f.suggested.unwrap(),
                    })
                    .collect(),
                missing_crs: None,
                x: None,
                y: None,
                accept_warnings: true,
            })
            .collect(),
    }
}

#[test]
fn filegdb_keeps_object_ids_and_refuses_curve_loss() {
    let stop = AtomicBool::new(false);
    let path = fixture("survey.gdb.zip");
    let file = LocalFile::inspect(&path, &stop).unwrap();
    assert_eq!(file.report.layers.len(), 4);
    let sites = file
        .report
        .layers
        .iter()
        .find(|l| l.name == "Survey / Sites")
        .unwrap();
    assert_eq!(sites.rows, 2);
    assert_eq!(sites.crs.as_deref(), Some("EPSG:3857"));
    assert!(sites.warnings.iter().any(|s| s.contains("domain Quality")));
    assert!(sites.warnings.iter().any(|s| s.contains("alias Site code")));
    let mut select = all(file.report.clone());
    assert!(file.verify(&select).is_err());
    let arcs = file
        .report
        .layers
        .iter()
        .find(|l| l.name == "Arcs")
        .unwrap();
    assert!(arcs.blocked.as_ref().unwrap().contains("Curved"));
    select.layers.retain(|c| c.index != arcs.index);
    file.verify(&select).unwrap();
    let db = Database::open_local_candidate(None).unwrap();
    let choice = select
        .layers
        .iter()
        .find(|c| c.index == sites.index)
        .unwrap();
    file.materialize(&db, "stations", choice, &stop).unwrap();
    let ok:bool=db.conn().query_row("SELECT min(code)='001' AND max(gdb_objectid)=2 AND count(status)=1 AND min(ST_Z(geom))=8 AND max(ST_M(geom))=300 FROM stations",[],|r|r.get(0)).unwrap();
    assert!(ok);
    let mut s = Session::new("FileGDB");
    let pending = s
        .capture_local(&path, select)
        .unwrap()
        .prepare(Default::default())
        .unwrap();
    let group = s.publish_local(pending).unwrap();
    assert_eq!(
        s.project()
            .layer(group.id.parse().unwrap())
            .unwrap()
            .children()
            .unwrap()
            .len(),
        3
    );
    s.undo().unwrap();
    assert!(s.list_layers().is_empty());
    s.redo().unwrap();
}

#[test]
fn local_geopackage_is_one_commit_including_the_attribute_table() {
    let mut s = Session::new("Multi table");
    let path = fixture("layers.gpkg");
    let report = s.inspect_local(&path).unwrap();
    assert_eq!(report.layers.len(), 2);
    assert_eq!(report.layers[0].crs.as_deref(), Some("EPSG:4979"));
    assert!(report.layers[1].geometry.is_none());
    let selection = all(report);
    let mut rejected = selection.clone();
    rejected.layers[1]
        .fields
        .iter_mut()
        .find(|f| f.name == "name")
        .unwrap()
        .policy = FieldPolicy::Integer;
    assert!(
        s.capture_local(&path, rejected)
            .unwrap()
            .prepare(LocalStop::default())
            .is_err()
    );
    assert_eq!(s.revision(), 0);
    assert!(s.list_layers().is_empty());
    let prepared = s
        .capture_local(&path, selection)
        .unwrap()
        .prepare(LocalStop::default())
        .unwrap();
    let id = s.publish_local(prepared).unwrap().id;
    assert_eq!(s.revision(), 1);
    let layer = s.project().layer(id.parse().unwrap()).unwrap();
    let children = layer.children().unwrap();
    assert_eq!(children.len(), 2);
    assert!(children.iter().all(
        |l| matches!(&l.source,Some(LayerSource::LocalFileV1{sha256,..}) if sha256.len()==64)
    ));
    s.undo().unwrap();
    assert!(s.list_layers().is_empty());
    s.redo().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("Local.carto");
    s.save_package(&package).unwrap();
    let reopened = Session::open_package(&package).unwrap();
    assert_eq!(s.project().layers, reopened.project().layers);
}

#[test]
fn local_import_checks_sources_and_cancellation() {
    let mut s = Session::new("Cancel");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("input.geojson");
    std::fs::copy(fixture("places.geojson"), &path).unwrap();
    let selection = all(s.inspect_local(&path).unwrap());
    let stop = LocalStop::default();
    let captured = s.capture_local(&path, selection.clone()).unwrap();
    stop.cancel();
    assert!(captured.prepare(stop).is_err());
    let stop = LocalStop::default();
    let prepared = s
        .capture_local(&path, selection.clone())
        .unwrap()
        .prepare(stop.clone())
        .unwrap();
    stop.cancel();
    assert!(s.publish_local(prepared).is_err());
    assert_eq!(s.revision(), 0);
    let plan = s.capture_local(&path, selection.clone()).unwrap();
    let prepared = plan.prepare(LocalStop::default()).unwrap();
    s.import_vector(&path, None).unwrap();
    assert!(s.publish_local(prepared).is_err());
    let later = s.capture_local(&path, selection).unwrap();
    let text = std::fs::read_to_string(&path)
        .unwrap()
        .replace("North", "West");
    std::fs::write(&path, text).unwrap();
    assert!(later.prepare(LocalStop::default()).is_err());
    assert_eq!(s.revision(), 1);
    assert_eq!(s.list_layers().len(), 1);
}

#[test]
fn reject_unknown_geo_metadata_and_partition_directories() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("part-000.parquet");
    let mut bytes = std::fs::read(fixture("two-geometries.parquet")).unwrap();
    let pos = bytes.windows(5).position(|v| v == b"1.1.0").unwrap();
    bytes[pos..pos + 5].copy_from_slice(b"9.9.9");
    std::fs::write(&path, bytes).unwrap();
    let session = Session::new("Invalid metadata");
    assert!(session.inspect_local(dir.path()).is_err());
    let message = session.inspect_local(&path).unwrap_err().to_string();
    assert!(
        message.contains("Unsupported GeoParquet version"),
        "{message}"
    );
    let limit = session
        .inspect_local(&fixture("row-limit.parquet"))
        .unwrap_err()
        .to_string();
    assert!(limit.contains("five million rows"), "{limit}");
    let table = session.inspect_local(&fixture("ordinary.parquet")).unwrap();
    assert_eq!(table.layers.len(), 1);
    assert!(table.layers[0].geometry.is_none());
}

#[test]
fn parquet_refresh_by_column_and_stable_key() {
    use carto_data::local::parquet::ParquetRead;
    let path = fixture("two-geometries.parquet");
    let mut session = Session::new("Parquet");
    let mut report = session.inspect_local(&path).unwrap();
    assert_eq!(report.layers.len(), 2);
    for layer in &mut report.layers {
        assert!(
            layer
                .fields
                .iter()
                .any(|c| c.name == "details" && c.suggested.is_none())
        );
        layer.fields.retain(|c| c.suggested.is_some());
    }
    let primary = report
        .layers
        .iter()
        .find(|l| l.name.ends_with("/ survey"))
        .unwrap()
        .index;
    let mut plan = all(report);
    let stop = AtomicBool::new(false);
    let measured = LocalFile::inspect(&path, &stop).unwrap();
    assert!(measured.verify(&plan).is_err());
    plan.layers.retain(|c| c.index == primary);
    let choice = &mut plan.layers[0];
    choice.parquet = Some(ParquetRead {
        stable_key: "code".into(),
        filter_field: Some("code".into()),
        filter_equals: Some("18446744073709551615".into()),
    });
    let staging = Database::open_local_candidate(None).unwrap();
    let mut invalid = choice.clone();
    invalid.parquet.as_mut().unwrap().filter_equals = None;
    assert!(
        measured
            .materialize(&staging, "bad_filter", &invalid, &stop)
            .is_err()
    );
    invalid.parquet.as_mut().unwrap().filter_field = None;
    invalid.parquet.as_mut().unwrap().stable_key = "note".into();
    assert!(
        measured
            .materialize(&staging, "null_key", &invalid, &stop)
            .is_err()
    );
    measured
        .materialize(&staging, "subset", choice, &stop)
        .unwrap();
    let ok:bool=staging.conn().query_row("SELECT count(*)=1 AND min(code)='18446744073709551615' AND count(note)=0 AND max(ST_Z(geom))=3 AND max(ST_M(geom))=400 FROM subset",[],|r|r.get(0)).unwrap();
    assert!(ok);
    choice.parquet = Some(ParquetRead {
        stable_key: "code".into(),
        filter_field: None,
        filter_equals: None,
    });
    let input = session
        .capture_local(&path, plan)
        .unwrap()
        .prepare(Default::default())
        .unwrap();
    let id = session.publish_local(input).unwrap().id;
    let temp = tempfile::tempdir().unwrap();
    let package = temp.path().join("keyed.bcarto");
    session.save_package(&package).unwrap();
    drop(session);
    let mut session = Session::open_package(&package).unwrap();
    let updated = fixture("revised.parquet");
    let preview = session
        .parquet_revision(&id, &updated, &Default::default())
        .unwrap();
    assert_eq!(preview.column.as_deref(), Some("survey"));
    assert_eq!(
        (preview.retained, preview.added, preview.removed),
        (1, 1, 1)
    );
    let input = session
        .capture_local(&updated, preview.selection)
        .unwrap()
        .prepare(Default::default())
        .unwrap();
    let new_id = session.publish_local(input).unwrap().id;
    assert_ne!(id, new_id);
    session.undo().unwrap();
    assert!(session.describe_layer(&id).is_ok());
    assert!(session.describe_layer(&new_id).is_err());
    session.redo().unwrap();
    assert!(session.describe_layer(&new_id).is_ok());
    let stop = LocalStop::default();
    stop.cancel();
    assert!(session.parquet_revision(&id, &updated, &stop).is_err());
}

#[test]
fn local_core_shapes_keep_text_nulls_and_coordinates() {
    for name in ["places.geojson", "sites.shp", "sites.zip", "sites.parquet"] {
        let file = LocalFile::inspect(&fixture(name), &AtomicBool::new(false)).unwrap();
        let selection = all(file.report.clone());
        let db = Database::open_local_candidate(None).unwrap();
        let summary = file
            .materialize(&db, "places", &selection.layers[0], &AtomicBool::new(false))
            .unwrap();
        assert_eq!(summary.rows, 2);
        let valid:bool=db.conn().query_row("SELECT count(*)=2 AND min(code)='001' AND count(value)=1 AND min(ST_X(geom))=-111 AND max(ST_Y(geom))=44 AND max(name)='São João' FROM places",[],|r|r.get(0)).unwrap();
        assert!(valid, "{name}");
        if name != "sites.parquet" {
            let height: f64 = db
                .conn()
                .query_row("SELECT max(ST_Z(geom)) FROM places", [], |r| r.get(0))
                .unwrap();
            assert_eq!(height, 2500.);
        }
    }
}

#[test]
fn local_table_requires_explicit_coordinates_and_crs() {
    let stop = AtomicBool::new(false);
    let file = LocalFile::inspect(&fixture("sites.tsv"), &stop).unwrap();
    let mut pick = all(file.report.clone());
    pick.layers[0].x = Some("lon".into());
    pick.layers[0].y = Some("lat".into());
    assert!(file.verify(&pick).is_err());
    pick.layers[0].missing_crs = Some("EPSG:4326".into());
    let db = Database::open_local_candidate(None).unwrap();
    let info = file
        .materialize(&db, "places", &pick.layers[0], &stop)
        .unwrap();
    assert_eq!(info.rows, 2);
    assert_eq!(info.resolved_source_crs.as_deref(), Some("EPSG:4326"));
    let id: String = db
        .conn()
        .query_row("SELECT code FROM places WHERE ST_X(geom)=-111", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(id, "002");
}
