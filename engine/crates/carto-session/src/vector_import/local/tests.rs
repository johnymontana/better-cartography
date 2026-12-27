use super::*;
use carto_data::local::{FieldChoice, FieldPolicy};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../testdata/intake")
        .join(name)
}

fn all(report: LocalReport) -> LocalSelection {
    LocalSelection {
        refresh: None,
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
fn first_scale_representation_changes_local_reader_only_on_commit() {
    use carto_core::coverage::{CoverageRequest, CoverageSettings, ToleranceUnit};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("districts.geojson");
    std::fs::write(
        &path,
        r#"{"type":"FeatureCollection","crs":{"type":"name","properties":{"name":"urn:ogc:def:crs:EPSG::3857"}},"features":[
          {"type":"Feature","properties":{"area_id":"west"},"geometry":{"type":"Polygon","coordinates":[[[0,0],[10,0],[11,5],[10,10],[0,10],[0,0]]]}},
          {"type":"Feature","properties":{"area_id":"east"},"geometry":{"type":"Polygon","coordinates":[[[10,0],[20,0],[20,10],[10,10],[11,5],[10,0]]]}}
        ]}"#,
    ).unwrap();
    let mut s = Session::new("Districts");
    let input = s
        .capture_local(&path, all(s.inspect_local(&path).unwrap()))
        .unwrap();
    let id = s
        .publish_local(input.prepare(LocalStop::default()).unwrap())
        .unwrap()
        .id;
    let check_reader = |s: &Session, version| {
        assert_eq!(s.project().schema_version, version);
        s.project().validate_terrain_storage().unwrap();
    };
    check_reader(&s, 25);
    let request = CoverageRequest {
        expected_revision: s.revision(),
        settings: CoverageSettings {
            name: "Overview".into(),
            key_column: "area_id".into(),
            min_scale: 5000.,
            target_scale: 10000.,
            max_scale: 20000.,
            unit: ToleranceUnit::GroundMetres,
            tolerance: 3.,
            protected_keys: Default::default(),
            gap_metres: 0.,
            enabled: true,
        },
    };
    let prepared = s
        .capture_coverage(&id)
        .unwrap()
        .prepare(request, Arc::default())
        .unwrap();
    check_reader(&s, 25);
    s.insert_coverage(prepared).unwrap();
    check_reader(&s, 29);
    s.undo().unwrap();
    check_reader(&s, 25);
    s.redo().unwrap();
    check_reader(&s, 29);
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
    let path = dir.path().join("future.parquet");
    let partition = dir.path().join("part-000.parquet");
    std::fs::copy(fixture("ordinary.parquet"), &partition).unwrap();
    let mut bytes = std::fs::read(fixture("two-geometries.parquet")).unwrap();
    let pos = bytes.windows(5).position(|v| v == b"1.1.0").unwrap();
    bytes[pos..pos + 5].copy_from_slice(b"9.9.9");
    std::fs::write(&path, bytes).unwrap();
    let session = Session::new("Invalid metadata");
    assert!(session.inspect_local(dir.path()).is_err());
    assert!(session.inspect_local(&partition).is_err());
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

#[test]
fn kml_and_kmz_preserve_unicode_ids_coordinates_and_mapping() {
    let mut s = Session::new("KML wilderness");
    let plain = s.inspect_local(&fixture("trails.kml")).unwrap();
    let path = fixture("trails.kmz");
    let report = s.inspect_local(&path).unwrap();
    assert_eq!(report.layers.len(), 4);
    assert_eq!(
        plain.layers.iter().map(|l| &l.name).collect::<Vec<_>>(),
        report.layers.iter().map(|l| &l.name).collect::<Vec<_>>()
    );
    assert_eq!(report.layers[0].name, "Alpine › 森林 › Nord › Points");
    let info = &report.kml.as_ref().unwrap()[0];
    assert_eq!(info.ignored_assets, 1);
    assert_eq!(info.style.width_pt, Some(3.));
    assert_eq!(info.style.point.unwrap().to_hex(), "#cc6633");
    let selection = all(report);
    let mut rejected = selection.clone();
    rejected.layers[0].accept_warnings = false;
    assert!(
        s.capture_local(&path, rejected)
            .unwrap()
            .prepare(Default::default())
            .is_err()
    );
    let mut missing = selection.clone();
    missing.layers[0].fields.retain(|f| f.name != "kml_id");
    assert!(
        s.capture_local(&path, missing)
            .unwrap()
            .prepare(Default::default())
            .is_err()
    );
    let prepared = s
        .capture_local(&path, selection)
        .unwrap()
        .prepare(Default::default())
        .unwrap();
    let group = s.publish_local(prepared).unwrap().id;
    let saved = s.kml_imports();
    assert_eq!(saved[0].target.group, group);
    assert!(
        saved[0].layers[0]
            .warnings
            .iter()
            .any(|w| w.contains("Network links"))
    );
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("Trails.bcarto");
    s.save_package(&package).unwrap();
    drop(s);
    let reopened = Session::open_package(&package).unwrap();
    assert_eq!(reopened.kml_imports(), saved);
    let leaf = reopened
        .list_layers()
        .into_iter()
        .find(|l| l.name == "Points")
        .unwrap();
    let layer = reopened.project().layer(leaf.id.parse().unwrap()).unwrap();
    let carto_core::LayerKind::Vector {
        style,
        source: VectorSource::Table { table, .. },
        ..
    } = &layer.kind
    else {
        panic!("missing vector")
    };
    assert_eq!(
        style.simple_style().unwrap().fill.unwrap().to_hex(),
        "#cc6633"
    );
    let table = carto_data::quote_ident(table);
    let query =
        format!("SELECT kml_id,name,data_code,data_label,ST_AsText(geom),kml_z FROM {table}");
    let fields: [String; 6] = reopened
        .database()
        .unwrap()
        .conn()
        .query_row(&query, [], |r| {
            Ok([
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
            ])
        })
        .unwrap();
    assert_eq!(
        fields,
        [
            "001",
            "Crête du lac",
            "0007",
            "北",
            "POINT (5 45)",
            "[[[1200.0]]]"
        ]
    );
}

#[test]
fn refresh_preserves_prior_kml_groups_and_checks_locks() {
    let mut s = Session::new("KML refresh");
    let path = fixture("trails.kml");
    let first = all(s.inspect_local(&path).unwrap());
    let prepared = s
        .capture_local(&path, first)
        .unwrap()
        .prepare(Default::default())
        .unwrap();
    let root = s.publish_local(prepared).unwrap().id;
    let saved = s.kml_imports();
    let prior = saved[0].target.clone();
    let updated = fixture("trails-update.kml");
    let mut next = all(s.inspect_local(&updated).unwrap());
    next.refresh = Some(prior.clone());
    s.set_layer_locked(&prior.batch, true).unwrap();
    assert!(s.capture_local(&updated, next.clone()).is_err());
    s.set_layer_locked(&prior.batch, false).unwrap();
    let stop = LocalStop::default();
    let cancelled = s
        .capture_local(&updated, next.clone())
        .unwrap()
        .prepare(stop.clone())
        .unwrap();
    stop.cancel();
    assert!(s.publish_local(cancelled).is_err());
    assert_eq!(s.kml_imports(), saved);
    let prepared = s
        .capture_local(&updated, next.clone())
        .unwrap()
        .prepare(Default::default())
        .unwrap();
    assert_eq!(s.publish_local(prepared).unwrap().id, root);
    let refreshed = s.kml_imports();
    assert_eq!(refreshed.len(), 1);
    assert_ne!(refreshed[0].target.digest, prior.digest);
    assert_eq!(refreshed[0].layers.len(), 1);
    assert!(
        refreshed[0].layers[0]
            .choice
            .fields
            .iter()
            .any(|f| f.name == "data_access")
    );
    assert!(!s.layer(&prior.batch).unwrap().visible);
    assert!(s.capture_local(&updated, next).is_err());
    s.undo().unwrap();
    assert_eq!(s.kml_imports(), saved);
    assert!(s.layer(&prior.batch).unwrap().visible);
    s.redo().unwrap();
    assert_eq!(s.kml_imports(), refreshed);
}
