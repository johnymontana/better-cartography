use super::*;
fn map() -> (tempfile::TempDir, Session, ExtractResultRequest) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lookouts.geojson");
    std::fs::write(&path,r#"{"type":"FeatureCollection","features":[{"type":"Feature","geometry":{"type":"Point","coordinates":[-114.4,48.9]},"properties":{"gnis_id":"0009","name":"Thoma"}},{"type":"Feature","geometry":{"type":"Point","coordinates":[-113.9,48.2]},"properties":{"gnis_id":"0031","name":"Baptiste"}}]}"#).unwrap();
    let mut session = Session::new("Lookout analysis");
    let id = session
        .import_vector(&path, Some("Lookouts"))
        .unwrap()
        .id
        .parse()
        .unwrap();
    (
        dir,
        session,
        ExtractResultRequest {
            operation_id: ResultId::new_v4(),
            source: id,
            name: "Selected sites".into(),
            key_column: "gnis_id".into(),
            selection: DerivedSelection::Keys {
                values: vec!["0009".into()],
            },
            replace: None,
        },
    )
}
fn prepare(s: &Session, r: &ExtractResultRequest) -> PreparedResult {
    let BeginExtract::New(snapshot) = s.begin_extract_result(r.clone()).unwrap() else {
        panic!("expected new analysis job")
    };
    snapshot.prepare().unwrap()
}
#[test]
fn analysis_is_undoable_portable_and_deduplicated_after_reopen() {
    let (dir, mut s, r) = map();
    let p = prepare(&s, &r);
    let preview = p.preview().clone();
    let before = s.revision();
    assert_eq!(preview.estimate.input_rows, 2);
    assert_eq!(preview.result.outputs[0].records, 1);
    assert!(s.inspect_results().is_empty());
    let receipt = s.commit_extract_result(p, &preview.preview_digest).unwrap();
    assert_eq!(s.revision(), before + 1);
    assert_eq!(s.inspect_results().len(), 1);
    let out = preview.result.outputs[0].layer_id.unwrap();
    assert!(s.project.layer(out).is_some());
    assert!(s.set_column(&out.to_string(), "name", "'x'").is_err());
    s.undo().unwrap();
    assert!(s.inspect_results().is_empty());
    assert!(s.project.layer(out).is_none());
    s.redo().unwrap();
    let p = dir.path().join("atlas.bcarto");
    s.save_package(&p).unwrap();
    let reopened = Session::open_package(&p).unwrap();
    let BeginExtract::Applied(replayed) = reopened.begin_extract_result(r.clone()).unwrap() else {
        panic!("missing durable operation receipt")
    };
    assert_eq!(receipt.result_id, replayed.result_id);
    assert_eq!(receipt.operation_id, replayed.operation_id);
    assert_eq!(reopened.inspect_results(), vec![&preview.result]);
    for role in ["input", "output", "edges"] {
        assert!(
            !reopened
                .db
                .as_ref()
                .unwrap()
                .describe(&result_table(r.operation_id, role))
                .unwrap()
                .is_empty(),
            "{role}"
        );
    }
    let mut conflict = r;
    conflict.name = "Other request".into();
    assert!(reopened.begin_extract_result(conflict).is_err());
}
#[test]
fn cancellation_and_stale_or_locked_preview_never_publish_partial_rows() {
    let (_dir, mut s, r) = map();
    let p = prepare(&s, &r);
    let token = p.preview().preview_digest.clone();
    let job = p.snapshot.job.as_ref().unwrap().id().to_string();
    assert!(s.jobs().cancel(&job).unwrap());
    assert!(s.commit_extract_result(p, &token).is_err());
    assert!(s.inspect_results().is_empty());
    assert!(
        s.db.as_ref()
            .unwrap()
            .describe(&result_table(r.operation_id, "output"))
            .unwrap()
            .is_empty()
    );
    let r = ExtractResultRequest {
        operation_id: ResultId::new_v4(),
        ..r
    };
    let p = prepare(&s, &r);
    let digest = p.preview().preview_digest.clone();
    s.set_layer_locked(&r.source.to_string(), true).unwrap();
    assert!(s.commit_extract_result(p, &digest).is_err());
    assert!(
        s.begin_extract_result(ExtractResultRequest {
            operation_id: ResultId::new_v4(),
            ..r.clone()
        })
        .is_err()
    );
    s.set_layer_locked(&r.source.to_string(), false).unwrap();
    let r = ExtractResultRequest {
        operation_id: ResultId::new_v4(),
        ..r
    };
    let p = prepare(&s, &r);
    let digest = p.preview().preview_digest.clone();
    s.rename_layer(&r.source.to_string(), "Survey sites")
        .unwrap();
    assert!(s.commit_extract_result(p, &digest).is_err());
    assert!(s.inspect_results().is_empty());
}

