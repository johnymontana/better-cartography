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

#[test]
fn geographic_edit_review_uses_stable_ids_across_history_and_refresh() {
    use crate::capabilities::conformance::invoke_approved;
    use crate::{InvokeRequest, Outcome};
    use carto_core::editable::*;
    use serde_json::{Value, json};
    let (mut s, input, dir) = fixture();
    let source = input.source.to_string();
    let bytes = std::fs::read(dir.path().join("towns.geojson")).unwrap();
    let call = |session: &mut Session, operation: &str, args: Value| {
        let outcome = invoke_approved(session, InvokeRequest::new(operation, args));
        let Outcome::Success { result, .. } = outcome else {
            panic!("{operation}: {}", outcome.to_json())
        };
        result
    };
    let fork = EditRequest {
        expected_revision: s.revision(),
        edit: Edit::Fork {
            name: "Local towns".into(),
            key_column: "code".into(),
        },
    };
    assert!(
        s.editable_preview(&source, fork.clone(), Arc::new(AtomicBool::new(true)))
            .is_err()
    );
    let reviewed = call(
        &mut s,
        "data.editable.preview",
        json!({"layer_id":source,"request":fork}),
    );
    assert_eq!(generations(&s), 0);
    let created = call(
        &mut s,
        "data.editable.apply",
        json!({"layer_id":source,"review":reviewed["review"]}),
    );
    let id = created["layer_id"].as_str().unwrap();
    assert_eq!(s.project().schema_version, 27);
    assert_ne!(source, id);
    assert!(s.require_mutable_vector_data(id).is_err());
    let read = |s: &Session| s.editable_get(id, Arc::default()).unwrap();
    let original = read(&s);
    assert_eq!(
        call(&mut s, "data.editable.get", json!({"layer_id":id})),
        json!(original)
    );
    assert!(original.differences.is_empty());
    let a = original
        .features
        .iter()
        .find(|f| f.sources.contains("a"))
        .unwrap();
    let change = EditRequest {
        expected_revision: s.revision(),
        edit: Edit::MoveVertex {
            id: a.id.clone(),
            at: Vertex {
                part: 0,
                ring: 0,
                index: 0,
            },
            position: [3., 4.],
        },
    };
    let preview = s
        .editable_preview(id, change.clone(), Arc::default())
        .unwrap();
    let mut forged = preview.review.clone();
    forged.fingerprint.clear();
    assert!(s.editable_apply(id, forged, Arc::default()).is_err());
    let stale = s
        .capture_editable(id)
        .unwrap()
        .prepare(change.clone(), Arc::default())
        .unwrap();
    s.editable_apply(id, preview.review, Arc::default())
        .unwrap();
    assert!(s.insert_editable(stale).is_err());
    let moved = read(&s);
    assert_eq!(moved.render_ids, original.render_ids);
    assert_eq!(
        moved
            .features
            .iter()
            .find(|f| f.id == a.id)
            .unwrap()
            .geometry,
        Geometry::Point([3., 4.])
    );
    s.undo().unwrap();
    assert_eq!(read(&s).features, original.features);
    s.redo().unwrap();
    assert_eq!(read(&s).features, moved.features);
    s.set_column(&source, "population", "population + 1")
        .unwrap();
    let comparison = read(&s);
    assert_eq!(comparison.differences[0].state, RefreshState::Conflict);
    assert_eq!(
        comparison.differences[1].state,
        RefreshState::IncomingChanged
    );
    assert_eq!(comparison.features, moved.features);
    let path = dir.path().join("edited.bcarto");
    s.save_package(&path).unwrap();
    drop(s);
    let mut reopened = Session::open_package(&path).unwrap();
    assert_eq!(read(&reopened).differences, comparison.differences);
    let create = Edit::Create {
        geometry: Geometry::Point([0., 0.]),
        attributes: [("code".into(), Some("new".into()))].into(),
    };
    let apply = |s: &mut Session, edit: Edit| {
        let request = EditRequest {
            expected_revision: s.revision(),
            edit,
        };
        let preview = s.editable_preview(id, request, Arc::default()).unwrap();
        s.editable_apply(id, preview.review, Arc::default())
            .unwrap()
    };
    apply(
        &mut reopened,
        Edit::Resolve {
            key: "a".into(),
            choice: Resolution::KeepLocal,
        },
    );
    let pending = read(&reopened);
    assert_eq!(pending.features, comparison.features);
    assert_eq!(pending.differences, comparison.differences[1..]);
    apply(
        &mut reopened,
        Edit::Resolve {
            key: "b".into(),
            choice: Resolution::UseIncoming,
        },
    );
    let resolved = read(&reopened);
    assert!(resolved.differences.is_empty());
    assert_eq!(resolved.render_ids, original.render_ids);
    assert_eq!(
        resolved
            .features
            .iter()
            .find(|f| f.sources.contains("b"))
            .unwrap()
            .attributes["population"]
            .as_deref(),
        Some("3")
    );
    reopened.undo().unwrap();
    assert_eq!(read(&reopened).differences, pending.differences);
    reopened.redo().unwrap();
    let path = dir.path().join("reviewed.bcarto");
    reopened.save_package(&path).unwrap();
    drop(reopened);
    let mut reopened = Session::open_package(&path).unwrap();
    assert!(read(&reopened).differences.is_empty());
    // Even changing back to the original source values merits a new review.
    reopened
        .set_column(&source, "population", "population - 1")
        .unwrap();
    assert_eq!(read(&reopened).differences.len(), 2);
    let first = apply(&mut reopened, create.clone()).feature_ids.remove(0);
    let changed = apply(
        &mut reopened,
        Edit::SetAttributes {
            id: first.clone(),
            values: [("population".into(), Some("77".into()))].into(),
        },
    );
    assert_eq!(changed.feature_ids, std::slice::from_ref(&first));
    apply(&mut reopened, Edit::Delete { id: first.clone() });
    let second = apply(&mut reopened, create.clone()).feature_ids.remove(0);
    assert_ne!(first, second);
    reopened.set_layer_locked(id, true).unwrap();
    let initial = reopened.project_json().unwrap();
    assert!(
        reopened
            .editable_preview(
                id,
                EditRequest {
                    expected_revision: reopened.revision(),
                    edit: create
                },
                Arc::default()
            )
            .is_err()
    );
    assert_eq!(reopened.project_json().unwrap(), initial);
    assert_eq!(
        std::fs::read(dir.path().join("towns.geojson")).unwrap(),
        bytes
    );
}

