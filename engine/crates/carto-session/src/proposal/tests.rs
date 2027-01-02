use super::*;
use serde_json::Value;
pub(super) fn proposal_test_guard() -> std::sync::MutexGuard<'static, ()> {
    static SERIAL: Mutex<()> = Mutex::new(());
    SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
pub(super) fn fixture() -> (Session, tempfile::TempDir, String) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("trail.geojson");
    std::fs::write(&path,r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"name":"Trail"},"geometry":{"type":"LineString","coordinates":[[0,0],[1,1]]}}]}"#).unwrap();
    let mut s = Session::new("Proposal");
    let id = s.import_vector(&path, Some("Trail")).unwrap().id;
    s.take_change_events();
    (s, dir, id)
}
pub(super) fn spec(s: &Session, id: &str) -> ProposalSpec {
    ProposalSpec {
        alternative_steps: None,
        operation_id: "proposal-1".into(),
        title: "Emphasize trail".into(),
        rationale: "A stronger stroke stays legible in print.".into(),
        base_revision: s.revision(),
        steps: vec![ChangeStep {
            operation: "style.simple.set".into(),
            arguments: json!({"layer_id":id,"stroke":"#d33a25","width":3.0}),
        }],
    }
}
pub(super) fn options() -> ProposalPreviewOptions {
    ProposalPreviewOptions {
        width: 64,
        height: 48,
        extent: Some(Bbox::new(-0.2, -0.2, 1.2, 1.2)),
    }
}
#[test]
fn proposal_stage_discard_preserve_live_history() {
    let _serial = proposal_test_guard();
    let (mut s, _dir, id) = fixture();
    s.rename_layer(&id, "Saved trail").unwrap();
    s.undo().unwrap();
    s.take_change_events();
    let before = s.project_json().unwrap();
    let revision = s.revision();
    let data = s.proposal_data();
    let undo = s.undo_label().map(str::to_owned);
    let redo = s.redo_label().map(str::to_owned);
    let request = spec(&s, &id);
    let record = s.begin_proposal(request.clone()).unwrap();
    assert_eq!(s.begin_proposal(request.clone()).unwrap(), record);
    let preview = s
        .preview_proposal(&request.operation_id, options())
        .unwrap();
    assert_ne!(preview.before_png, preview.after_png);
    assert_eq!(s.project_json().unwrap(), before);
    assert_eq!(s.revision(), revision);
    assert_eq!(s.proposal_data(), data);
    assert_eq!(s.undo_label(), undo.as_deref());
    assert_eq!(s.redo_label(), redo.as_deref());
    assert!(s.take_change_events().is_empty());
    assert_eq!(
        s.cancel_proposal(&request.operation_id).unwrap().state,
        ProposalState::Discarded
    );
    assert_eq!(s.project_json().unwrap(), before);
    assert_eq!(s.undo_label(), undo.as_deref());
    assert_eq!(s.redo_label(), redo.as_deref());
    assert!(s.take_change_events().is_empty());
}
#[test]
fn proposal_apply_equals_preview_and_is_one_undo() {
    let _serial = proposal_test_guard();
    let (mut s, _dir, id) = fixture();
    let before = s.project_json().unwrap();
    let request = spec(&s, &id);
    let revision = s.revision();
    s.begin_proposal(request.clone()).unwrap();
    let preview = s
        .preview_proposal(&request.operation_id, options())
        .unwrap();
    assert!(matches!(
        s.apply_proposal(&request.operation_id).unwrap(),
        ChangeSetOutcome::Committed(_)
    ));
    assert_eq!(s.revision(), revision + 1);
    assert_eq!(s.undo_label(), Some("Assistant: Emphasize trail"));
    let control = MapExportControl::preview().unwrap();
    let map = MapExportOptions {
        size: crate::ExportSize::Pixels {
            width: 64,
            height: 48,
            dpi: 72.,
        },
        extent: options().extent,
        ..crate::RasterExportOptions::default().into()
    };
    let after = s
        .finish_map_preview(
            s.capture_map_preview(map, &control)
                .unwrap()
                .prepare()
                .unwrap(),
        )
        .unwrap()
        .render_preview()
        .unwrap();
    assert_eq!(after.png(), Some(preview.after_png.as_slice()));
    s.apply_proposal(&request.operation_id).unwrap();
    assert_eq!(s.revision(), revision + 1);
    let terminal = s.invoke(crate::InvokeRequest::new(
        "agent.proposal.cancel",
        json!({"operation_id":request.operation_id}),
    ));
    let Outcome::Success {
        result, summary, ..
    } = terminal
    else {
        panic!("terminal receipt")
    };
    assert_eq!(result["state"], "applied");
    assert!(!summary.contains("discarded"));
    assert_eq!(s.revision(), revision + 1);
    s.undo().unwrap();
    let mut old: Value = serde_json::from_str(&before).unwrap();
    let mut actual: Value = serde_json::from_str(&s.project_json().unwrap()).unwrap();
    old.as_object_mut().unwrap().remove("revision");
    actual.as_object_mut().unwrap().remove("revision");
    assert_eq!(actual, old);
}
/// The label-size call shape the style-labels skill and the layer.style.get summary
/// teach (#731): one layer.style.set_patch step at the label layer's size.
#[test]
fn label_size_patch_proposal_stages_and_applies_as_one_undo() {
    let _serial = proposal_test_guard();
    let (mut s, _dir, id) = fixture();
    let mut style: Value = serde_json::from_str(&s.style_json(&id).unwrap()).unwrap();
    style["rules"][0]["symbol"]["layers"]
        .as_array_mut()
        .unwrap()
        .push(json!({"type":"label","text":"'Trail'","size":9}));
    s.set_style_json(&id, &style.to_string()).unwrap();
    let index = style["rules"][0]["symbol"]["layers"]
        .as_array()
        .unwrap()
        .len()
        - 1;
    s.take_change_events();
    let before = s.style_json(&id).unwrap();
    let revision = s.revision();
    let request = ProposalSpec {
        alternative_steps: None,
        operation_id: "proposal-town-labels-1".into(),
        title: "Larger labels".into(),
        rationale: "Label size 9 pt to 12 pt; positions unchanged.".into(),
        base_revision: revision,
        steps: vec![ChangeStep {
            operation: "layer.style.set_patch".into(),
            arguments: json!({"layer_id":id,"patch":[{"op":"replace","path":format!("/rules/0/symbol/layers/{index}/size"),"value":12}]}),
        }],
    };
    let record = s.begin_proposal(request.clone()).unwrap();
    assert_eq!(record.state, ProposalState::Previewing);
    assert_eq!(s.revision(), revision);
    assert_eq!(s.style_json(&id).unwrap(), before);
    s.preview_proposal(&request.operation_id, options())
        .unwrap();
    assert!(matches!(
        s.apply_proposal(&request.operation_id).unwrap(),
        ChangeSetOutcome::Committed(_)
    ));
    assert_eq!(s.revision(), revision + 1);
    assert_eq!(s.undo_label(), Some("Assistant: Larger labels"));
    let after: Value = serde_json::from_str(&s.style_json(&id).unwrap()).unwrap();
    assert_eq!(after["rules"][0]["symbol"]["layers"][index]["size"], 12.0);
    s.undo().unwrap();
    assert_eq!(s.style_json(&id).unwrap(), before);
}
/// #731: `proposal.schema.json` spells the small step rows as an
/// `operation`-tagged union, each branch's arguments exactly that row's
/// argument schema, and one catch-all for the remaining step rows.
#[test]
fn proposal_step_schema_spells_simple_rows() {
    let schema: Value = serde_json::from_str(&schema_file_contents()).unwrap();
    let branches = schema["$defs"]["ProposalStep"]["oneOf"].as_array().unwrap();
    assert_eq!(branches.len(), SPELLED_STEP_ROWS.len() + 1);
    for (id, branch) in SPELLED_STEP_ROWS.iter().zip(branches) {
        assert!(
            PROPOSAL_STEP_ROWS.contains(id),
            "{id} is not a proposal step row"
        );
        assert_eq!(branch["properties"]["operation"]["const"], *id);
        let row = crate::capabilities::find(id).unwrap();
        let mut expected = crate::capabilities::registry::build_argument_schema(row);
        let map = expected.as_object_mut().unwrap();
        map.remove("$schema");
        map.remove("title");
        if let Some(Value::Object(defs)) = map.remove("$defs") {
            for name in defs.keys() {
                assert!(
                    schema["$defs"].get(name).is_some(),
                    "{id}: {name} not hoisted"
                );
            }
        }
        assert_eq!(branch["properties"]["arguments"], expected, "{id}");
        assert!(
            !branch.to_string().contains("proposal.schema.json"),
            "{id} refers back into the schema being built"
        );
    }
    let rest: Vec<&str> = PROPOSAL_STEP_ROWS
        .iter()
        .copied()
        .filter(|id| !SPELLED_STEP_ROWS.contains(id))
        .collect();
    let catch_all = branches.last().unwrap();
    assert_eq!(catch_all["properties"]["operation"]["enum"], json!(rest));
    assert_eq!(catch_all["properties"]["arguments"]["type"], "object");
}