#[test]
fn analysis_adapters_compare_and_apply_the_reviewed_output_once() {
    use crate::{InvokeRequest, Outcome};
    use serde_json::{Value, json};
    fn call(s: &mut Session, op: &str, args: Value) -> Value {
        let req = InvokeRequest::new(op, args);
        let mut out = s.invoke(req.clone());
        if let Outcome::NeedsApproval { approval_id, .. } = out {
            s.grant_approval(&approval_id).unwrap();
            out = s.invoke(InvokeRequest {
                approval_id: Some(approval_id),
                ..req
            });
        }
        match out {
            Outcome::Success { result, .. } => result,
            other => panic!("{op}: {}", other.to_json()),
        }
    }
    let (_dir, mut s, r) = map();
    let estimate = call(
        &mut s,
        "data.result.check_estimate",
        json!({"source":r.source,"key_column":r.key_column}),
    );
    assert_eq!(estimate["input_rows"], 2);
    let p = call(&mut s, "data.result.preview", json!({"request":r}));
    let digest = p["preview"]["preview_digest"].as_str().unwrap();
    assert!(s.project.derived_results.is_empty());
    let args = json!({"request":r,"preview_digest":digest});
    let saved = call(&mut s, "data.result.apply", args.clone());
    let revision = s.revision();
    assert_eq!(call(&mut s, "data.result.apply", args), saved);
    assert_eq!(s.revision(), revision);
    let id = saved["receipt"]["result_id"].as_str().unwrap();
    assert_eq!(
        call(&mut s, "data.result.check", json!({"result_id":id}))["source"]["state"],
        "current"
    );
    s.set_column(&r.source.to_string(), "name", "'new name'")
        .unwrap();
    assert_eq!(
        call(&mut s, "data.result.check", json!({"result_id":id}))["source"]["state"],
        "stale"
    );
    let refresh = ExtractResultRequest {
        operation_id: ResultId::new_v4(),
        replace: Some(id.parse().unwrap()),
        ..r.clone()
    };
    let preview = call(&mut s, "data.result.preview", json!({"request":refresh}));
    assert_eq!(preview["preview"]["delta"]["changed"], 1);
    s.remove_layer(&r.source.to_string()).unwrap();
    assert_eq!(
        call(&mut s, "data.result.check", json!({"result_id":id}))["source"]["state"],
        "unavailable"
    );
    assert_eq!(
        call(&mut s, "data.result.get", json!({"result_id":id}))["outputs"][0]["records"],
        1
    );
}

#[test]
fn abandoned_queued_and_prepared_native_results_cancel_and_keep_the_map() {
    let (_dir, s, mut r) = map();
    for do_prepare in [false, true] {
        r.operation_id = ResultId::new_v4();
        let BeginExtract::New(snapshot) = s.begin_extract_result(r.clone()).unwrap() else {
            panic!("new job expected")
        };
        let id = snapshot.job_id().unwrap().to_string();
        if do_prepare {
            drop(snapshot.prepare().unwrap());
        } else {
            drop(snapshot);
        }
        assert_eq!(
            s.jobs().record(&id).unwrap().state,
            crate::JobState::Cancelled
        );
        assert!(s.inspect_results().is_empty());
        assert!(
            s.db.as_ref()
                .unwrap()
                .describe(&result_table(r.operation_id, "output"))
                .unwrap()
                .is_empty()
        );
    }
}