#[test]
fn geographic_vertices_split_and_polygon_union_keep_lineage() {
    use carto_core::editable::*;
    use serde_json::json;
    fn apply(s: &mut Session, id: &str, edit: Edit) -> EditResult {
        let req = EditRequest {
            expected_revision: s.revision(),
            edit,
        };
        let prepared = s
            .capture_editable(id)
            .unwrap()
            .prepare(req, Arc::default())
            .unwrap();
        s.insert_editable(prepared).unwrap()
    }
    let dir = tempfile::tempdir().unwrap();
    let mut session = Session::new("Local boundaries");
    let fork = |s: &mut Session, name: &str, shapes: Vec<Geometry>| {
        let path = dir.path().join(format!("{name}.geojson"));
        let features:Vec<_>=shapes.into_iter().enumerate().map(|(i,g)|json!({"type":"Feature","properties":{"code":format!("item{i}"),"owner":"Lee"},"geometry":g})).collect();
        std::fs::write(
            &path,
            json!({"type":"FeatureCollection","features":features}).to_string(),
        )
        .unwrap();
        let source = s.import_vector(&path, None).unwrap().id;
        apply(
            s,
            &source,
            Edit::Fork {
                name: "Editable".into(),
                key_column: "code".into(),
            },
        )
        .layer_id
        .to_string()
    };
    // Frozen testdata/m5.5/shared-seam.csv, as native XY geometry.
    let coverage = fork(
        &mut session,
        "coverage",
        vec![
            Geometry::Polygon(vec![vec![
                [0., 0.],
                [10., 0.],
                [11., 2.],
                [9., 4.],
                [11., 6.],
                [9., 8.],
                [10., 10.],
                [0., 10.],
                [0., 0.],
            ]]),
            Geometry::Polygon(vec![vec![
                [10., 0.],
                [20., 0.],
                [20., 10.],
                [10., 10.],
                [9., 8.],
                [11., 6.],
                [9., 4.],
                [11., 2.],
                [10., 0.],
            ]]),
        ],
    );
    let inspect = |s: &Session| s.editable_get(&coverage, Arc::default()).unwrap();
    let base = inspect(&session);
    assert!(base.surface.is_some());
    let feature_id = |key: &str| {
        base.features
            .iter()
            .find(|f| f.sources.contains(key))
            .unwrap()
            .id
            .clone()
    };
    let edit = Edit::Adjust {
        change: Adjustment {
            origin: Origin::Coordinate {
                id: feature_id("item0"),
                at: Vertex {
                    part: 0,
                    ring: 0,
                    index: 3,
                },
                position: [10., 4.],
            },
            mode: MoveKind::Vertex,
            snap: Snap {
                mode: SnapMode::Off,
                unit: SnapUnit::ScreenPoints,
                tolerance: 4.,
                targets: Default::default(),
            },
            neighbor: Some(feature_id("item1")),
        },
    };
    let request = |s: &Session| EditRequest {
        expected_revision: s.revision(),
        edit: edit.clone(),
    };
    let review = session
        .editable_preview(&coverage, request(&session), Arc::default())
        .unwrap();
    assert_eq!(review.adjustment.unwrap().affected.len(), 2);
    assert_eq!(review.before.len(), 2);
    assert_eq!(review.after.len(), 2);
    session.set_layer_locked(&coverage, true).unwrap();
    assert!(
        session
            .editable_apply(&coverage, review.review, Arc::default())
            .is_err()
    );
    assert!(
        session
            .editable_preview(&coverage, request(&session), Arc::default())
            .is_err()
    );
    session.set_layer_locked(&coverage, false).unwrap();
    assert!(
        session
            .editable_preview(
                &coverage,
                request(&session),
                Arc::new(AtomicBool::new(true))
            )
            .is_err()
    );
    assert_eq!(inspect(&session).features, base.features);
    apply(&mut session, &coverage, edit);
    let moved = inspect(&session);
    for f in &moved.features {
        let Geometry::Polygon(rings) = &f.geometry else {
            panic!("expected polygon")
        };
        assert!(rings[0].contains(&[10., 4.]));
        assert!(!rings[0].contains(&[9., 4.]));
    }
    session.undo().unwrap();
    assert_eq!(inspect(&session).features, base.features);
    session.redo().unwrap();
    assert_eq!(inspect(&session).features, moved.features);

    let lines = fork(
        &mut session,
        "routes",
        vec![Geometry::LineString(vec![[0., 0.], [2., 2.]])],
    );
    let line = session
        .editable_get(&lines, Arc::default())
        .unwrap()
        .features
        .remove(0);
    let at = Vertex {
        part: 0,
        ring: 0,
        index: 0,
    };
    let add = Edit::AddVertex {
        id: line.id.clone(),
        after: at,
        position: [1., 1.],
    };
    apply(&mut session, &lines, add.clone());
    apply(
        &mut session,
        &lines,
        Edit::RemoveVertex {
            id: line.id.clone(),
            at: Vertex { index: 1, ..at },
        },
    );
    apply(&mut session, &lines, add);
    let split = apply(
        &mut session,
        &lines,
        Edit::Split {
            id: line.id.clone(),
            vertex: 1,
        },
    );
    assert_eq!(split.feature_ids.len(), 2);
    let children = session.editable_get(&lines, Arc::default()).unwrap();
    assert!(
        children
            .features
            .iter()
            .all(|f| f.parents.contains(&line.id) && f.attributes == line.attributes)
    );
    let square = |x: f64| vec![[x, 0.], [x + 5., 0.], [x + 5., 5.], [x, 5.], [x, 0.]];
    let polygons = fork(
        &mut session,
        "districts",
        vec![
            Geometry::Polygon(vec![square(0.)]),
            Geometry::Polygon(vec![square(5.)]),
        ],
    );
    let initial = session.editable_get(&polygons, Arc::default()).unwrap();
    let (a, b) = (&initial.features[0], &initial.features[1]);
    let mut resolve = Attributes::new();
    for (k, v) in &a.attributes {
        if b.attributes.get(k) != Some(v) {
            resolve.insert(k.clone(), v.clone());
        }
    }
    let merged = apply(
        &mut session,
        &polygons,
        Edit::Merge {
            left: a.id.clone(),
            right: b.id.clone(),
            resolve,
        },
    );
    let id = merged.feature_ids[0].clone();
    let before = session.project_json().unwrap();
    let invalid = Edit::AddRing {
        id: id.clone(),
        part: 0,
        ring: square(20.),
    };
    assert!(
        session
            .editable_preview(
                &polygons,
                EditRequest {
                    expected_revision: session.revision(),
                    edit: invalid
                },
                Arc::default()
            )
            .is_err()
    );
    assert_eq!(session.project_json().unwrap(), before);
    apply(
        &mut session,
        &polygons,
        Edit::AddRing {
            id: id.clone(),
            part: 0,
            ring: vec![[1., 1.], [1., 2.], [2., 2.], [2., 1.], [1., 1.]],
        },
    );
    apply(
        &mut session,
        &polygons,
        Edit::RemoveRing {
            id: id.clone(),
            part: 0,
            ring: 1,
        },
    );
    apply(
        &mut session,
        &polygons,
        Edit::AddPart {
            id: id.clone(),
            geometry: Geometry::Polygon(vec![square(20.)]),
        },
    );
    apply(
        &mut session,
        &polygons,
        Edit::RemovePart {
            id: id.clone(),
            part: 1,
        },
    );
    let state = session.editable_get(&polygons, Arc::default()).unwrap();
    assert_eq!(state.features[0].parents.len(), 2);
    assert_eq!(state.features[0].sources.len(), 2);
    let package = dir.path().join("local.bcarto");
    session.save_package(&package).unwrap();
    drop(session);
    let reopened = Session::open_package(&package).unwrap();
    assert_eq!(
        reopened
            .editable_get(&polygons, Arc::default())
            .unwrap()
            .features,
        state.features
    );
    assert_eq!(
        reopened
            .editable_get(&lines, Arc::default())
            .unwrap()
            .features,
        children.features
    );
}