fn begin_with_key(s: &mut Session, arguments: Value, key: Option<&str>) -> Outcome {
    let mut request = crate::InvokeRequest::new("agent.proposal.begin", arguments);
    request.idempotency_key = key.map(str::to_owned);
    s.invoke(request)
}

/// #731: a model omits operation_id; the host's per-call key names the
/// proposal, and the same key with the same spec is the same proposal.
#[test]
fn proposal_begin_accepts_flat_style_simple_step() {
    let _serial = proposal_test_guard();
    let (mut s, _dir, id) = fixture();
    let revision = s.revision();
    let arguments = json!({"title":"Deeper trail","rationale":"Darker stroke.","base_revision":revision,
        "steps":[{"operation":"style.simple.set","arguments":{"layer_id":id,"stroke":"#2a6fb0"}}]});
    let Outcome::Success { result, .. } =
        begin_with_key(&mut s, arguments.clone(), Some("op:run:3"))
    else {
        panic!("a typed step without operation_id stages")
    };
    assert_eq!(result["state"], "previewing");
    assert_eq!(result["operation_id"], "op:run:3");
    assert_eq!(s.revision(), revision);
    let Outcome::Success { result: again, .. } =
        begin_with_key(&mut s, arguments, Some("op:run:3"))
    else {
        panic!("the same key and spec is the existing record")
    };
    assert_eq!(again, result);
}