#[test]
fn mismatched_output_identity_or_physical_table_cannot_redirect_refresh() {
    let (_dir, mut s, r) = map();
    let prepared = prepare(&s, &r);
    let preview = prepared.preview().clone();
    s.commit_extract_result(prepared, &preview.preview_digest)
        .unwrap();
    let id = preview.result.id;
    let mut doc: serde_json::Value = serde_json::from_str(&s.project_json().unwrap()).unwrap();
    doc["derived_results"][id.to_string()]["outputs"][0]["layer_id"] = serde_json::json!(r.source);
    assert!(carto_core::Project::from_json(&doc.to_string()).is_err());
    let LayerKind::Vector {
        source: VectorSource::Table { table, .. },
        ..
    } = &mut s.project.layer_mut(LayerId(id)).unwrap().kind
    else {
        panic!("expected table")
    };
    *table = "unrelated_project_table".into();
    assert!(s.project_json().is_err());
    let refresh = ExtractResultRequest {
        operation_id: ResultId::new_v4(),
        replace: Some(id),
        ..r
    };
    assert!(s.begin_extract_result(refresh).is_err());
}

#[test]
fn controlled_refresh_identifies_its_protected_output_and_honors_stop() {
    use crate::{InvokeRequest, Outcome};
    use serde_json::json;
    let (_dir, mut s, r) = map();
    let prepared = prepare(&s, &r);
    let preview = prepared.preview().clone();
    s.commit_extract_result(prepared, &preview.preview_digest)
        .unwrap();
    let id = preview.result.id;
    s.set_layer_assistant_protected(&id.to_string(), true)
        .unwrap();
    let revision = s.revision();
    let refresh = ExtractResultRequest {
        operation_id: ResultId::new_v4(),
        replace: Some(id),
        ..r
    };
    let run = s.begin_agent_run(&s.document_id().to_string()).unwrap();
    let read = InvokeRequest::new("data.result.preview", json!({"request":refresh}));
    let preview = s.invoke_agent_controlled(&run, read);
    let Outcome::Success { result, .. } = preview else {
        panic!("preview: {}", preview.to_json())
    };
    let mut apply = InvokeRequest::new(
        "data.result.apply",
        json!({"request":refresh,"preview_digest":result["preview"]["preview_digest"]}),
    );
    let answer = s.invoke_agent_controlled(&run, apply.clone());
    let Outcome::NeedsApproval { approval_id, .. } = answer else {
        panic!("protected output: {}", answer.to_json())
    };
    assert_eq!(s.revision(), revision);
    s.grant_agent_approval(&run, &approval_id).unwrap();
    apply.approval_id = Some(approval_id);
    assert!(s.invoke_agent_controlled(&run, apply).is_ok());
    let published = s.revision();
    assert_eq!(published, revision + 1);
    run.stop();
    let stopped = InvokeRequest::new("data.result.preview", json!({"request":refresh}));
    assert!(!s.invoke_agent_controlled(&run, stopped).is_ok());
    assert_eq!(s.revision(), published);
}

#[test]
fn source_inspection_aborts_on_document_close() {
    let (_dir, mut s, request) = map();
    let table = s.snapshot_extract_table(request.source).unwrap();
    let estimate = s
        .snapshot_extract_inspection(request.source, request.key_column)
        .unwrap();
    let control = TerrainReadControl::new(32 << 20).unwrap();
    s.close_terrain_authoring();
    assert!(matches!(
        table.key_columns(&control),
        Err(SessionError::Cancelled)
    ));
    assert!(matches!(
        estimate.estimate(&control),
        Err(SessionError::Cancelled)
    ));
}

fn controlled_analysis(
    session: &mut Session,
    run: &crate::AgentRunControl,
    request: crate::InvokeRequest,
) -> crate::analysis_invocation::AnalysisInvocation {
    use crate::{InvokeRequest, Outcome, PreparedInvocation};
    let call = session.prepare_agent_invocation(run, request.clone());
    let call = match call {
        PreparedInvocation::Complete(value) => {
            let Outcome::NeedsApproval { approval_id, .. } = value.into_outcome() else {
                panic!("expected a new approval or a worker")
            };
            session.grant_agent_approval(run, &approval_id).unwrap();
            session.prepare_agent_invocation(
                run,
                InvokeRequest {
                    approval_id: Some(approval_id),
                    ..request
                },
            )
        }
        work => work,
    };
    let PreparedInvocation::Analysis(work) = call else {
        panic!("expected off-lock analysis")
    };
    *work
}

