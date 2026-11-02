use super::*;
use crate::{InvokeRequest, Outcome};
use serde_json::{Value, json};
use std::fs;
fn invoke(s: &mut Session, op: &str, args: Value) -> Value {
    let r = InvokeRequest::new(op, args);
    let mut outcome = s.invoke(r.clone());
    if let Outcome::NeedsApproval { approval_id, .. } = outcome {
        s.grant_approval(&approval_id).unwrap();
        outcome = s.invoke(InvokeRequest {
            approval_id: Some(approval_id),
            ..r
        });
    }
    match outcome {
        Outcome::Success { result, .. } => result,
        other => panic!("{op}: {other:?}"),
    }
}

fn agent_work(s: &mut Session, operation: &str, args: Value) -> Value {
    use crate::PreparedInvocation;
    let run = s.begin_agent_run(&s.document_id().to_string()).unwrap();
    let request = InvokeRequest::new(operation, args);
    let prepared = match s.prepare_agent_invocation(&run, request.clone()) {
        PreparedInvocation::Complete(outcome) => {
            let outcome = outcome.into_outcome();
            let Outcome::NeedsApproval { approval_id, .. } = outcome else {
                panic!("{operation} did not capture a worker: {outcome:?}")
            };
            s.grant_agent_approval(&run, &approval_id).unwrap();
            s.prepare_agent_invocation(
                &run,
                InvokeRequest {
                    approval_id: Some(approval_id),
                    ..request
                },
            )
        }
        worker => worker,
    };
    let PreparedInvocation::Analysis(work) = prepared else {
        panic!("{operation} is not an off-lock worker")
    };
    let finished = work
        .run()
        .unwrap_or_else(|e| panic!("{operation}: {}", e.to_json()));
    match finished.finish(s).into_outcome() {
        Outcome::Success { result, .. } => result,
        other => panic!("{operation}: {other:?}"),
    }
}

fn prepare(s: &Session, dir: &Path, id: Uuid) -> PreparedIntake {
    let ctl = TerrainReadControl::new(32 << 20).unwrap();
    // GPKG is already covered by raster and OGR controls; this portable
    // collection exercises multi-output and independently typed X/Y choices.
    let path = dir.join("records.csv");
    fs::write(&path, "id,x,y\n0012,-114,46\n0020,-115,47\n").unwrap();
    let inspected = s
        .capture_local_intake(&path, dir, id, ctl)
        .unwrap()
        .inspect()
        .unwrap();
    let snapshot = inspected.inspection.snapshot_sha256.clone();
    let base = TableSelection {
        read_policy: None,
        member: "records.csv".into(),
        layer: "records".into(),
        fields: None,
        missing_crs: None,
        geometry: GeometrySelection::AttributeTable,
    };
    let controls = TableSelection {
        missing_crs: Some("EPSG:4326".into()),
        geometry: GeometrySelection::Xy {
            x: "x".into(),
            y: "y".into(),
        },
        ..base.clone()
    };
    let choices = LocalSelection {
        name: "Original lookout records".into(),
        expected_snapshot_sha256: snapshot,
        outputs: vec![
            IntakeChoice::Table {
                name: "Lookout locations".into(),
                selection: controls,
            },
            IntakeChoice::Table {
                name: "Source attributes".into(),
                selection: base,
            },
        ],
    };
    inspected.prepare(choices).unwrap()
}