#[test]
fn proposal_begin_without_id_or_key_is_missing_required() {
    let _serial = proposal_test_guard();
    let (mut s, _dir, id) = fixture();
    let arguments = json!({"title":"Deeper trail","rationale":"Darker stroke.","base_revision":s.revision(),
        "steps":[{"operation":"style.simple.set","arguments":{"layer_id":id,"stroke":"#2a6fb0"}}]});
    let Outcome::ValidationError { errors } = begin_with_key(&mut s, arguments, None) else {
        panic!("no operation_id and no key is refused")
    };
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].path, "/operation_id");
    assert_eq!(errors[0].code, "missing_required");
}

/// #731: the typed union keeps the precise pointers the models repaired
/// against in the measured runs.
#[test]
fn proposal_step_errors_keep_precise_pointers() {
    let _serial = proposal_test_guard();
    let (mut s, _dir, id) = fixture();
    let base = s.revision();
    let errors = |s: &mut Session, step: Value| -> Vec<(String, String)> {
        let arguments = json!({"title":"Larger","rationale":"Bigger labels.","base_revision":base,"steps":[step]});
        match begin_with_key(s, arguments, Some("op:run:9")) {
            Outcome::ValidationError { errors } => {
                let mut found: Vec<_> = errors.into_iter().map(|p| (p.code, p.path)).collect();
                found.sort();
                found
            }
            other => panic!("expected a validation error, got {other:?}"),
        }
    };
    assert_eq!(
        errors(
            &mut s,
            json!({"operation":"style.simple.set","arguments":{"layer_id":id,"text_size":12}})
        ),
        vec![(
            "unknown_field".to_string(),
            "/steps/0/arguments/text_size".to_string()
        )]
    );
    assert_eq!(
        errors(
            &mut s,
            json!({"operation":"layer.style.set","arguments":{"layer_id":id,"fill":"#2a6fb0"}})
        ),
        vec![
            (
                "missing_required".to_string(),
                "/steps/0/arguments/style".to_string()
            ),
            (
                "unknown_field".to_string(),
                "/steps/0/arguments/fill".to_string()
            ),
        ]
    );
    let unknown = errors(
        &mut s,
        json!({"operation":"view.extent.set","arguments":{}}),
    );
    assert_eq!(unknown.len(), 1, "{unknown:?}");
    assert_eq!(unknown[0].1, "/steps/0");
}

