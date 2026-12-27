use super::*;
use crate::{FeatureOverridePatch, LabelOverride};
use carto_data::quote_ident;

fn fixture() -> (Session, DerivedRequest, tempfile::TempDir) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("towns.geojson");
    std::fs::write(
        &path,
        r#"{"type":"FeatureCollection","features":[
        {"type":"Feature","properties":{"code":"a","population":1},
         "geometry":{"type":"Point","coordinates":[1,1]}},
        {"type":"Feature","properties":{"code":"b","population":2},
         "geometry":{"type":"Point","coordinates":[2,2]}}]}"#,
    )
    .unwrap();
    let mut s = Session::new("Vector extracts");
    let source = s.import_vector(&path, None).unwrap().id.parse().unwrap();
    let request = DerivedRequest {
        source,
        name: "Selected towns".into(),
        key_column: "code".into(),
        keys: None,
        replace: None,
        repair: false,
        sample: None,
        process: None,
    };
    (s, request, directory)
}

fn table(session: &Session, id: LayerId) -> String {
    quote_ident(
        &extract_input(session.project().layer(id).unwrap(), "code")
            .unwrap()
            .table,
    )
}

fn generations(s: &Session) -> u64 {
    s.database().unwrap().conn().query_row(
        "SELECT count(*) FROM duckdb_tables() WHERE starts_with(table_name, '__carto_derived_spatial_')",
        [], |row| row.get(0)).unwrap()
}