#[test]
fn local_intake_publishes_original_spatial_and_attribute_tables_together_and_reopens() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Session::new("Local map");
    let id = Uuid::new_v4();
    let initial_view = s.view_extent();
    let captured = prepare(&s, dir.path(), id);
    let token = captured.review.digest.clone();
    assert!(s.database().is_none());
    assert_eq!(s.project().layers.len(), 0);
    let before = s.revision();
    s.commit_local_intake(captured, &token).unwrap();
    assert_eq!(s.revision(), before + 1);
    assert_eq!(s.project().layers.len(), 1);
    let record = s.project().local_intakes[&id].clone();
    assert_eq!(record.outputs.len(), 2);
    let LocalIntakeStorage::Table { table, spatial, .. } = &record.outputs[1].storage else {
        panic!()
    };
    assert!(spatial.is_none());
    assert_ne!(s.view_extent(), initial_view);
    let mut project: serde_json::Value = serde_json::from_str(&s.project_json().unwrap()).unwrap();
    let source = &mut project["local_intakes"][id.to_string()];
    source["members"][0]["bytes"] = serde_json::json!(777);
    assert!(serde_json::from_value::<Project>(project).is_err());
    let mut project: serde_json::Value = serde_json::from_str(&s.project_json().unwrap()).unwrap();
    project["derived_results"] = serde_json::json!({});
    assert!(serde_json::from_value::<Project>(project).is_err());
    let t = table.clone();
    assert_eq!(s.database().unwrap().row_count(&t).unwrap(), 2);
    let p = dir.path().join("records.bcarto");
    s.save_package(&p).unwrap();
    let reopened = Session::open_package(&p).unwrap();
    assert_eq!(reopened.project().local_intakes[&id], record);
    assert_eq!(reopened.database().unwrap().row_count(&t).unwrap(), 2);
    assert_eq!(reopened.project().schema_version, 19);
    s.undo().unwrap();
    assert_eq!(s.view_extent(), initial_view);
    assert!(s.project().layers.is_empty());
    assert!(s.project().local_intakes.is_empty());
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&s.project_json().unwrap()).unwrap()["schema_version"],
        6
    );
    let undone = dir.path().join("undone.bcarto");
    s.save_package(&undone).unwrap();
    assert!(
        Session::open_package(&undone)
            .unwrap()
            .database()
            .unwrap()
            .row_count(&t)
            .is_err()
    );
    s.redo().unwrap();
    assert_eq!(s.project().local_intakes[&id].outputs.len(), 2);
}
#[test]
fn local_intake_stale_locked_and_stopped_preparations_leave_no_database_or_receipt() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Session::new("Local map");
    let before = s.revision();
    let locked = prepare(&s, dir.path(), Uuid::new_v4());
    let token = locked.review.digest.clone();
    s.set_terrain_edit_permission(false);
    assert!(s.commit_local_intake(locked, &token).is_err());
    assert_eq!(s.revision(), before);
    assert!(s.database().is_none());
    let readonly = prepare(&s, dir.path(), Uuid::new_v4());
    let token = readonly.review.digest.clone();
    assert!(s.commit_local_intake(readonly, &token).is_err());
    assert_eq!(s.revision(), before);
    s.set_terrain_edit_permission(true);
    let stopped = prepare(&s, dir.path(), Uuid::new_v4());
    let token = stopped.review.digest.clone();
    stopped.basis.lease.cancel();
    assert!(s.commit_local_intake(stopped, &token).is_err());
    assert!(s.database().is_none());
    assert!(!s.can_undo());
    let stale = prepare(&s, dir.path(), Uuid::new_v4());
    let token = stale.review.digest.clone();
    s.add_page(serde_json::from_value(serde_json::json!({"size_pt":[100,100]})).unwrap())
        .unwrap();
    let revision = s.revision();
    assert!(s.commit_local_intake(stale, &token).is_err());
    assert_eq!(s.revision(), revision);
    assert!(s.database().is_none());
    assert!(s.project().layers.is_empty());
    assert!(s.project().local_intakes.is_empty());
}