/// #731: JSON text of an object is a step's arguments too, and hashes as
/// the object; other text is a `type` problem at the step's arguments.
#[test]
fn changeset_step_arguments_accept_json_text() {
    let _serial = proposal_test_guard();
    let (mut s, _dir, id) = fixture();
    let base = s.revision();
    let object = json!({"layer_id":id,"stroke":"#2a6fb0"});
    let text = json!({"title":"Deeper trail","rationale":"Darker stroke.","base_revision":base,
        "steps":[{"operation":"style.simple.set","arguments":object.to_string()}]});
    let parsed = json!({"title":"Deeper trail","rationale":"Darker stroke.","base_revision":base,
        "steps":[{"operation":"style.simple.set","arguments":object}]});
    let row = crate::capabilities::find("agent.proposal.begin").unwrap();
    assert_eq!(
        crate::policy::ApprovalBinding::of(row, &crate::InvokeRequest::new(row.id, text.clone())),
        crate::policy::ApprovalBinding::of(row, &crate::InvokeRequest::new(row.id, parsed.clone()))
    );
    let Outcome::Success { result, .. } = begin_with_key(&mut s, text, Some("op:run:4")) else {
        panic!("JSON-text step arguments stage")
    };
    assert_eq!(result["state"], "previewing");
    let Outcome::Success { result: again, .. } = begin_with_key(&mut s, parsed, Some("op:run:4"))
    else {
        panic!("the object form is the same proposal")
    };
    assert_eq!(again, result);
    s.cancel_proposal("op:run:4").unwrap();
    let bad = json!({"title":"Deeper trail","rationale":"Darker stroke.","base_revision":base,
        "steps":[{"operation":"style.simple.set","arguments":"not json"}]});
    let Outcome::ValidationError { errors } = begin_with_key(&mut s, bad, Some("op:run:5")) else {
        panic!("text that is not a JSON object is refused")
    };
    assert!(
        errors
            .iter()
            .any(|p| p.code == "type" && p.path == "/steps/0/arguments"),
        "{errors:?}"
    );
}
/// #731: a label.simple.set step stages, applies as one Undo step and keeps
/// the layer's manual overrides; a wrong field is named at its pointer; a live
/// restrict_region constraint refuses the layer-wide change.
#[test]
fn label_simple_step_proposal_stages_applies_and_refuses_precisely() {
    let _serial = proposal_test_guard();
    let (mut s, _dir, id) = fixture();
    let mut style: Value = serde_json::from_str(&s.style_json(&id).unwrap()).unwrap();
    style["rules"][0]["symbol"]["layers"]
        .as_array_mut()
        .unwrap()
        .push(json!({"type":"label","text":"'Trail'","size":9}));
    s.set_style_json(&id, &style.to_string()).unwrap();
    s.take_change_events();
    let before = s.style_json(&id).unwrap();
    let base = s.revision();
    let step = |arguments: Value| -> Value {
        json!({"title":"Larger labels","rationale":"Label size 9 pt to 12 pt.","base_revision":base,
            "steps":[{"operation":"label.simple.set","arguments":arguments}]})
    };
    let Outcome::ValidationError { errors } = begin_with_key(
        &mut s,
        step(json!({"layer_id":id,"text_size":12})),
        Some("op:run:20"),
    ) else {
        panic!("an unknown label field is refused")
    };
    assert_eq!(
        errors
            .iter()
            .map(|p| (p.code.as_str(), p.path.as_str()))
            .collect::<Vec<_>>(),
        [("unknown_field", "/steps/0/arguments/text_size")]
    );
    let Outcome::Success { result, .. } = begin_with_key(
        &mut s,
        step(json!({"layer_id":id,"size":12})),
        Some("op:run:21"),
    ) else {
        panic!("a label.simple.set step stages")
    };
    assert_eq!(result["state"], "previewing");
    assert_eq!(s.style_json(&id).unwrap(), before);
    s.preview_proposal("op:run:21", options()).unwrap();
    assert!(matches!(
        s.apply_proposal("op:run:21").unwrap(),
        ChangeSetOutcome::Committed(_)
    ));
    assert_eq!(s.revision(), base + 1);
    assert_eq!(s.undo_label(), Some("Assistant: Larger labels"));
    assert_eq!(s.simple_label(&id).unwrap().unwrap().size, Some(12.0));
    s.undo().unwrap();
    assert_eq!(s.style_json(&id).unwrap(), before);
    let constraint = serde_json::from_value(json!({"id":"","kind":"restrict_region","text":"Keep edits inside region","value":null,"scope":{"document_id":s.document_id().to_string(),"layer_ids":[id],"region":{"min_x":0,"min_y":0,"max_x":1,"max_y":1},"stale_layer_ids":[]},"provenance":{"source":"user_explicit","event_id":1,"stated_at_revision":s.revision()},"lifetime":{"kind":"document","expires_at_revision":null},"active":true})).unwrap();
    s.add_constraint(constraint).unwrap();
    let revision = s.revision();
    let refused = begin_with_key(
        &mut s,
        json!({"title":"Larger labels","rationale":"Label size 9 pt to 12 pt.","base_revision":revision,
            "steps":[{"operation":"label.simple.set","arguments":{"layer_id":id,"size":12}}]}),
        Some("op:run:22"),
    );
    assert!(
        matches!(&refused, Outcome::Denied { reason_code, .. } if reason_code == "policy.constraint"),
        "{}",
        refused.to_json()
    );
    assert_eq!(s.style_json(&id).unwrap(), before);
}