#[test]
fn coverage_variants_preserve_shared_edges_and_authoritative_source() {
    use crate::capabilities::conformance::invoke_approved;
    use crate::{InvokeRequest, Outcome};
    use carto_core::{Crs, coverage::*};
    use serde_json::json;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("seam.geojson");
    let material=json!({"type":"FeatureCollection","features":[
        {"type":"Feature","properties":{"area_id":"west"},"geometry":{"type":"Polygon","coordinates":[[[0,0],[10,0],[11,2],[9,4],[11,6],[9,8],[10,10],[0,10],[0,0]]]}},
        {"type":"Feature","properties":{"area_id":"east"},"geometry":{"type":"Polygon","coordinates":[[[10,0],[20,0],[20,10],[10,10],[9,8],[11,6],[9,4],[11,2],[10,0]]]}}
    ]}).to_string();
    std::fs::write(&path, &material).unwrap();
    let mut s = Session::new("Shared seam");
    let id = s.import_vector(&path, None).unwrap().id;
    let layer_id: LayerId = id.parse().unwrap();
    let settings = CoverageSettings {
        name: "Overview".into(),
        key_column: "area_id".into(),
        min_scale: 5000.,
        target_scale: 10000.,
        max_scale: 20000.,
        unit: ToleranceUnit::PaperMillimetres,
        tolerance: 0.3,
        protected_keys: Default::default(),
        gap_metres: 0.,
        enabled: true,
    };
    let request = |s: &Session, settings: CoverageSettings| CoverageRequest {
        expected_revision: s.revision(),
        settings,
    };
    let preview = |s: &Session, settings: CoverageSettings| {
        s.coverage_preview(&id, request(s, settings), Arc::default())
    };
    // Geographic input is refused. The fixture manifest assigns these raw
    // numbers EPSG:3857. Set it explicitly without reprojecting the fixture.
    assert!(preview(&s, settings.clone()).is_err());
    let LayerKind::Vector {
        source: VectorSource::Table { crs, .. },
        ..
    } = &mut s.project.layer_mut(layer_id).unwrap().kind
    else {
        panic!()
    };
    *crs = Crs::WEB_MERCATOR;
    let source = extract_input(s.project().layer(layer_id).unwrap(), "area_id").unwrap();
    let table = quote_ident(&source.table);
    let geom = quote_ident(&source.geometry);
    let snapshot = |s: &Session| {
        source
            .snapshot(
                s.database().unwrap(),
                &TerrainReadControl::new(4 << 20).unwrap(),
            )
            .unwrap()
            .fingerprint
    };
    let basis = snapshot(&s);
    s.project.crs = Crs::WEB_MERCATOR;
    let svg = |s: &Session, width_m: f64| {
        let extent = carto_core::Bbox::new(
            10. - width_m / 2.,
            5. - width_m / 2.,
            10. + width_m / 2.,
            5. + width_m / 2.,
        );
        s.render_svg(720, 720, Some(extent), &crate::SvgOptions::default())
            .unwrap()
            .svg
    };
    let raw_overview = svg(&s, 2540.);
    let raw_detail = svg(&s, 25.4);
    let mut protected = settings.clone();
    protected.protected_keys.insert("west".into());
    assert_eq!(preview(&s, protected).unwrap().counts.changed, 0);
    assert!(
        s.coverage_preview(
            &id,
            request(&s, settings.clone()),
            Arc::new(AtomicBool::new(true))
        )
        .is_err()
    );
    let review = preview(&s, settings.clone()).unwrap();
    assert_eq!(review.ground_metres, 3.);
    assert_eq!(
        review.counts,
        CoverageCounts {
            rows: 2,
            changed: 2,
            source_vertices: 18,
            result_vertices: 10
        }
    );
    assert_eq!(review.before.bounds, review.after.bounds);
    assert_eq!(generations(&s), 0);
    let outcome = invoke_approved(
        &mut s,
        InvokeRequest::new(
            "data.coverage.apply",
            json!({"layer_id":id,"review":review.review}),
        ),
    );
    assert!(
        matches!(&outcome, Outcome::Success { .. }),
        "{}",
        outcome.to_json()
    );
    assert_eq!(s.project().schema_version, 29);
    assert_eq!(snapshot(&s), basis);
    let inspect = |s: &Session| s.coverage_get(&id, Arc::default()).unwrap();
    let initial = inspect(&s);
    let rendered = svg(&s, 2540.);
    assert_ne!(raw_overview, rendered);
    assert_eq!(rendered.matches(" data-id=").count(), 2);
    assert_eq!(raw_detail, svg(&s, 25.4));
    assert!(initial.stale.is_empty());
    // Inspect the actual simplified ring, then move an exterior corner at
    // 1:10,000. The second scale and authoritative database must not move.
    use crate::{AnchorAction, AnchorEdit, AnchorQuery, AnchorSelector, AnchorSurface};
    use carto_core::feature_override::SourcePath;
    s.project.view.extent = carto_core::Bbox::new(-1260., -1265., 1280., 1275.);
    let surface = AnchorSurface::Map {
        width: 720,
        height: 720,
    };
    let west = s.feature_geometry_inspect_row(&id, 0, None).unwrap();
    let read = |s: &Session| {
        s.feature_anchor_inspect(AnchorQuery {
            surface: surface.clone(),
            selector: AnchorSelector::Feature {
                layer_id: id.clone(),
                key: west.key.clone(),
            },
        })
        .unwrap()
        .unwrap()
    };
    let start = read(&s);
    assert_eq!(start.drawn_display.vertex_count(), 5);
    assert_eq!(start.source_display.vertex_count(), 9);
    let SourcePath::Polygon(rings) = &start.drawn_display else {
        panic!()
    };
    let (vertex, point) = rings[0]
        .iter()
        .enumerate()
        .find(|(_, p)| p[0] < 359. && p[1] < 360.)
        .unwrap();
    let edit = |s: &Session, action: AnchorAction| {
        let inspection = read(s);
        let scale = inspection.drawing.unwrap();
        assert_eq!(scale.name, "Overview");
        assert_eq!(scale.key, "west");
        AnchorEdit {
            surface: surface.clone(),
            layer_id: id.clone(),
            key: west.key.clone(),
            document_id: west.document_id.clone(),
            revision: s.revision(),
            base_hash: west.base_hash.clone(),
            drawing_token: Some(scale.token),
            action,
        }
    };
    let shift = edit(
        &s,
        AnchorAction::Move {
            vertex: vertex as u32,
            point: [point[0] - 12., point[1]],
            snap_radius: 0.,
        },
    );
    let mut missing = shift.clone();
    missing.drawing_token = None;
    assert!(s.feature_anchor_edit(missing).is_err());
    let mut resized = shift.clone();
    resized.surface = AnchorSurface::Map {
        width: 72,
        height: 72,
    };
    assert!(s.feature_anchor_edit(resized).is_err());
    let change = s.feature_anchor_edit(shift).unwrap();
    assert_eq!(change.scope, "scale:Overview");
    assert!(change.changed);
    let displaced = svg(&s, 2540.);
    assert_ne!(displaced, rendered);
    assert_eq!(raw_detail, svg(&s, 25.4));
    assert_eq!(snapshot(&s), basis);
    assert!(
        s.feature_geometry_get(&id, &west.key, None)
            .unwrap()
            .representation
            .is_none()
    );
    let moved = read(&s);
    assert_ne!(moved.drawn_display, start.drawn_display);
    assert_eq!(moved.source_display, start.source_display);
    let moved_url = dir.path().join("shift.bcarto");
    s.save_package(&moved_url).unwrap();
    let mut reopened = Session::open_package(&moved_url).unwrap();
    assert_eq!(svg(&reopened, 2540.), displaced);
    assert_eq!(svg(&reopened, 25.4), raw_detail);
    assert_eq!(snapshot(&reopened), basis);
    // A frame can override its inherited scale drawing. Resetting a second
    // time must not bring that drawing back.
    let page = reopened
        .add_page(serde_json::from_value(json!({"size_pt":[240.,240.]})).unwrap())
        .unwrap()
        .id
        .to_string();
    let frame = reopened
        .add_frame(
            &page,
            serde_json::from_value(json!({
                "at_pt":[20.,20.],"size_pt":[200.,200.],"center":[10.,5.],
                "scale_denominator":10000.,"rotation_deg":0.
            }))
            .unwrap(),
        )
        .unwrap()
        .node
        .id
        .to_string();
    let frame_surface = AnchorSurface::Frame {
        page_id: page,
        frame_id: frame,
    };
    let probe = |s: &Session| {
        s.feature_anchor_inspect(AnchorQuery {
            surface: frame_surface.clone(),
            selector: AnchorSelector::Feature {
                layer_id: id.clone(),
                key: west.key.clone(),
            },
        })
        .unwrap()
        .unwrap()
    };
    let reset_frame = |s: &Session| AnchorEdit {
        surface: frame_surface.clone(),
        layer_id: id.clone(),
        key: west.key.clone(),
        document_id: s.document_id().to_string(),
        revision: s.revision(),
        base_hash: west.base_hash.clone(),
        drawing_token: None,
        action: AnchorAction::Reset,
    };
    assert_ne!(
        probe(&reopened).drawn_display,
        probe(&reopened).source_display
    );
    assert!(
        reopened
            .feature_anchor_edit(reset_frame(&reopened))
            .unwrap()
            .changed
    );
    assert_eq!(
        probe(&reopened).drawn_display,
        probe(&reopened).source_display
    );
    assert!(
        !reopened
            .feature_anchor_edit(reset_frame(&reopened))
            .unwrap()
            .changed
    );
    assert_eq!(
        probe(&reopened).drawn_display,
        probe(&reopened).source_display
    );
    assert_eq!(svg(&reopened, 2540.), displaced);
    let mut edge = initial.variants[0].clone();
    edge.settings.max_scale = 10_000.;
    assert!(
        carto_core::coverage::at_scale(std::slice::from_ref(&edge), 10_000.000_000_000_09)
            .is_some()
    );
    assert!(carto_core::coverage::at_scale(&[edge], 10_000.1).is_none());
    drop(reopened);
    s.feature_anchor_edit(edit(&s, AnchorAction::Reset))
        .unwrap();
    assert_eq!(svg(&s, 2540.), rendered);
    s.undo().unwrap();
    assert_eq!(svg(&s, 2540.), displaced);
    s.redo().unwrap();
    assert_eq!(svg(&s, 2540.), rendered);
    assert_eq!(inspect(&s).variants, initial.variants);

    let result = quote_ident(&initial.variants[0].table);
    let areas = format!(
        "SELECT system.main.min(system.main.ST_Area(__carto_geom)),system.main.max(system.main.ST_Area(__carto_geom)),system.main.ST_Area(system.main.ST_CoverageUnion(system.main.list(__carto_geom))) FROM {result}"
    );
    let measured: (f64, f64, f64) = s
        .database()
        .unwrap()
        .conn()
        .query_row(&areas, [], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .unwrap();
    assert_eq!(measured, (100., 100., 200.));
    let mut detail = settings.clone();
    detail.name = "Detail".into();
    assert!(preview(&s, detail.clone()).is_err());
    detail.min_scale = 1.;
    detail.max_scale = 4999.;
    detail.target_scale = 100.;
    let detail = preview(&s, detail).unwrap();
    assert_eq!(detail.counts.result_vertices, 18);
    s.coverage_apply(&id, detail.review, Arc::default())
        .unwrap();
    assert_eq!(inspect(&s).variants.len(), 2);
    s.undo().unwrap();
    assert_eq!(inspect(&s).variants, initial.variants);
    s.redo().unwrap();
    let stale = preview(&s, settings.clone()).unwrap();
    s.set_layer_locked(&id, true).unwrap();
    assert!(preview(&s, settings.clone()).is_err());
    assert!(s.coverage_apply(&id, stale.review, Arc::default()).is_err());
    s.set_layer_locked(&id, false).unwrap();
    let package = dir.path().join("seam.bcarto");
    s.save_package(&package).unwrap();
    drop(s);
    let s = Session::open_package(&package).unwrap();
    let saved = inspect(&s);
    assert_eq!(saved.variants.len(), 2);
    assert!(saved.stale.is_empty());
    assert_eq!(snapshot(&s), basis);
    assert_ne!(raw_overview, svg(&s, 2540.));
    s.database().unwrap().execute_batch(&format!("UPDATE {table} SET {geom}=system.main.ST_GeomFromText('POLYGON((0 0,15 0,15 10,0 10,0 0))') WHERE area_id='west'")).unwrap();
    assert_eq!(inspect(&s).stale.len(), 2);
    assert!(preview(&s, settings.clone()).is_err());
    assert_eq!(inspect(&s).variants, saved.variants);
    // West retains one lake and an offshore island. A 0.2 m exterior
    // corridor joins the two lobes of east even at a 3 m tolerance.
    s.database().unwrap().execute_batch(&format!("UPDATE {table} SET {geom}=system.main.ST_GeomFromText(CASE WHEN area_id='west' THEN
        'MULTIPOLYGON (((0 0,10 0,11 2,9 4,11 6,9 8,10 10,0 10,0 0),(1 1,1 2,2 2,2 1,1 1)),((25 0,27 0,27 2,25 2,25 0)))'
        ELSE 'POLYGON ((10 0,20 0,20 4,21 4,21 0,23 0,23 10,21 10,21 4.2,20 4.2,20 10,10 10,9 8,11 6,9 4,11 2,10 0))' END)")).unwrap();
    let mixed = preview(&s, settings).unwrap();
    assert_eq!(mixed.after.paths.len(), 4);
    assert_eq!(mixed.counts.result_vertices, 28);
    assert_eq!(mixed.counts.changed, 2);
    assert_eq!(inspect(&s).variants, saved.variants);
    assert_eq!(std::fs::read_to_string(path).unwrap(), material);
}