#[test]
fn controlled_local_intake_inspects_and_publishes_reviewed_originals() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("original.csv");
    fs::write(&file, "code,name\n0012,A\n0045,B\n").unwrap();
    let mut s = Session::new("Original");
    assert_eq!(
        invoke(&mut s, "data.intake.get_matrix", json!({}))["version"],
        2
    );
    let inspection = invoke(
        &mut s,
        "data.intake.describe",
        json!({"path":file,"scratch_directory":temp.path()}),
    );
    let id = Uuid::new_v4();
    let args = json!({"path":file,"scratch_directory":temp.path(),"operation_id":id,"selection":{"name":"North sites","expected_snapshot_sha256":inspection["snapshot_sha256"],"outputs":[{"kind":"table","name":"Original attributes","selection":{"member":"original.csv","layer":"original","geometry":{"type":"attribute_table"}}}]}});
    let preview = invoke(&mut s, "data.intake.preview", args.clone());
    assert!(s.database().is_none());
    assert!(s.project.local_intakes.is_empty());
    let mut accepted = args.clone();
    accepted["preview_digest"] = preview["digest"].clone();
    assert_eq!(
        invoke(&mut s, "data.intake.import", accepted.clone()),
        id.to_string()
    );
    let revision = s.revision();
    fs::remove_file(file).unwrap();
    // The persisted successful receipt can be retried without rereading the original.
    let mut outcome = s.invoke(InvokeRequest::new("data.intake.import", accepted.clone()));
    if let Outcome::NeedsApproval { approval_id, .. } = outcome {
        s.grant_approval(&approval_id).unwrap();
        outcome = s.invoke(InvokeRequest {
            approval_id: Some(approval_id),
            ..InvokeRequest::new("data.intake.import", accepted)
        });
    }
    assert!(
        matches!(outcome, Outcome::Success { .. } | Outcome::Unchanged { .. }),
        "{outcome:?}"
    );
    assert_eq!(s.revision(), revision);
    assert_eq!(
        invoke(&mut s, "data.intake.list", json!({}))[0]["outputs"][0]["storage"]["rows"],
        2
    );
}

#[test]
fn agent_local_intake_runs_off_lock_and_gates_stop_close_and_stale_publication() {
    use crate::{AgentRunControl, InvokeRequest, Outcome, PreparedInvocation};
    use serde_json::{Value, json};
    fn worker(
        s: &mut Session,
        run: &AgentRunControl,
        op: &str,
        args: Value,
    ) -> Box<crate::analysis_invocation::AnalysisInvocation> {
        let mut request = InvokeRequest::new(op, args);
        let mut response = s.prepare_agent_invocation(run, request.clone());
        if let PreparedInvocation::Complete(v) = response {
            let Outcome::NeedsApproval { approval_id, .. } = v.into_outcome() else {
                panic!("expected approval or detached work for {op}")
            };
            s.grant_agent_approval(run, &approval_id).unwrap();
            request.approval_id = Some(approval_id);
            response = s.prepare_agent_invocation(run, request);
        }
        let PreparedInvocation::Analysis(work) = response else {
            panic!("expected detached work for {op}")
        };
        work
    }
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("observations.csv");
    fs::write(&path, "code,name\n0012,First\n0045,Second\n").unwrap();
    for case in ["publish", "stop", "close", "revise"] {
        let mut s = Session::new("Local intake owner");
        let run = s.begin_agent_run(&s.document_id().to_string()).unwrap();
        let args = json!({"path":path,"scratch_directory":d.path()});
        let inspect = worker(&mut s, &run, "data.intake.describe", args.clone())
            .run()
            .unwrap_or_else(|e| panic!("{}", e.to_json()))
            .finish(&mut s);
        let Outcome::Success {
            result: inspection, ..
        } = inspect.into_outcome()
        else {
            panic!("inspection was not delivered")
        };
        let id = Uuid::new_v4();
        let mut args = json!({"path":path,"scratch_directory":d.path(),"operation_id":id,
            "selection":{"name":"Intake","expected_snapshot_sha256":inspection["snapshot_sha256"],
                "outputs":[{"kind":"table","name":"Observations","selection":{"member":"observations.csv","layer":"observations","geometry":{"type":"attribute_table"}}}]}});
        let review = worker(&mut s, &run, "data.intake.preview", args.clone())
            .run()
            .unwrap_or_else(|e| panic!("{}", e.to_json()))
            .finish(&mut s);
        let Outcome::Success { result: review, .. } = review.into_outcome() else {
            panic!("preview was not delivered")
        };
        args["preview_digest"] = review["digest"].clone();
        let staged = worker(&mut s, &run, "data.intake.import", args)
            .run()
            .unwrap_or_else(|e| panic!("{}", e.to_json()));
        assert!(!s.can_undo());
        assert!(s.database().is_none());
        match case {
            "stop" => {
                run.stop();
            }
            "close" => s.agent_document_control().invalidate(),
            "revise" => {
                s.add_page(serde_json::from_value(json!({"size_pt":[100,100]})).unwrap())
                    .unwrap();
            }
            _ => {}
        };
        let revision = s.revision();
        let outcome = staged.finish(&mut s).into_outcome();
        if case == "publish" {
            assert!(matches!(outcome, Outcome::Success { .. }));
            assert_eq!(s.revision(), revision + 1);
            assert!(s.project.local_intakes.contains_key(&id));
            s.undo().unwrap();
            assert!(s.project.local_intakes.is_empty());
        } else {
            assert!(matches!(
                (case, outcome),
                ("stop", Outcome::Cancelled { .. })
                    | ("close", Outcome::Denied { .. })
                    | ("revise", Outcome::StaleRevision { .. })
            ));
            assert_eq!(s.revision(), revision);
            assert!(s.project.local_intakes.is_empty());
            assert!(s.database().is_none());
        }
    }
}