#[test]
fn proposal_stale_unsupported_and_replaced_refuse_without_mutation() {
    let _serial = proposal_test_guard();
    let (mut s, _dir, id) = fixture();
    let request = spec(&s, &id);
    s.begin_proposal(request.clone()).unwrap();
    s.preview_proposal(&request.operation_id, options())
        .unwrap();
    s.rename_layer(&id, "Manual trail").unwrap();
    let before = s.project_json().unwrap();
    assert!(matches!(
        s.apply_proposal(&request.operation_id),
        Err(ProposalError::Outcome(Outcome::StaleRevision { .. }))
    ));
    assert_eq!(s.project_json().unwrap(), before);
    s.cancel_proposal(&request.operation_id).unwrap();
    let mut invalid = spec(&s, &id);
    invalid.operation_id = "unsupported".into();
    invalid.steps[0].operation = "data.column.set".into();
    assert!(s.begin_proposal(invalid).is_err());
    assert_eq!(s.project_json().unwrap(), before);
    let mut valid = spec(&s, &id);
    valid.operation_id = "replacement".into();
    s.begin_proposal(valid.clone()).unwrap();
    let control = s.agent_document_control();
    control.invalidate();
    assert!(s.apply_proposal(&valid.operation_id).is_err());
}
#[test]
fn proposal_scope_cannot_smuggle_nested_operations() {
    let _serial = proposal_test_guard();
    let (mut s, _dir, id) = fixture();
    let control = s
        .begin_agent_run_scoped(
            &s.document_id().to_string(),
            Some(vec!["agent.proposal.begin".into()]),
            false,
        )
        .unwrap();
    let request = spec(&s, &id);
    let before = s.project_json().unwrap();
    let result = s.invoke_agent_controlled(
        &control,
        crate::InvokeRequest::new(
            "agent.proposal.begin",
            serde_json::to_value(request).unwrap(),
        ),
    );
    assert!(matches!(result, Outcome::Unavailable { .. }));
    assert_eq!(s.project_json().unwrap(), before);
    assert!(s.proposals.active.is_none());
}

#[test]
fn stopped_staging_and_preview_workers_cannot_publish() {
    let _serial = proposal_test_guard();
    let (mut s, _dir, id) = fixture();
    let spec = spec(&s, &id);
    let before = s.project_json().unwrap();
    let control = s.begin_agent_run(&s.document_id().to_string()).unwrap();
    let request =
        crate::InvokeRequest::new("agent.proposal.begin", serde_json::to_value(&spec).unwrap());
    let crate::PreparedInvocation::ProposalBegin(work) =
        s.prepare_agent_invocation(&control, request)
    else {
        panic!("off-lock staging")
    };
    let completed = work.run().unwrap();
    control.stop();
    assert!(s.finish_proposal_begin(completed).is_err());
    assert!(s.proposals.active.is_none());
    assert_eq!(s.project_json().unwrap(), before);
    s.begin_proposal(spec.clone()).unwrap();
    let control = s.begin_agent_run(&s.document_id().to_string()).unwrap();
    let crate::PreparedInvocation::ProposalPreview(work) = s.prepare_agent_invocation(
        &control,
        crate::InvokeRequest::new(
            "agent.proposal.preview",
            json!({"operation_id":spec.operation_id,"width":32,"height":24}),
        ),
    ) else {
        panic!("off-lock preview")
    };
    let completed = work.run().unwrap();
    control.stop();
    assert!(s.finish_proposal_preview(completed).is_err());
    assert_eq!(s.project_json().unwrap(), before);
}

