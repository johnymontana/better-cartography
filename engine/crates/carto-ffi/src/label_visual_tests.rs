//! #47 through the engine boundary: controlled JSON transport, then the
//! host-only Apply.
use crate::Engine;
use serde_json::{Value, json};
fn fixture() -> (std::sync::Arc<Engine>, tempfile::TempDir, String, Vec<i64>) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("labels.geojson");
    std::fs::write(&path,r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},"geometry":{"type":"Point","coordinates":[10,20]}},{"type":"Feature","properties":{},"geometry":{"type":"Point","coordinates":[20,20]}}]}"#).unwrap();
    let engine = Engine::new();
    let id = engine
        .import_vector(path.to_string_lossy().into_owned(), Some("Labels".into()))
        .unwrap()
        .id;
    let ids = engine
        .with(|s| {
            s.set_crs("EPSG:4326")?;
            let mut style = serde_json::to_value(carto_core::VectorStyle::default_point())?;
            style["rules"][0]["symbol"]["layers"]
                .as_array_mut()
                .unwrap()
                .push(json!({"type":"label","text":"X","size":12}));
            s.set_style_json(&id, &style.to_string())?;
            s.set_view_extent(carto_session::Bbox::new(0., 0., 100., 75.))?;
            let ids = s
                .query_table(&id, &carto_session::TableQuery::default())?
                .rows
                .iter()
                .map(|r| r.feature_id)
                .collect::<Vec<_>>();
            // Both labels pinned to one point, as two hand-dragged labels.
            for feature in &ids {
                s.set_label_override(
                    &id,
                    *feature,
                    carto_core::LabelOverride {
                        position: Some([20., 20.]),
                        ..Default::default()
                    },
                )?;
            }
            Ok(ids)
        })
        .unwrap();
    (engine, dir, id, ids)
}
fn call(
    engine: &Engine,
    run: &std::sync::Arc<crate::AgentRunControl>,
    operation: &str,
    arguments: Value,
) -> Value {
    serde_json::from_str(
        &engine
            .invoke_agent_controlled(
                run.clone(),
                operation.into(),
                arguments.to_string(),
                Some(engine.revision()),
                None,
            )
            .unwrap(),
    )
    .unwrap()
}
fn model(engine: &Engine) -> Value {
    let mut value: Value = serde_json::from_str(&engine.project_json().unwrap()).unwrap();
    value.as_object_mut().unwrap().remove("revision");
    value
}
#[test]
fn label_overlap_ffi_round_trip_stages_then_host_applies_one_undo() {
    let (engine, _dir, id, _features) = fixture();
    let run = engine.begin_agent_run(engine.document_id()).unwrap();
    let before = model(&engine);
    let revision = engine.revision();
    let preview = call(
        &engine,
        &run,
        "label.preview.render",
        json!({"width": 640, "height": 480, "extent": null}),
    );
    assert_eq!(preview["outcome"], "success", "{preview}");
    assert!(preview["result"].get("png_base64").is_none());
    assert_eq!(preview["result"]["preview"]["collision_count"], 1);
    let key = preview["result"]["preview"]["preview_id"].clone();
    let diagnostics = call(
        &engine,
        &run,
        "label.placed.list",
        json!({"preview_id": key}),
    );
    assert_eq!(diagnostics["outcome"], "success");
    assert_eq!(
        diagnostics["result"]["collisions"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let result = call(
        &engine,
        &run,
        "agent.proposal.begin_labels",
        json!({"operation_id": "ffi-label-repair", "preview_id": key, "layer_ids": [id]}),
    );
    assert_eq!(result["outcome"], "success", "{result}");
    assert_eq!(result["result"]["state"], "proposal_ready");
    assert_eq!(result["result"]["remaining_collisions"], 0);
    assert_eq!(result["result"]["proposal"]["state"], "previewing");
    assert_eq!(model(&engine), before);
    assert_eq!(engine.revision(), revision);
    let comparison = call(
        &engine,
        &run,
        "agent.proposal.preview",
        json!({"operation_id": "ffi-label-repair", "width": 640, "height": 480}),
    );
    assert_eq!(comparison["outcome"], "success");
    // The model cannot apply; only the host's native edit can.
    let model_apply = call(
        &engine,
        &run,
        "agent.proposal.apply",
        json!({"operation_id": "ffi-label-repair"}),
    );
    assert_ne!(model_apply["outcome"], "success");
    let owner = engine.document_lifecycle_control();
    let native = owner.begin_native_edit().unwrap();
    let applied: Value = serde_json::from_str(
        &engine
            .apply_proposal(native.clone(), "ffi-label-repair".into())
            .unwrap(),
    )
    .unwrap();
    native.finish();
    assert_eq!(applied["outcome"], "success", "{applied}");
    assert_eq!(engine.revision(), revision + 1);
    assert_eq!(
        engine
            .with(|s| Ok(s.undo_label().map(str::to_owned)))
            .unwrap()
            .as_deref(),
        Some("Assistant: Reduce overlapping labels")
    );
    let after = model(&engine);
    engine.undo().unwrap();
    assert_eq!(model(&engine), before, "one Undo restores the overlap");
    engine.redo().unwrap();
    assert_eq!(model(&engine), after);
}
#[test]
fn label_overlap_ffi_stopped_run_never_publishes() {
    let (engine, _dir, id, _features) = fixture();
    let run = engine.begin_agent_run(engine.document_id()).unwrap();
    let rendered: Value = serde_json::from_str(
        &engine
            .invoke_agent_controlled(
                run.clone(),
                "label.preview.render".into(),
                json!({"width":64,"height":48}).to_string(),
                Some(engine.revision()),
                None,
            )
            .unwrap(),
    )
    .unwrap();
    assert_eq!(rendered["outcome"], "success");
    run.stop();
    let before = engine.project_json().unwrap();
    let result:Value=serde_json::from_str(&engine.invoke_agent_controlled(run,"agent.proposal.begin_labels".into(),json!({"operation_id":"after-stop","preview_id":rendered["result"]["preview"]["preview_id"],"layer_ids":[id]}).to_string(),Some(engine.revision()),None).unwrap()).unwrap();
    assert_eq!(result["outcome"], "cancelled");
    assert_eq!(engine.project_json().unwrap(), before);
    let scoped = engine
        .begin_agent_run_scoped(
            engine.document_id(),
            Some(vec![
                "label.preview.render".into(),
                "agent.proposal.begin_labels".into(),
            ]),
            false,
        )
        .unwrap();
    let rendered: Value = serde_json::from_str(
        &engine
            .invoke_agent_controlled(
                scoped.clone(),
                "label.preview.render".into(),
                json!({"width":64,"height":48}).to_string(),
                Some(engine.revision()),
                None,
            )
            .unwrap(),
    )
    .unwrap();
    assert_eq!(rendered["outcome"], "success");
    let refused:Value=serde_json::from_str(&engine.invoke_agent_controlled(scoped,"agent.proposal.begin_labels".into(),json!({"operation_id":"nested-label-scope","preview_id":rendered["result"]["preview"]["preview_id"],"layer_ids":[id]}).to_string(),Some(engine.revision()),None).unwrap()).unwrap();
    assert_ne!(
        refused["outcome"], "success",
        "begin_labels does not grant its hidden label.override.set step"
    );
    assert_eq!(engine.project_json().unwrap(), before);
    assert!(
        engine
            .with(|s| Ok(s.proposal("nested-label-scope")))
            .unwrap()
            .is_none()
    );
}