#[test]
fn controlled_intake_reuses_the_reviewed_delimited_range() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("roster.csv");
    fs::write(&path, b"source;;;\nid;name;x;y\n00001;\"Baptiste; West\";-113.8;47.9\n00002;Th\xf3ma;-114.2;48.3\n").unwrap();
    let mut s = Session::new("Seasonal candidates");
    let file = json!({"path":path,"scratch_directory":dir.path()});
    let inspection = invoke(&mut s, "data.intake.describe", file.clone());
    let hash = inspection["snapshot_sha256"].clone();
    let member = "roster.csv";
    let layer = "roster";
    let policy =
        json!({"kind":"delimited","encoding":"latin1","delimiter":"semicolon","header_row":2});
    let mut args = file.clone();
    args["range"] =
        json!({"member":member,"layer":layer,"expected_snapshot_sha256":hash,"policy":policy});
    let preview = agent_work(&mut s, "data.intake.preview_range", args);
    assert_eq!(preview["sample"][0]["values"][0], "00001");
    assert_eq!(preview["sample"][0]["values"][1], "Baptiste; West");
    assert_eq!(preview["sample"][1]["values"][1], "Thóma");
    let mut args = file;
    args["operation_id"] = json!(Uuid::new_v4());
    args["selection"] = json!({"name":"Roster","expected_snapshot_sha256":hash,"outputs":[{"kind":"table","name":"Candidate points","selection":{"member":member,"layer":layer,"read_policy":policy,"fields":[{"name":"id","policy":"text"},{"name":"name","policy":"preserve"}],"geometry":{"type":"xy","x":"x","y":"y"},"missing_crs":"EPSG:4326"}}]});
    let reviewed = invoke(&mut s, "data.intake.preview", args.clone());
    args["preview_digest"] = reviewed["digest"].clone();
    invoke(&mut s, "data.intake.import", args);
    assert_eq!(s.project.schema_version, 25);
    s.undo().unwrap();
    assert!(s.project.local_intakes.is_empty());
    s.redo().unwrap();
    let doc = dir.path().join("Sites.bcarto");
    s.save_package(&doc).unwrap();
    let s = Session::open_package(&doc).unwrap();
    let out = &s.inspect_local_intakes()[0].outputs[0].storage;
    let LocalIntakeStorage::Table {
        table,
        read_policy,
        rows,
        ..
    } = out
    else {
        panic!()
    };
    assert_eq!(*rows, 2);
    assert_eq!(serde_json::to_value(read_policy).unwrap(), policy);
    let name: String =
        s.db.as_ref()
            .unwrap()
            .conn()
            .query_row(
                &format!(
                    "SELECT name FROM {} WHERE id='00002'",
                    carto_data::quote_ident(table)
                ),
                [],
                |r| r.get(0),
            )
            .unwrap();
    assert_eq!(name, "Thóma");
}