#[test]
fn terrain_comparison_does_not_hold_two_full_scenes_at_once() {
    let _serial = proposal_test_guard();
    let (_dir, mut s, id) = crate::terrain::test_support::terrain_session();
    s.project.crs = carto_core::Crs::Epsg { code: 2056 };
    s.project.view.extent = Bbox::new(2_600_000., 1_199_840., 2_600_160., 1_200_000.);
    let mut request = spec(&s, &id);
    request.steps = vec![ChangeStep {
        operation: "layer.opacity.set".into(),
        arguments: json!({"layer_id":id,"opacity":0.5}),
    }];
    s.begin_proposal(request.clone()).unwrap();
    // Room for one Final scene, render workspace and both encoded results
    // while the canvas is live. Do not consume the global ledger in this test.
    let budget = carto_terrain::TerrainMemoryBudget::new(160 << 20, u64::MAX).unwrap();
    let read = MapExportControl::from_terrain(budget.control());
    let mut work = s
        .capture_proposal_preview(
            &request.operation_id,
            ProposalPreviewOptions {
                width: 64,
                height: 48,
                extent: None,
            },
        )
        .unwrap();
    let map = MapExportOptions {
        size: crate::ExportSize::Pixels {
            width: 64,
            height: 48,
            dpi: 72.,
        },
        ..crate::RasterExportOptions::default().into()
    };
    {
        let p = work.active.lock().unwrap();
        work.maps = Some(Box::new((
            p.before.capture_map_preview(map, &read).unwrap(),
            p.after.capture_map_preview(map, &read).unwrap(),
        )));
    }
    work.read = read;
    let preview = s.finish_proposal_preview(work.run().unwrap()).unwrap();
    assert_ne!(preview.before_png, preview.after_png);
    drop(preview);
    assert_eq!(budget.used_bytes(), 0);
}

#[test]
fn terrain_proposal_uses_final_ir_and_refuses_changed_linked_input() {
    let _serial = proposal_test_guard();
    use crate::terrain::*;
    use gdal::{DriverManager, raster::Buffer, spatial_ref::SpatialRef};
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("dem.tif");
    let mut dataset = DriverManager::get_driver_by_name("GTiff")
        .unwrap()
        .create_with_band_type::<f32, _>(&path, 16, 16, 1)
        .unwrap();
    dataset
        .set_spatial_ref(&SpatialRef::from_epsg(3857).unwrap())
        .unwrap();
    dataset
        .set_geo_transform(&[0., 1., 0., 16., 0., -1.])
        .unwrap();
    dataset
        .rasterband(1)
        .unwrap()
        .write((0, 0), (16, 16), &mut Buffer::new((16, 16), vec![1.; 256]))
        .unwrap();
    dataset.close().unwrap();
    let mut s = Session::new("Terrain proposal");
    s.project.crs = carto_core::Crs::Epsg { code: 3857 };
    s.project.view.extent = Bbox::new(0., 0., 16., 16.);
    let mut source = TerrainSourceRequest::linked(path.to_str().unwrap());
    source.vertical_unit = Some(VerticalUnit::Metres);
    let control = carto_terrain::TerrainReadControl::new(128 << 20).unwrap();
    let prepared = s
        .snapshot_terrain_import(
            TerrainImportSpec {
                sources: vec![source],
                ownership: crate::TerrainSourceOwnership::Linked,
                processing: TerrainGridRequest::SourceExtent {
                    crs: carto_core::Crs::Epsg { code: 3857 },
                    resolution_m: 1.,
                },
                preprocessing: initial_preprocessing(),
                map_scale_denominator: 25000.,
                pipeline: None,
                parent: None,
                index: None,
            },
            control,
        )
        .unwrap()
        .prepare()
        .unwrap();
    let id = s.commit_terrain_import(prepared, "Relief").unwrap().id;
    let mut request = spec(&s, &id);
    request.steps = vec![ChangeStep {
        operation: "layer.opacity.set".into(),
        arguments: json!({"layer_id":id,"opacity":0.5}),
    }];
    let before = s.project_json().unwrap();
    s.begin_proposal(request.clone()).unwrap();
    let preview = s
        .preview_proposal(
            &request.operation_id,
            ProposalPreviewOptions {
                width: 32,
                height: 32,
                extent: None,
            },
        )
        .unwrap();
    assert!(!preview.before_png.is_empty());
    assert!(!preview.after_png.is_empty());
    std::fs::write(&path, b"changed linked DEM").unwrap();
    assert!(s.apply_proposal(&request.operation_id).is_err());
    assert_eq!(s.project_json().unwrap(), before);
}