#[test]
fn extraction_retries_reopens_and_undoes() {
    let (mut s, mut request, dir) = fixture();
    request.keys = Some(vec!["b".into()]);
    let estimate = s.derived_estimate(request.clone()).unwrap();
    assert_eq!((estimate.source_rows, estimate.maximum_rows), (2, 1));
    assert!(estimate.columns.contains(&"code".to_string()));
    let report = s.derived_prepare(request.clone()).unwrap();
    assert_eq!((report.added, report.rows), (1, 1));
    assert_eq!(generations(&s), 0);
    assert_eq!(s.derived_prepare(request).unwrap(), report);
    let original = s.revision();
    let result = s.derived_apply(&report).unwrap();
    assert_eq!(s.derived_apply(&report).unwrap(), result);
    assert_eq!(s.revision(), original + 1);
    assert_eq!(generations(&s), 1);
    let statuses = s.derived_list().unwrap();
    assert_eq!(statuses.len(), 1);
    assert!(!statuses[0].stale);
    assert_eq!(statuses[0].request.replace, Some(result.layer));
    assert!(
        s.require_mutable_vector_data(&result.layer.to_string())
            .is_err()
    );
    let mut forged = report.clone();
    forged.request.keys = None;
    assert!(s.derived_apply(&forged).is_err());
    s.undo().unwrap();
    assert!(s.derived_list().unwrap().is_empty());
    assert_eq!(s.list_layers().len(), 1);
    s.redo().unwrap();
    assert_eq!(s.derived_list().unwrap(), statuses);
    let path = dir.path().join("map.bcarto");
    s.save_package(&path).unwrap();
    drop(s);
    let mut reopened = Session::open_package(&path).unwrap();
    assert_eq!(reopened.derived_list().unwrap(), statuses);
    assert_eq!(reopened.derived_apply(&report).unwrap(), result);
    let code: String = reopened
        .database()
        .unwrap()
        .conn()
        .query_row(
            &format!("SELECT code FROM {}", table(&reopened, result.layer)),
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(code, "b");
    reopened
        .remove_layer(&report.request.source.to_string())
        .unwrap();
    assert!(reopened.derived_list().unwrap()[0].stale);
    assert!(reopened.project().layer(result.layer).is_some());
}

#[test]
fn reordering_preserves_keys_and_reports_conflicts() {
    let (mut s, request, _dir) = fixture();
    let source = table(&s, request.source);
    let report = s.derived_prepare(request).unwrap();
    let result = s.derived_apply(&report).unwrap();
    let id = result.layer.to_string();
    let feature = |s: &Session| -> i64 {
        s.database()
            .unwrap()
            .conn()
            .query_row(
                &format!(
                    "SELECT rowid FROM {} WHERE code='b'",
                    table(s, result.layer)
                ),
                [],
                |row| row.get(0),
            )
            .unwrap()
    };
    let render_id = feature(&s);
    s.feature_override_set(
        &id,
        "b",
        None,
        FeatureOverridePatch {
            hidden: Some(true),
            ..Default::default()
        },
    )
    .unwrap();
    s.set_label_override(
        &id,
        render_id,
        LabelOverride {
            text: Some("Town B".into()),
            ..Default::default()
        },
    )
    .unwrap();
    let prior = s.project().layer(result.layer).unwrap().clone();
    let rerun = s.derived_list().unwrap()[0].request.clone();
    s.database()
        .unwrap()
        .execute_batch(&format!(
            "CREATE TEMP TABLE reversed AS SELECT * FROM {source} ORDER BY code DESC;
         DELETE FROM {source}; INSERT INTO {source} SELECT * FROM reversed; DROP TABLE reversed"
        ))
        .unwrap();
    assert!(!s.derived_list().unwrap()[0].stale);
    let preview = s.derived_prepare(rerun.clone()).unwrap();
    assert_eq!((preview.added, preview.changed, preview.removed), (0, 0, 0));
    assert!(preview.conflicts.is_empty());
    assert_eq!(s.derived_apply(&preview).unwrap().layer, result.layer);
    assert_eq!(feature(&s), render_id);
    let current = s.project().layer(result.layer).unwrap();
    assert_eq!(current.feature_overrides, prior.feature_overrides);
    assert_eq!(current.kind.label_overrides(), prior.kind.label_overrides());
    s.undo().unwrap();
    assert_eq!(s.project().layer(result.layer), Some(&prior));
    s.database().unwrap().execute_batch(&format!(
        "DELETE FROM {source} WHERE code='a'; UPDATE {source} SET population=20 WHERE code='b'; \
         INSERT INTO {source} SELECT * REPLACE ('c' AS code) FROM {source} WHERE code='b'"
    )).unwrap();
    assert!(s.derived_list().unwrap()[0].stale);
    let blocked = s.derived_prepare(rerun).unwrap();
    assert_eq!((blocked.added, blocked.changed, blocked.removed), (1, 1, 1));
    assert_eq!(
        (blocked.affected_labels, blocked.affected_overrides),
        (1, 1)
    );
    assert!(!blocked.conflicts.is_empty());
    assert!(s.derived_apply(&blocked).is_err());
    assert_eq!(s.project().layer(result.layer), Some(&prior));
}

#[test]
fn cancelled_or_stale_preparation_keeps_the_project() {
    let (mut s, request, dir) = fixture();
    let capture = s.capture_derived(request.clone()).unwrap();
    assert!(matches!(
        capture.prepare(Arc::new(AtomicBool::new(true))),
        Err(SessionError::Cancelled)
    ));
    let token = Arc::new(AtomicBool::new(false));
    let prepared = s
        .capture_derived(request.clone())
        .unwrap()
        .prepare(token.clone())
        .unwrap();
    token.store(true, Ordering::Release);
    assert!(matches!(
        s.insert_derived(prepared),
        Err(SessionError::Cancelled)
    ));
    let prepared = s
        .capture_derived(request.clone())
        .unwrap()
        .prepare(Arc::default())
        .unwrap();
    let doc = dir.path().join("prior.bcarto");
    s.save_package(&doc).unwrap();
    let mut other = Session::open_package(&doc).unwrap();
    assert!(other.insert_derived(prepared).is_err());
    assert_eq!(generations(&other), 0);
    let prepared = s
        .capture_derived(request.clone())
        .unwrap()
        .prepare(Arc::default())
        .unwrap();
    s.rename_layer(&request.source.to_string(), "Renamed")
        .unwrap();
    assert!(s.insert_derived(prepared).is_err());
    s.set_layer_locked(&request.source.to_string(), true)
        .unwrap();
    assert!(s.capture_derived(request).is_err());
    assert_eq!(generations(&s), 0);
    assert!(s.derived_list().unwrap().is_empty());
}

#[test]
fn duplicate_or_null_key_is_refused() {
    let (s, mut request, _dir) = fixture();
    let source = table(&s, request.source);
    request.keys = Some(vec!["a".into(), "a".into()]);
    assert!(s.capture_derived(request.clone()).is_err());
    request.keys = Some(vec!["nonexistent".into()]);
    assert!(
        !s.derived_prepare(request.clone())
            .unwrap()
            .conflicts
            .is_empty()
    );
    request.keys = None;
    for value in ["'same'", "NULL", "''", "repeat('x',257)"] {
        s.database()
            .unwrap()
            .execute_batch(&format!("UPDATE {source} SET code={value}"))
            .unwrap();
        assert!(s.derived_prepare(request.clone()).is_err());
        assert_eq!(generations(&s), 0);
    }
}

#[test]
fn changed_schema_and_abandoned_rerun_leave_saved_generation_usable() {
    let (mut s, request, dir) = fixture();
    let source = table(&s, request.source);
    let first = s
        .capture_derived(request)
        .unwrap()
        .prepare(Arc::default())
        .unwrap();
    let published = s.insert_derived(first).unwrap();
    let rerun = s.derived_list().unwrap()[0].request.clone();
    let doc = dir.path().join("committed.bcarto");
    s.save_package(&doc).unwrap();
    s.database()
        .unwrap()
        .execute_batch(&format!("ALTER TABLE {source} ADD COLUMN extra VARCHAR"))
        .unwrap();
    let abandoned = s
        .capture_derived(rerun)
        .unwrap()
        .prepare(Arc::default())
        .unwrap();
    assert!(abandoned.report().schema_changed);
    assert!(!abandoned.report().conflicts.is_empty());
    drop(abandoned);
    assert_eq!(generations(&s), 1);
    drop(s);
    let prior = Session::open_package(&doc).unwrap();
    assert_eq!(generations(&prior), 1);
    assert_eq!(prior.derived_list().unwrap()[0].layer, published.layer);
    assert!(!prior.derived_list().unwrap()[0].stale);
}

fn geometry_fixture(name: &str) -> (Session, GeometryCheckRequest) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../testdata/m5.5")
        .join(format!("geometry-{name}.geojson"));
    let mut session = Session::new("Geometry diagnostics");
    let layer = session.import_vector(&path, None).unwrap();
    (
        session,
        GeometryCheckRequest {
            source: layer.id.parse().unwrap(),
            key_column: "code".into(),
            coverage_tolerance: None,
        },
    )
}