#[test]
fn reviewed_join_copies_exact_intake_fields_and_rejects_conflicting_keys() {
    use crate::joins::{JoinSource, TableJoinRequest};
    let dir = tempfile::tempdir().unwrap();
    let mut session = Session::new("Lookout staffing records");
    let id = Uuid::new_v4();
    let prepared = prepare(&session, dir.path(), id);
    let accepted = prepared.review.digest.clone();
    session.commit_local_intake(prepared, &accepted).unwrap();
    let layer = session.project.layers[0].id;
    let target = session
        .layer_table(&layer.to_string())
        .unwrap()
        .0
        .to_string();
    let table = carto_core::intake::table_name(session.project.local_intakes[&id].generation, 1);
    let make = |revision, source, key: &str, field: &str| TableJoinRequest {
        revision,
        layer,
        source,
        key: "id".into(),
        other_key: key.into(),
        columns: vec![field.into()],
        prefix: Some("season_".into()),
    };
    let ctl = || TerrainReadControl::new(32 << 20).unwrap();
    let source = JoinSource::Intake {
        intake_id: id,
        output: 1,
    };
    let request = make(session.revision(), source, "id", "x");
    let args = json!({"layer_id":layer.to_string(), "request":request});
    let native = session.prepare_table_join_review(&request, ctl()).unwrap();
    let review = agent_work(&mut session, "data.join.preview_keys", args.clone());
    assert_eq!(review, serde_json::to_value(&native.review).unwrap());
    assert_eq!(review["audit"]["cardinality"], "one_to_one");
    assert_eq!(review["audit"]["matched_layer_rows"], 2);
    assert_eq!(review["columns"][0][1], "season_x");
    drop(native);
    let mut apply = args;
    apply["preview_digest"] = review["preview_digest"].clone();
    let joined = agent_work(&mut session, "data.join.apply_reviewed", apply);
    assert_eq!(joined["matched"], 2);
    let values = format!(
        "SELECT id,season_x FROM {} ORDER BY id",
        carto_data::quote_ident(&target)
    );
    let expected = session.database().unwrap().query_json(&values).unwrap();
    assert_eq!(expected.len(), 2);
    assert!(expected[0].contains("-114") && expected[1].contains("-115"));
    assert_eq!(session.database().unwrap().row_count(&table).unwrap(), 2);
    let package = dir.path().join("Staffing.bcarto");
    session.save_package(&package).unwrap();
    assert_eq!(
        Session::open_package(&package)
            .unwrap()
            .database()
            .unwrap()
            .query_json(&values)
            .unwrap(),
        expected
    );
    session.undo().unwrap();
    assert!(
        !session
            .database()
            .unwrap()
            .describe(&target)
            .unwrap()
            .iter()
            .any(|c| c.name == "season_x")
    );
    assert_eq!(session.database().unwrap().row_count(&table).unwrap(), 2);
    session.redo().unwrap();
    assert_eq!(
        session.database().unwrap().query_json(&values).unwrap(),
        expected
    );
    let file = dir.path().join("seasons.csv");
    fs::write(&file, "code,staffed\n0012,yes\n0012,no\n").unwrap();
    let external = make(
        session.revision(),
        JoinSource::File { path: file.clone() },
        "code",
        "staffed",
    );
    let conflicted = session.prepare_table_join_review(&external, ctl()).unwrap();
    assert_eq!(conflicted.review.audit.duplicate_source_keys, 1);
    let accepted = conflicted.review.preview_digest.clone();
    assert!(
        session
            .commit_reviewed_table_join(conflicted, &accepted)
            .is_err()
    );
    fs::write(&file, "code,staffed\n0012,yes\n0020,no\n").unwrap();
    let first = session
        .prepare_table_join_review(&external, ctl())
        .unwrap()
        .review
        .preview_digest
        .clone();
    fs::write(&file, "code,staffed\n0012,no\n0020,yes\n").unwrap();
    let changed = session.prepare_table_join_review(&external, ctl()).unwrap();
    assert_ne!(first, changed.review.preview_digest);
    assert!(session.commit_reviewed_table_join(changed, &first).is_err());
    assert!(
        !session
            .database()
            .unwrap()
            .describe(&target)
            .unwrap()
            .iter()
            .any(|c| c.name == "season_staffed")
    );
}