#[test]
fn repair_materializes_valid_geometry_and_retains_source_identity() {
    use crate::{InvokeRequest, Outcome};
    use serde_json::{Value, json};
    fn invoke(s: &mut Session, name: &str, arguments: Value) -> Value {
        let req = InvokeRequest::new(name, arguments);
        let out = if name == "data.geometry.set_view" {
            s.invoke(req)
        } else {
            let run = s.begin_agent_run(&s.document_id().to_string()).unwrap();
            controlled_analysis(s, &run, req)
                .run()
                .unwrap_or_else(|e| panic!("{name}: {}", e.to_json()))
                .finish(s)
                .into_outcome()
        };
        let Outcome::Success { result, .. } = out else {
            panic!("{name}: {}", out.to_json())
        };
        result
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("reporting-polygons.geojson");
    std::fs::write(&path, r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"site_id":"001","region":"West"},"geometry":{"type":"Polygon","coordinates":[[[0,0],[4,4],[0,4],[4,0],[0,0]]]}},{"type":"Feature","properties":{"site_id":"017","region":"East"},"geometry":{"type":"Polygon","coordinates":[[[5,0],[6,0],[6,1],[5,1],[5,0]]]}}]}"#).unwrap();
    let mut s = Session::new("Boundary repair");
    let layer = s
        .import_vector(&path, Some("Reporting boundaries"))
        .unwrap();
    let read = invoke(
        &mut s,
        "data.geometry.check",
        json!({"source":layer.id,"key_column":"site_id","coverage_gap_width":0}),
    );
    assert_eq!(read["report"]["individual_invalid"], 1);
    assert_eq!(read["report"]["findings"][0]["source_key"], "001");
    assert_eq!(
        read["report"]["findings"][0]["location"],
        json!([2.0, 2.0, 2.0, 2.0])
    );
    let revision = s.revision();
    s.set_terrain_edit_permission(false);
    assert!(
        s.locate_geometry_finding(
            layer.id.parse().unwrap(),
            revision,
            crate::Bbox::new(2., 2., 2., 2.)
        )
        .is_err()
    );
    assert_eq!(s.revision(), revision);
    s.set_terrain_edit_permission(true);
    let extent = crate::Bbox::new(2., 2., 2., 2.);
    invoke(
        &mut s,
        "data.geometry.set_view",
        json!({"source":layer.id,"revision":revision,"location":extent}),
    );
    assert_eq!(s.revision(), revision + 1);
    assert!(
        s.locate_geometry_finding(layer.id.parse().unwrap(), revision, extent)
            .is_err()
    );
    let request = RepairGeometryRequest {
        operation_id: ResultId::new_v4(),
        source: layer.id.parse().unwrap(),
        name: "Reviewed reporting boundaries".into(),
        key_column: "site_id".into(),
        coverage_gap_width: None,
        replace: None,
    };
    let preview = invoke(
        &mut s,
        "data.geometry.preview_repair",
        json!({"request":request}),
    )["preview"]
        .clone();
    assert_eq!(
        preview["geometry"]["repairs"][0]["after"]["family"],
        "MultiPolygon"
    );
    assert_ne!(
        preview["result"]["recipe"]["sources"][0]["content_sha256"],
        preview["result"]["outputs"][0]["content_sha256"]
    );
    assert!(s.inspect_results().is_empty());
    let args = json!({"request":request,"preview_digest":preview["preview_digest"]});
    // Stage a second, independently identified repair, then stop its owning run.
    let stopped_request = RepairGeometryRequest {
        operation_id: ResultId::new_v4(),
        ..request.clone()
    };
    let stopped_preview = invoke(
        &mut s,
        "data.geometry.preview_repair",
        json!({"request":stopped_request}),
    );
    let run = s.begin_agent_run(&s.document_id().to_string()).unwrap();
    let apply = InvokeRequest::new(
        "data.geometry.apply_repair",
        json!({
            "request":stopped_request, "preview_digest":stopped_preview["preview"]["preview_digest"]
        }),
    );
    let revision = s.revision();
    let staged = controlled_analysis(&mut s, &run, apply)
        .run()
        .unwrap_or_else(|e| panic!("{}", e.to_json()));
    run.stop();
    assert!(matches!(
        staged.finish(&mut s).outcome(),
        Outcome::Cancelled { .. }
    ));
    assert_eq!(s.revision(), revision);
    assert!(s.inspect_results().is_empty());
    let receipt = invoke(&mut s, "data.geometry.apply_repair", args.clone());
    let saved = s.revision();
    assert_eq!(invoke(&mut s, "data.geometry.apply_repair", args), receipt);
    assert_eq!(s.revision(), saved);
    assert_eq!(s.project.schema_version, 22);
    s.undo().unwrap();
    assert!(s.inspect_results().is_empty());
    s.redo().unwrap();
    let doc = dir.path().join("reviewed.bcarto");
    s.save_package(&doc).unwrap();
    let mut reopened = Session::open_package(&doc).unwrap();
    let d = &reopened.inspect_results()[0];
    assert_eq!(d.recipe.sources[0].layer_id, request.source);
    for (role, expected_valid, expected_area) in [("input", false, 0.0), ("output", true, 8.0)] {
        let table = result_table(request.operation_id, role);
        let geom = reopened.layer_table(&layer.id).unwrap().1;
        let sql = format!(
            "SELECT region,system.main.ST_IsValid({geom}),system.main.ST_Area({geom}) FROM {table} WHERE site_id='001'",
            geom = carto_data::quote_ident(geom)
        );
        let values: (String, bool, f64) = reopened
            .db
            .as_ref()
            .unwrap()
            .conn()
            .query_row(&sql, [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap();
        assert_eq!(values, ("West".into(), expected_valid, expected_area));
    }
    let as_extract = ExtractResultRequest {
        operation_id: ResultId::new_v4(),
        source: request.source,
        name: "Wrong".into(),
        key_column: request.key_column,
        selection: DerivedSelection::All,
        replace: Some(d.id),
    };
    let id = d.id;
    assert!(reopened.begin_extract_result(as_extract).is_err());
    let check = |session: &Session| {
        session
            .snapshot_result_status(id)
            .unwrap()
            .read(&TerrainReadControl::new(32 << 20).unwrap())
            .unwrap()
            .source
    };
    assert!(matches!(check(&reopened), ResultSourceState::Current));
    let DerivedOperation::RepairLineworkV1 { geos_version, .. } = &mut reopened
        .project
        .derived_results
        .get_mut(&id)
        .unwrap()
        .recipe
        .parameters
    else {
        panic!("expected a stored repair recipe")
    };
    *geos_version = "different GEOS".into();
    assert!(
        matches!(check(&reopened), ResultSourceState::Stale { reason } if reason.contains("GEOS"))
    );
}

#[test]
fn controlled_analysis_stages_off_lock_and_rechecks_run_revision_and_approval() {
    use crate::{InvokeRequest, Outcome, PreparedInvocation};
    use serde_json::json;
    let (_dir, mut session, request) = map();
    let run = session
        .begin_agent_run(&session.document_id().to_string())
        .unwrap();
    let preview = InvokeRequest::new("data.result.preview", json!({"request":request}));
    let worker = controlled_analysis(&mut session, &run, preview.clone());
    let staged = worker.run().unwrap_or_else(|e| panic!("{}", e.to_json()));
    let value = staged.finish(&mut session).into_outcome();
    let Outcome::Success { result, .. } = value else {
        panic!("{value:?}")
    };
    let apply = InvokeRequest::new(
        "data.result.apply",
        json!({"request":request,"preview_digest":result["preview"]["preview_digest"]}),
    );
    let worker = controlled_analysis(&mut session, &run, apply);
    let staged = worker.run().unwrap_or_else(|e| panic!("{}", e.to_json()));
    run.stop();
    assert!(matches!(
        staged.finish(&mut session).outcome(),
        Outcome::Cancelled { .. }
    ));
    assert!(session.project.derived_results.is_empty());

    let run = session
        .begin_agent_run(&session.document_id().to_string())
        .unwrap();
    let new_preview = InvokeRequest::new(
        "data.result.check_estimate",
        json!({"source":request.source,"key_column":request.key_column}),
    );
    let PreparedInvocation::Analysis(work) = session.prepare_agent_invocation(&run, new_preview)
    else {
        panic!("expected detached estimate")
    };
    let completed = work.run().unwrap_or_else(|e| panic!("{}", e.to_json()));
    session
        .rename_layer(&request.source.to_string(), "Revised source")
        .unwrap();
    assert!(matches!(
        completed.finish(&mut session).outcome(),
        Outcome::StaleRevision { .. }
    ));
}