fn repair(check: &GeometryCheckRequest) -> DerivedRequest {
    DerivedRequest {
        source: check.source,
        key_column: check.key_column.clone(),
        keys: None,
        name: "Repaired features".into(),
        replace: None,
        repair: true,
        sample: None,
        process: None,
    }
}

#[test]
fn inspection_distinguishes_invalid_empty_collapsed_and_duplicate_features() {
    use carto_data::derived_vector::extract::geometry::GeometryProblem::*;
    let (s, mut request) = geometry_fixture("defects");
    let source = table(&s, request.source);
    s.database().unwrap().execute_batch(&format!(
        "INSERT INTO {source} (code,label,geom) VALUES ('empty','No coordinates',ST_GeomFromText('POLYGON EMPTY')::GEOMETRY('EPSG:4326'))"
    )).unwrap();
    request.coverage_tolerance = Some(0.);
    let initial = s.revision();
    let check = s.geometry_check(request.clone()).unwrap();
    assert_eq!(check, s.geometry_check(request.clone()).unwrap());
    assert_eq!(check.revision, initial);
    assert_eq!(s.revision(), initial);
    let report = check.findings;
    assert_eq!(
        (report.rows, report.invalid, report.empty_or_missing),
        (9, 4, 2)
    );
    assert!(!report.coverage_checked);
    assert_eq!(report.problem_count, 9);
    assert_eq!(
        report
            .diagnostics
            .iter()
            .map(|d| (d.key.as_str(), d.reason))
            .collect::<Vec<_>>(),
        vec![
            ("bow", SelfIntersection),
            ("collapse", Collapsed),
            ("empty", Empty),
            ("hole", InvalidHoles),
            ("line", Collapsed),
            ("missing", Missing),
            ("repeat", DuplicateVertices),
            ("same1", DuplicateGeometry),
            ("same2", DuplicateGeometry)
        ]
    );
    assert_eq!(report.diagnostics[0].bounds, Some([0., 0., 2., 2.]));
    assert_eq!(report.diagnostics[2].bounds, None);
    let review = s.derived_prepare(repair(&request)).unwrap();
    let details = review.repair.unwrap();
    assert_eq!(details.empty_or_missing, 2);
    assert!(details.changes.iter().any(|change| change.key == "empty"
        && change.before == change.after
        && change.empty_or_missing));
    assert_eq!(generations(&s), 0);
}

#[test]
fn coverage_distinguishes_gaps_overlaps_and_contacts() {
    use carto_data::derived_vector::extract::geometry::GeometryProblem::*;
    let (s, mut request) = geometry_fixture("coverage");
    let individual = s.geometry_check(request.clone()).unwrap().findings;
    assert!(!individual.coverage_checked);
    assert_eq!((individual.problem_count, individual.invalid), (0, 0));
    request.coverage_tolerance = Some(0.);
    let edges = s.geometry_check(request.clone()).unwrap().findings;
    assert!(edges.coverage_checked);
    assert_eq!(edges.diagnostics.len(), 1);
    assert_eq!(edges.diagnostics[0].reason, Overlap);
    request.coverage_tolerance = Some(0.1);
    let gaps = s.geometry_check(request.clone()).unwrap().findings;
    assert_eq!(
        gaps.diagnostics
            .iter()
            .map(|d| (d.key.as_str(), d.neighbor.as_deref(), d.reason))
            .collect::<Vec<_>>(),
        vec![("a", Some("b"), Overlap), ("b", Some("c"), NarrowGap)]
    );
    assert_eq!(gaps.diagnostics[1].bounds, Some([2., 0., 2.03, 1.]));
    request.coverage_tolerance = Some(-1.);
    assert!(s.geometry_check(request.clone()).is_err());
    // Coverage conflicts do not authorize a rewrite of valid polygons.
    let review = s.derived_prepare(repair(&request)).unwrap();
    assert!(!review.conflicts.is_empty());
}