#[test]
fn frozen_database_and_shadow_resources_are_independent_and_released() {
    let _serial = proposal_test_guard();
    let (mut s, _dir, id) = fixture();
    let request = spec(&s, &id);
    s.begin_proposal(request.clone()).unwrap();
    let active = s.proposals.active.as_ref().unwrap();
    let weak = Arc::downgrade(active);
    let p = active.lock().unwrap();
    assert_ne!(
        p.before.db.as_ref().unwrap().id(),
        s.db.as_ref().unwrap().id()
    );
    drop(p);
    let _preview = s
        .preview_proposal(&request.operation_id, options())
        .unwrap();
    s.cancel_proposal(&request.operation_id).unwrap();
    assert!(weak.upgrade().is_none());
    let mut reused = request;
    reused.title = "Different".into();
    assert!(s.begin_proposal(reused).is_err());
}

#[test]
fn view_steps_are_refused_instead_of_hiding_their_effect_in_fixed_extent_comparison() {
    let _serial = proposal_test_guard();
    let (mut s, _dir, id) = fixture();
    let mut request = spec(&s, &id);
    request.steps = vec![ChangeStep {
        operation: "view.extent.set".into(),
        arguments: json!({"extent":Bbox::new(0.,0.,2.,2.)}),
    }];
    let before = s.project_json().unwrap();
    let undo = s.undo_label().map(str::to_owned);
    assert!(s.begin_proposal(request).is_err());
    assert_eq!(s.project_json().unwrap(), before);
    assert_eq!(s.undo_label(), undo.as_deref());
    assert!(s.proposals.active.is_none());
}

#[test]
fn new_constraints_and_locks_refuse_apply_without_native_bypass() {
    let _serial = proposal_test_guard();
    let (mut s, _dir, id) = fixture();
    let request = spec(&s, &id);
    s.begin_proposal(request.clone()).unwrap();
    s.preview_proposal(&request.operation_id, options())
        .unwrap();
    let constraint=serde_json::from_value(json!({"id":"","kind":"restrict_region","text":"Keep edits inside region","value":null,"scope":{"document_id":s.document_id().to_string(),"layer_ids":[id],"region":{"min_x":0,"min_y":0,"max_x":1,"max_y":1},"stale_layer_ids":[]},"provenance":{"source":"user_explicit","event_id":1,"stated_at_revision":s.revision()},"lifetime":{"kind":"document","expires_at_revision":null},"active":true})).unwrap();
    s.add_constraint(constraint).unwrap();
    let before = s.project_json().unwrap();
    assert!(s.apply_proposal(&request.operation_id).is_err());
    assert_eq!(s.project_json().unwrap(), before);
    s.cancel_proposal(&request.operation_id).unwrap();
    // A later lock is also an exact-base change; neither route can bypass it.
    let (mut s, _dir, id) = fixture();
    let request = spec(&s, &id);
    s.begin_proposal(request.clone()).unwrap();
    s.preview_proposal(&request.operation_id, options())
        .unwrap();
    s.set_layer_locked(&id, true).unwrap();
    let before = s.project_json().unwrap();
    assert!(s.apply_proposal(&request.operation_id).is_err());
    assert_eq!(s.project_json().unwrap(), before);
}

