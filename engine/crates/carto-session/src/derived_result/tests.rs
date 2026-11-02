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