#[test]
fn repair_preview_preserves_attributes_and_originals() {
    let (mut s, check) = geometry_fixture("defects");
    let initial = s.geometry_check(check.clone()).unwrap();
    let request = repair(&check);
    let report = s.derived_prepare(request.clone()).unwrap();
    assert!(report.conflicts.is_empty());
    let details = report.repair.as_ref().unwrap();
    assert_eq!(
        (
            report.rows,
            details.changed,
            details.collapsed,
            details.empty_or_missing
        ),
        (8, 4, 2, 1)
    );
    let bow = details
        .changes
        .iter()
        .find(|change| change.key == "bow")
        .unwrap();
    assert_eq!(bow.before.as_ref().unwrap().area, 0.);
    let repaired = bow.after.as_ref().unwrap();
    assert_eq!(
        (
            repaired.geometry_type.as_str(),
            repaired.pieces,
            repaired.area
        ),
        ("MULTIPOLYGON", 2, 2.)
    );
    let mut forged = report.clone();
    forged.repair.as_mut().unwrap().changes.clear();
    assert!(s.derived_apply(&forged).is_err());
    let result = s.derived_apply(&report).unwrap();
    let id = result.layer;
    let status = s.derived_list().unwrap().remove(0);
    assert!(status.request.repair && !status.stale);
    assert_eq!(status.snapshot, initial.snapshot);
    assert_eq!(
        s.geometry_check(check.clone()).unwrap().findings,
        initial.findings
    );
    let target = table(&s, id);
    let retained:u64=s.database().unwrap().conn().query_row(&format!(
        "SELECT count(*) FROM {target} a JOIN {} b ON a.code=b.code AND a.label=b.label WHERE a.geom IS NULL OR ST_IsValid(a.geom)",
        table(&s,check.source)),[],|r| r.get(0)).unwrap();
    assert_eq!(retained, 8);
    s.undo().unwrap();
    assert!(s.project().layer(id).is_none());
    s.redo().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("repaired.bcarto");
    s.save_package(&path).unwrap();
    drop(s);
    let mut reopened = Session::open_package(&path).unwrap();
    assert_eq!(reopened.derived_list().unwrap()[0], status);
    let mut wrong_mode = status.request.clone();
    wrong_mode.repair = false;
    assert!(reopened.derived_prepare(wrong_mode).is_err());
    let prior = reopened.derived_prepare(status.request.clone()).unwrap();
    let source = table(&reopened, check.source);
    reopened
        .database()
        .unwrap()
        .execute_batch(&format!(
            "UPDATE {source} SET label='Updated' WHERE code='bow'"
        ))
        .unwrap();
    assert!(reopened.derived_list().unwrap()[0].stale);
    assert!(reopened.derived_apply(&prior).is_err());
    let changed = reopened.derived_prepare(status.request).unwrap();
    assert_eq!(changed.changed, 1);
    assert_eq!(reopened.derived_apply(&changed).unwrap().layer, id);
}

#[test]
fn repair_checks_cancellation_locks_revisions_and_unsupported_inputs() {
    let (mut s, check) = geometry_fixture("defects");
    let mut request = repair(&check);
    request.keys = Some(vec!["bow".into()]);
    let stop = Arc::new(AtomicBool::new(false));
    let capture = s.capture_geometry(check.clone(), stop.clone()).unwrap();
    stop.store(true, Ordering::Release);
    assert!(matches!(capture.run(), Err(SessionError::Cancelled)));
    assert!(matches!(
        s.derived_prepare_with_cancel(request.clone(), stop),
        Err(SessionError::Cancelled)
    ));
    let prepared = s
        .capture_derived(request.clone())
        .unwrap()
        .prepare(Arc::default())
        .unwrap();
    assert_eq!(prepared.report().rows, 1);
    s.set_layer_locked(&check.source.to_string(), true).unwrap();
    assert!(s.insert_derived(prepared).is_err());
    assert!(s.geometry_check(check.clone()).is_err());
    assert!(s.derived_prepare(request.clone()).is_err());
    s.set_layer_locked(&check.source.to_string(), false)
        .unwrap();
    let source = table(&s, check.source);
    s.database().unwrap().execute_batch(&format!(
        "UPDATE {source} SET geom=ST_GeomFromText('POLYGON Z ((0 0 1,2 2 1,2 0 1,0 2 1,0 0 1))')::GEOMETRY('EPSG:4326') WHERE code='bow'")).unwrap();
    assert!(
        s.derived_prepare(request)
            .unwrap_err()
            .to_string()
            .contains("2D")
    );
    assert_eq!(generations(&s), 0);
}