#[test]
fn terrain_preset_expansion_refuses_before_preview_but_explicit_durable_pipeline_replays() {
    let _serial = proposal_test_guard();
    let (_dir, mut s, id) = crate::terrain::test_support::terrain_session();
    s.project.crs = carto_core::Crs::Epsg { code: 2056 };
    s.project.view.extent = Bbox::new(2_600_000., 1_199_840., 2_600_160., 1_200_000.);
    let count = s.terrain_document(&id).unwrap().pipeline.nodes.len();
    let preset = crate::terrain::builtin_terrain_presets()
        .unwrap()
        .into_iter()
        .find(|preset| preset.pipeline.nodes.len() > count)
        .unwrap();
    let mut request = spec(&s, &id);
    request.steps = vec![ChangeStep {
        operation: "terrain.builtin_preset.apply".into(),
        arguments: json!({"layer_id":id,"name":preset.id}),
    }];
    let before = s.project_json().unwrap();
    let undo = s.undo_label().map(str::to_owned);
    let error = s.begin_proposal(request.clone()).unwrap_err();
    assert!(error.to_string().contains("fresh node IDs"), "{error}");
    assert_eq!(s.project_json().unwrap(), before);
    assert_eq!(s.undo_label(), undo.as_deref());
    assert!(s.proposals.active.is_none());
    request.operation_id = "explicit-pipeline".into();
    request.steps = vec![ChangeStep {
        operation: "terrain.pipeline.set".into(),
        arguments: json!({"layer_id":id,"pipeline":preset.pipeline,"map_scale_denominator":preset.map_scale_denominator}),
    }];
    let record = s.begin_proposal(request.clone()).unwrap();
    s.preview_proposal(
        &request.operation_id,
        ProposalPreviewOptions {
            extent: None,
            ..options()
        },
    )
    .unwrap();
    assert!(matches!(
        s.apply_proposal(&request.operation_id).unwrap(),
        ChangeSetOutcome::Committed(_)
    ));
    let current = s.terrain_document(&id).unwrap();
    let writable =
        json!({"pipeline":current.pipeline,"map_scale_denominator":current.map_scale_denominator});
    assert_eq!(Some(writable), record.steps[0].after);
    s.undo().unwrap();
    assert_eq!(s.terrain_document(&id).unwrap().pipeline.nodes.len(), count);
    // Existing durable positions make a preset replay deterministic.
    s.apply_builtin_terrain_preset(&id, &preset.id).unwrap();
    s.set_terrain_settings(
        &id,
        crate::terrain::TerrainSettings {
            map_scale_denominator: preset.map_scale_denominator * 2.,
        },
    )
    .unwrap();
    let mut stable = spec(&s, &id);
    stable.operation_id = "stable-preset".into();
    stable.steps = vec![ChangeStep {
        operation: "terrain.builtin_preset.apply".into(),
        arguments: json!({"layer_id":id,"name":preset.id}),
    }];
    s.begin_proposal(stable.clone()).unwrap();
    s.preview_proposal(
        &stable.operation_id,
        ProposalPreviewOptions {
            extent: None,
            ..options()
        },
    )
    .unwrap();
    assert!(matches!(
        s.apply_proposal(&stable.operation_id).unwrap(),
        ChangeSetOutcome::Committed(_)
    ));
}

#[test]
fn document_identity_boundaries_retire_proposals_and_allow_a_fresh_stage() {
    let _serial = proposal_test_guard();
    for boundary in ["json", "continue", "save-as", "fork"] {
        let (mut s, _dir, id) = fixture();
        let old_document = s.agent_document_control();
        let old_run = s.begin_agent_run(&s.document_id().to_string()).unwrap();
        let old_native = old_document.native_commit_control().unwrap();
        s.begin_proposal(spec(&s, &id)).unwrap();
        let weak = Arc::downgrade(s.proposals.active.as_ref().unwrap());
        let original_id = s.document_id();
        match boundary {
            "json" => s.load_project_json(&s.project_json().unwrap()).unwrap(),
            "continue" => s.continue_revision(original_id, s.revision()),
            "save-as" => {
                let contents = s
                    .complete_package_write(s.snapshot_package_write().unwrap().prepare().unwrap())
                    .unwrap();
                let copy = contents.with_new_document_identity().unwrap();
                assert!(s.adopt_document_identity(&copy));
            }
            "fork" => {
                s.fork_document_identity();
            }
            _ => unreachable!(),
        }
        assert!(weak.upgrade().is_none(), "{boundary}: old shadows released");
        assert!(old_document.is_closed());
        assert!(old_document.native_commit_control().is_err());
        assert!(old_native.is_stopped());
        assert!(!old_document.same_document(&s.agent_document_control()));
        assert_eq!(
            s.document_id() == original_id,
            matches!(boundary, "json" | "continue")
        );
        let before = s.project_json().unwrap();
        // Reusing the old operation ID on the new incarnation is safe: both
        // the active slot and terminal/idempotency ledger are document-bound.
        let fresh = spec(&s, &id);
        assert_eq!(
            s.begin_proposal(fresh.clone()).unwrap().state,
            ProposalState::Previewing
        );
        let refused = s.invoke_agent_controlled(
            &old_run,
            crate::InvokeRequest::new(
                "agent.proposal.cancel",
                json!({"operation_id":fresh.operation_id}),
            ),
        );
        assert!(
            matches!(refused, Outcome::Denied { ref reason_code, .. } if reason_code == "host.document_closed_or_replaced")
        );
        assert_eq!(
            s.proposal(&fresh.operation_id).unwrap().state,
            ProposalState::Previewing
        );
        assert_eq!(s.project_json().unwrap(), before);
        s.cancel_proposal(&fresh.operation_id).unwrap();
    }
}