#[test]
fn reviewed_refresh_preserves_mapping_identity_and_previous_values() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("roster.csv");
    fs::write(
        &path,
        "editor supplied\nid;name\n00001;Thoma\n00002;Baptiste\n",
    )
    .unwrap();
    let mut s = Session::new("Seasonal evidence");
    let paths = json!({"path":path,"scratch_directory":dir.path()});
    let inspected = invoke(&mut s, "data.intake.describe", paths.clone());
    let intake = Uuid::new_v4();
    let mut args = paths.clone();
    args["operation_id"] = json!(intake);
    args["selection"] = json!({"name":"Seasonal evidence","expected_snapshot_sha256":inspected["snapshot_sha256"],"outputs":[{"kind":"table","name":"Roster","selection":{"member":"roster.csv","layer":"roster","fields":[{"name":"id","policy":"text"},{"name":"name","policy":"preserve"}],"geometry":{"type":"attribute_table"},"read_policy":{"kind":"delimited","delimiter":"semicolon","encoding":"utf8","header_row":2}}}]});
    let reviewed = invoke(&mut s, "data.intake.preview", args.clone());
    args["preview_digest"] = reviewed["digest"].clone();
    invoke(&mut s, "data.intake.import", args);
    let before = s.project.local_intakes[&intake].clone();
    fs::write(
        &path,
        "reissued\nid;name\n00001;Thoma Mountain\n00003;Skookum\n",
    )
    .unwrap();
    let mut args = paths.clone();
    args["request"] = json!({"intake_id":intake,"revision":s.revision(),"keys":["id"]});
    let report = agent_work(&mut s, "data.intake.preview_refresh", args.clone());
    assert_eq!(report["outputs"][0]["conflicts"], json!([]));
    let delta = &report["outputs"][0]["changes"];
    assert_eq!(delta["added_examples"], json!(["00003"]));
    assert_eq!(delta["removed_examples"], json!(["00002"]));
    assert_eq!(delta["changed_examples"], json!(["00001"]));
    assert_eq!(before, s.project.local_intakes[&intake]);
    args["preview_digest"] = report["digest"].clone();
    agent_work(&mut s, "data.intake.apply_refresh", args);
    let after = s.project.local_intakes[&intake].clone();
    assert_ne!(after.generation, before.generation);
    assert_eq!(after.id, before.id);
    let LocalIntakeStorage::Table {
        table,
        read_policy,
        fields,
        ..
    } = &after.outputs[0].storage
    else {
        panic!()
    };
    let LocalIntakeStorage::Table {
        read_policy: old_policy,
        fields: old_fields,
        ..
    } = &before.outputs[0].storage
    else {
        panic!()
    };
    assert_eq!(read_policy, old_policy);
    assert_eq!(fields, old_fields);
    let value = |s: &Session| {
        s.database()
            .unwrap()
            .conn()
            .query_row(
                &format!(
                    "SELECT name FROM {} WHERE id = '00001'",
                    carto_data::quote_ident(table)
                ),
                [],
                |r| r.get::<_, String>(0),
            )
            .unwrap()
    };
    assert_eq!(value(&s), "Thoma Mountain");
    s.undo().unwrap();
    assert_eq!(&s.project.local_intakes[&intake], &before);
    s.redo().unwrap();
    assert_eq!(&s.project.local_intakes[&intake], &after);
    let package = dir.path().join("Evidence.bcarto");
    s.save_package(&package).unwrap();
    let mut s = Session::open_package(&package).unwrap();
    assert_eq!(value(&s), "Thoma Mountain");
    s.database()
        .unwrap()
        .execute_batch(&format!(
            "UPDATE {} SET name='Manual correction' WHERE id='00001'",
            carto_data::quote_ident(table)
        ))
        .unwrap();
    let request = TableRefreshRequest {
        intake_id: intake,
        revision: s.revision(),
        keys: vec!["id".into()],
    };
    let blocked = s
        .capture_table_refresh(
            request,
            &path,
            dir.path(),
            TerrainReadControl::new(32 << 20).unwrap(),
        )
        .unwrap()
        .run()
        .unwrap();
    assert!(!blocked.report.outputs[0].conflicts.is_empty());
    let accepted = blocked.report.digest.clone();
    assert!(s.apply_table_refresh(blocked, &accepted).is_err());
    assert_eq!(value(&s), "Manual correction");
}
