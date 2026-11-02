//! Conformance of the `terrain.*` rows (#328): each inspection returns what
//! its `Session` call returns; each edit is the direct call's one undo step,
//! `unchanged` when repeated, `denied prerequisite.unlocked` on a locked
//! layer and `denied prerequisite.terrain_writable` on a read-only document;
//! each job row runs one inline job that a cancel, a stale revision, a
//! missing source or an invalid unit leaves without any commit.

mod controlled_controls;
mod controlled_jobs;
mod editor_preview;
mod lineage;
mod lineage_sequence;
mod source_stop;
// #318: replace, relink, conflicts and offline preparation.
mod source_change;

use std::path::Path;
use std::sync::{Arc, Mutex, mpsc};

use serde_json::{Value, json};

use crate::capabilities::conformance::{self, assert_inspect_matches, invoke_approved};
use crate::capabilities::registry::result_json;
use crate::invoke::{InvokeRequest, Outcome};
use crate::terrain::test_support::{gradient_geotiff, read_control, terrain_session};
use crate::terrain::*;
use crate::{JobEvent, JobObserver, JobRecord, JobRequest, JobSpec, JobState, JobTicket, Session};

fn call(s: &mut Session, row: &str, args: Value) -> Outcome {
    invoke_approved(s, InvokeRequest::new(row, args))
}

fn result(outcome: Outcome) -> Value {
    match outcome {
        Outcome::Success { result, .. } => result,
        other => panic!("not a success: {}", other.to_json()),
    }
}

fn denied(row: &str, prerequisite: &str) -> Outcome {
    Outcome::Denied {
        diagnostic: None,
        reason_code: format!("prerequisite.{prerequisite}"),
        scope: row.into(),
    }
}

/// The problems of a `validation_error`, as (path, code).
fn problems(outcome: &Outcome) -> Vec<(String, String)> {
    match outcome {
        Outcome::ValidationError { errors } => errors
            .iter()
            .map(|p| (p.path.clone(), p.code.clone()))
            .collect(),
        other => panic!("not a validation error: {}", other.to_json()),
    }
}

/// `value` with every node id of `pipeline` replaced by `node-<i>`, its
/// position: a node created with a fresh id compares equal to the same node
/// created by another call.
fn canonical(pipeline: &Value, value: Value) -> Value {
    let ids: Vec<String> = pipeline["nodes"]
        .as_array()
        .map(|nodes| {
            nodes
                .iter()
                .filter_map(|n| n["id"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    fn walk(value: Value, ids: &[String]) -> Value {
        match value {
            Value::String(s) => match ids.iter().position(|id| *id == s) {
                Some(i) => Value::String(format!("node-{i}")),
                None => Value::String(s),
            },
            Value::Array(items) => Value::Array(items.into_iter().map(|v| walk(v, ids)).collect()),
            Value::Object(map) => {
                Value::Object(map.into_iter().map(|(k, v)| (k, walk(v, ids))).collect())
            }
            other => other,
        }
    }
    walk(value, &ids)
}

/// Layer `id`'s pipeline and map scale, node ids canonical.
fn terrain_state(s: &Session, id: &str) -> Value {
    let document = s.terrain_document(id).unwrap();
    let pipeline = result_json(&document.pipeline).unwrap();
    canonical(
        &pipeline,
        json!({"pipeline": pipeline, "map_scale_denominator": document.map_scale_denominator}),
    )
}

fn presets_state(s: &Session, _: &str) -> Value {
    result_json(&s.list_terrain_presets()).unwrap()
}

fn layers_state(s: &Session, _: &str) -> Value {
    json!(
        s.list_layers()
            .iter()
            .map(|l| l.id.clone())
            .collect::<Vec<_>>()
    )
}

fn node_id(s: &Session, id: &str, i: usize) -> String {
    s.terrain_document(id).unwrap().pipeline.nodes[i]
        .id
        .0
        .to_string()
}

fn node_ref(s: &Session, id: &str, i: usize) -> Value {
    json!({"input": "node", "id": node_id(s, id, i)})
}

fn pipeline_json(s: &Session, id: &str) -> Value {
    result_json(&s.terrain_document(id).unwrap().pipeline).unwrap()
}

fn input(value: &Value) -> TerrainInput {
    serde_json::from_value(value.clone()).unwrap()
}

fn node_id_of(value: &Value) -> TerrainNodeId {
    serde_json::from_value(value.clone()).unwrap()
}

/// The initial pipeline (classic shade, shade-to-color) with the classic
/// node's azimuth at 300°.
fn turned(s: &Session, id: &str) -> Value {
    let mut pipeline = pipeline_json(s, id);
    pipeline["nodes"][0]["operation"]["azimuth_deg"] = json!(300.0);
    pipeline
}

/// A classic node with a fixed id, appended by the editor's direct path.
fn fixed_classic() -> Value {
    let mut node = result_json(&default_terrain_node("classic", &[], None).unwrap()).unwrap();
    node["id"] = json!("00000000-0000-4000-8000-0000000000c1");
    node
}

/// The editor's direct path for a graph edit: the pure helper, then
/// `set_terrain_editor_pipeline` (as `carto terrain project` does).
fn editor(
    s: &mut Session,
    id: &str,
    edit: impl FnOnce(TerrainPipeline) -> Result<TerrainPipeline, crate::SessionError>,
) {
    let pipeline = edit(s.terrain_document(id).unwrap().pipeline).unwrap();
    assert!(s.set_terrain_editor_pipeline(id, pipeline).unwrap());
}

/// Setup: a second, unreferenced classic shade at the end (node 2).
fn extra_shade(s: &mut Session, id: &str, _: &Path) {
    let node: TerrainNode = serde_json::from_value(fixed_classic()).unwrap();
    editor(s, id, |p| {
        let len = p.nodes.len();
        insert_terrain_pipeline_node(p, node, len)
    });
}

/// Setup: a second shade-to-color of the classic shade (node 2).
fn extra_color(s: &mut Session, id: &str, _: &Path) {
    let shade = TerrainInput::Node {
        id: s.terrain_document(id).unwrap().pipeline.nodes[0].id,
    };
    let node = default_terrain_node(
        "shade_to_color_v1",
        &[TerrainPortBinding {
            key: "shade".into(),
            input: shade,
        }],
        None,
    )
    .unwrap();
    editor(s, id, |p| {
        let len = p.nodes.len();
        insert_terrain_pipeline_node(p, node, len)
    });
}

/// Setup: a lake polygon layer named "lakes".
fn lakes(s: &mut Session, _: &str, dir: &Path) {
    let path = dir.join("lakes.geojson");
    std::fs::write(
        &path,
        r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"name":"a"},
        "geometry":{"type":"Polygon","coordinates":[[[7.4,46.9],[7.5,46.9],[7.5,47.0],[7.4,46.9]]]}}]}"#,
    )
    .unwrap();
    s.import_vector(&path, Some("lakes")).unwrap();
}

fn lakes_id(s: &Session) -> String {
    s.list_layers()
        .into_iter()
        .find(|l| l.name == "lakes")
        .unwrap()
        .id
}

/// Setup: the layer's settings saved as preset "mine" (revision 1), then
/// its scale changed to 1:50 000.
fn saved_then_rescaled(s: &mut Session, id: &str, _: &Path) {
    assert!(s.save_new_terrain_preset(id, "mine").unwrap());
    assert!(
        s.set_terrain_settings(
            id,
            TerrainSettings {
                map_scale_denominator: 50_000.
            }
        )
        .unwrap()
    );
}

fn saved(s: &mut Session, id: &str, _: &Path) {
    assert!(s.save_new_terrain_preset(id, "mine").unwrap());
}

fn no_setup(_: &mut Session, _: &str, _: &Path) {}

fn none(_: &Session, _: &str) -> Value {
    json!({})
}

/// One undoable row's conformance.
struct Edit {
    row: &'static str,
    setup: fn(&mut Session, &str, &Path),
    /// The arguments of the edit.
    args: fn(&Session, &str) -> Value,
    /// Optional arguments that complete `args` (every argument given).
    extra: fn(&Session, &str) -> Value,
    /// The direct `Session` call of `args`.
    direct: fn(&mut Session, &str, &Value),
    /// The state the edit changes.
    state: fn(&Session, &str) -> Value,
    /// Whether a second identical call is `unchanged`.
    repeat_unchanged: bool,
    /// Whether the row refuses a locked layer.
    locks: bool,
}

const EDIT: Edit = Edit {
    row: "",
    setup: no_setup,
    args: none,
    extra: none,
    direct: |_, _, _| {},
    state: terrain_state,
    repeat_unchanged: true,
    locks: true,
};

fn merged(mut a: Value, b: Value) -> Value {
    if let (Value::Object(a), Value::Object(b)) = (&mut a, b) {
        a.extend(b);
    }
    a
}

fn fresh(edit: &Edit) -> (tempfile::TempDir, Session, String) {
    let (dir, mut s, id) = terrain_session();
    (edit.setup)(&mut s, &id, dir.path());
    s.take_change_events();
    (dir, s, id)
}

fn check(edit: Edit) {
    let row = edit.row;
    let with_layer = |id: &str, args: Value| {
        let row = crate::capabilities::find(row).unwrap();
        if row.arguments.iter().any(|p| p.name == "layer_id") {
            merged(json!({"layer_id": id}), args)
        } else {
            args
        }
    };
    // invoke is the direct call, as one undo step and one change event.
    let (_dir, mut s, id) = fresh(&edit);
    let before = (edit.state)(&s, &id);
    let revision = s.revision();
    let args = with_layer(&id, (edit.args)(&s, &id));
    match call(&mut s, row, args.clone()) {
        Outcome::Success { revision: r, .. } => assert_eq!(r, revision + 1, "{row}"),
        other => panic!("{row}: {}", other.to_json()),
    }
    assert_eq!(s.take_change_events().len(), 1, "{row}: one commit");
    let after = (edit.state)(&s, &id);
    assert_ne!(after, before, "{row}: nothing changed");
    s.undo().unwrap();
    assert_eq!((edit.state)(&s, &id), before, "{row}: not one undo step");
    (edit.direct)(&mut s, &id, &args);
    assert_eq!(
        (edit.state)(&s, &id),
        after,
        "{row}: invoke and the direct call differ"
    );
    s.undo().unwrap();
    assert_eq!(
        (edit.state)(&s, &id),
        before,
        "{row}: the direct call is one step"
    );
    s.redo().unwrap();
    if edit.repeat_unchanged {
        let revision = s.revision();
        assert_eq!(
            call(&mut s, row, args.clone()),
            Outcome::Unchanged { revision },
            "{row}: a repeat is unchanged"
        );
    }
    // A locked layer: denied, nothing committed.
    if edit.locks {
        let (_dir, mut s, id) = fresh(&edit);
        assert!(s.set_layer_locked(&id, true).unwrap());
        let before = (edit.state)(&s, &id);
        let revision = s.revision();
        let args = with_layer(&id, (edit.args)(&s, &id));
        assert_eq!(call(&mut s, row, args), denied(row, "unlocked"), "{row}");
        assert_eq!((edit.state)(&s, &id), before);
        assert_eq!(s.revision(), revision);
    }
    // A read-only document: denied before anything runs.
    let (_dir, mut s, id) = fresh(&edit);
    let args = with_layer(&id, (edit.args)(&s, &id));
    s.set_terrain_edit_permission(false);
    let before = (edit.state)(&s, &id);
    let revision = s.revision();
    assert_eq!(
        call(&mut s, row, args),
        denied(row, "terrain_writable"),
        "{row}"
    );
    assert_eq!((edit.state)(&s, &id), before);
    assert_eq!(s.revision(), revision);
    // Every declared argument is read.
    let (_dir, mut s, id) = fresh(&edit);
    let full = with_layer(&id, merged((edit.args)(&s, &id), (edit.extra)(&s, &id)));
    conformance::assert_reads_every_argument(&mut s, row, full);
}

#[test]
fn terrain_scale_set_matches_session() {
    check(Edit {
        row: "terrain.scale.set",
        args: |_, _| json!({"map_scale_denominator": 50000.0}),
        direct: |s, id, _| {
            s.set_terrain_settings(
                id,
                TerrainSettings {
                    map_scale_denominator: 50_000.,
                },
            )
            .unwrap();
        },
        ..EDIT
    });
}

#[test]
fn terrain_pipeline_set_matches_session() {
    check(Edit {
        row: "terrain.pipeline.set",
        args: |s, id| json!({"pipeline": turned(s, id)}),
        extra: |_, _| json!({"map_scale_denominator": 25000.0}),
        direct: |s, id, args| {
            s.set_terrain_pipeline(
                id,
                serde_json::from_value(args["pipeline"].clone()).unwrap(),
            )
            .unwrap();
        },
        ..EDIT
    });
}

#[test]
fn terrain_node_set_matches_session() {
    check(Edit {
        row: "terrain.node.set",
        args: |s, id| json!({"node": turned(s, id)["nodes"][0]}),
        direct: |s, id, args| {
            s.set_terrain_node(id, serde_json::from_value(args["node"].clone()).unwrap())
                .unwrap();
        },
        ..EDIT
    });
}

#[test]
fn terrain_node_set_parameter_matches_session() {
    check(Edit {
        row: "terrain.node.set_parameter",
        args: |s, id| {
            json!({"node_id": node_id(s, id, 0), "key": "azimuth_deg",
                   "value": {"kind": "number", "value": 300.0}})
        },
        direct: |s, id, args| {
            let node = node_id_of(&args["node_id"]);
            editor(s, id, |mut p| {
                let target = p.nodes.iter_mut().find(|n| n.id == node).unwrap();
                *target = update_terrain_node_parameter(
                    target.clone(),
                    "azimuth_deg",
                    TerrainParameterValue::Number { value: 300. },
                )?;
                Ok(p)
            });
        },
        ..EDIT
    });
}

#[test]
fn terrain_node_set_port_matches_session() {
    check(Edit {
        row: "terrain.node.set_port",
        setup: extra_shade,
        args: |s, id| json!({"node_id": node_id(s, id, 1), "key": "shade", "input": node_ref(s, id, 2)}),
        direct: |s, id, args| {
            let node = node_id_of(&args["node_id"]);
            let shade = input(&args["input"]);
            editor(s, id, |mut p| {
                let target = p.nodes.iter_mut().find(|n| n.id == node).unwrap();
                *target = update_terrain_node_port(target.clone(), "shade", Some(shade))?;
                Ok(p)
            });
        },
        ..EDIT
    });
}

#[test]
fn terrain_node_add_matches_session() {
    check(Edit {
        row: "terrain.node.add",
        args: |_, _| json!({"node": fixed_classic(), "index": 2}),
        direct: |s, id, args| {
            let node = serde_json::from_value(args["node"].clone()).unwrap();
            editor(s, id, |p| insert_terrain_pipeline_node(p, node, 2));
        },
        repeat_unchanged: false,
        ..EDIT
    });
}

#[test]
fn terrain_node_remove_matches_session() {
    check(Edit {
        row: "terrain.node.remove",
        setup: extra_shade,
        args: |s, id| json!({"node_id": node_id(s, id, 2)}),
        extra: |s, id| json!({"replacement": node_ref(s, id, 0)}),
        direct: |s, id, args| {
            let node = node_id_of(&args["node_id"]);
            editor(s, id, |p| remove_terrain_pipeline_node(p, node, None));
        },
        repeat_unchanged: false,
        ..EDIT
    });
}

#[test]
fn terrain_node_move_matches_session() {
    check(Edit {
        row: "terrain.node.move",
        setup: extra_shade,
        args: |s, id| json!({"order": [node_id(s, id, 0), node_id(s, id, 2), node_id(s, id, 1)]}),
        direct: |s, id, args| {
            let order: Vec<TerrainNodeId> = serde_json::from_value(args["order"].clone()).unwrap();
            assert!(s.reorder_terrain_nodes(id, &order).unwrap());
        },
        ..EDIT
    });
}

#[test]
fn terrain_node_set_enabled_matches_session() {
    check(Edit {
        row: "terrain.node.set_enabled",
        setup: extra_shade,
        args: |s, id| json!({"node_id": node_id(s, id, 2), "enabled": false, "bypass": node_ref(s, id, 0)}),
        direct: |s, id, args| {
            let node = node_id_of(&args["node_id"]);
            let bypass = input(&args["bypass"]);
            assert!(
                s.set_terrain_node_enabled(id, node, false, Some(bypass))
                    .unwrap()
            );
        },
        ..EDIT
    });
}

#[test]
fn terrain_output_set_matches_session() {
    check(Edit {
        row: "terrain.output.set",
        setup: extra_color,
        args: |s, id| json!({"output": node_ref(s, id, 2)}),
        direct: |s, id, args| {
            let output = input(&args["output"]);
            editor(s, id, |p| set_terrain_pipeline_output(p, output));
        },
        ..EDIT
    });
}

#[test]
fn terrain_tone_add_matches_session() {
    check(Edit {
        row: "terrain.tone.add",
        args: |s, id| json!({"shade": node_ref(s, id, 0), "kind": "curve_v1"}),
        direct: |s, id, args| {
            let shade = input(&args["shade"]);
            editor(s, id, |p| compose_terrain_tone(p, shade, "curve_v1"));
        },
        repeat_unchanged: false,
        ..EDIT
    });
}

#[test]
fn terrain_lake_flattening_add_matches_session() {
    check(Edit {
        row: "terrain.lake_flattening.add",
        setup: lakes,
        args: |s, id| json!({"shade": node_ref(s, id, 0), "polygon_layer": lakes_id(s), "feather": 60.0}),
        extra: |_, _| json!({"filter": "name = 'a'"}),
        direct: |s, id, args| {
            let shade = input(&args["shade"]);
            let polygon = lakes_id(s).parse().unwrap();
            editor(s, id, |p| {
                compose_terrain_lake_flattening(p, shade, polygon, None, 60.)
            });
        },
        repeat_unchanged: false,
        ..EDIT
    });
}

#[test]
fn terrain_tint_add_matches_session() {
    check(Edit {
        row: "terrain.tint.add",
        args: |s, id| {
            json!({"shade": node_ref(s, id, 0), "elevation": {"input": "original_elevation"},
                   "strength": 0.5})
        },
        direct: |s, id, args| {
            let shade = input(&args["shade"]);
            editor(s, id, |p| {
                compose_terrain_tint(p, shade, TerrainInput::OriginalElevation, 0.5)
            });
        },
        repeat_unchanged: false,
        ..EDIT
    });
}

#[test]
fn terrain_editor_preview_matches_session() {
    check(Edit {
        row: "terrain.editor.preview",
        args: |s, id| json!({"pipeline": turned(s, id)}),
        extra: |_, _| json!({"map_scale_denominator": 25000.0}),
        direct: |s, id, args| {
            let token = s.begin_terrain_edit(id).unwrap();
            s.preview_terrain_candidate(
                token,
                serde_json::from_value(args["pipeline"].clone()).unwrap(),
                25_000.,
            )
            .unwrap();
            assert!(s.commit_terrain_edit(token).unwrap());
        },
        ..EDIT
    });
}

#[test]
fn terrain_preset_apply_matches_session() {
    check(Edit {
        row: "terrain.preset.apply",
        setup: saved_then_rescaled,
        args: |_, _| json!({"name": "mine"}),
        direct: |s, id, _| {
            assert!(s.apply_named_terrain_preset(id, "mine").unwrap());
        },
        ..EDIT
    });
}

#[test]
fn terrain_builtin_preset_apply_matches_session() {
    check(Edit {
        row: "terrain.builtin_preset.apply",
        args: |_, _| json!({"name": "swiss-generalization-v1-100000"}),
        direct: |s, id, _| {
            assert!(
                s.apply_builtin_terrain_preset(id, "swiss-generalization-v1-100000")
                    .unwrap()
            );
        },
        ..EDIT
    });
}

#[test]
fn terrain_preset_save_matches_session() {
    check(Edit {
        row: "terrain.preset.save",
        args: |_, _| json!({"name": "mine"}),
        direct: |s, id, _| {
            assert!(s.save_new_terrain_preset(id, "mine").unwrap());
        },
        state: presets_state,
        repeat_unchanged: false,
        locks: false,
        ..EDIT
    });
}

#[test]
fn terrain_preset_set_matches_session() {
    check(Edit {
        row: "terrain.preset.set",
        setup: saved_then_rescaled,
        args: |_, _| json!({"name": "mine", "expected_revision": 1}),
        direct: |s, id, _| {
            assert!(s.replace_terrain_preset(id, "mine", 1).unwrap());
        },
        state: presets_state,
        repeat_unchanged: false,
        locks: false,
        ..EDIT
    });
}

#[test]
fn terrain_preset_rename_matches_session() {
    check(Edit {
        row: "terrain.preset.rename",
        setup: saved,
        args: |_, _| json!({"name": "mine", "expected_revision": 1, "new_name": "renamed"}),
        direct: |s, _, _| {
            assert!(s.rename_terrain_preset("mine", 1, "renamed").unwrap());
        },
        state: presets_state,
        repeat_unchanged: false,
        locks: false,
        ..EDIT
    });
}

#[test]
fn terrain_preset_add_copy_matches_session() {
    check(Edit {
        row: "terrain.preset.add_copy",
        setup: saved,
        args: |_, _| json!({"name": "mine", "expected_revision": 1, "new_name": "copy"}),
        direct: |s, _, _| {
            assert!(s.duplicate_terrain_preset("mine", 1, "copy").unwrap());
        },
        state: presets_state,
        repeat_unchanged: false,
        locks: false,
        ..EDIT
    });
}

fn imported_preset() -> Value {
    let mut preset = result_json(&builtin_terrain_presets().unwrap()[0]).unwrap();
    preset["id"] = json!("imported");
    preset
}

#[test]
fn terrain_preset_import_matches_session() {
    check(Edit {
        row: "terrain.preset.import",
        args: |_, _| json!({"preset": imported_preset()}),
        direct: |s, _, _| {
            assert!(
                s.put_terrain_preset(serde_json::from_value(imported_preset()).unwrap())
                    .unwrap()
            );
        },
        state: presets_state,
        locks: false,
        ..EDIT
    });
}

/// A staged destructive row: `needs_approval` first, then (granted) the
/// direct call's one undo step.
#[test]
fn terrain_preset_remove_is_staged_and_one_undo_step() {
    let (_dir, mut s, id) = terrain_session();
    saved(&mut s, &id, Path::new(""));
    let request = InvokeRequest::new("terrain.preset.remove", json!({"name": "mine"}));
    assert!(matches!(s.invoke(request), Outcome::NeedsApproval { .. }));
    assert_eq!(
        s.list_terrain_presets().len(),
        1,
        "nothing removed unapproved"
    );
    check(Edit {
        row: "terrain.preset.remove",
        setup: saved,
        args: |_, _| json!({"name": "mine"}),
        direct: |s, _, _| {
            assert!(s.remove_terrain_preset("mine").unwrap());
        },
        state: presets_state,
        locks: false,
        ..EDIT
    });
}

#[test]
fn terrain_layer_remove_is_staged_and_one_undo_step() {
    let (_dir, mut s, id) = terrain_session();
    let request = InvokeRequest::new("terrain.layer.remove", json!({"layer_id": id}));
    assert!(matches!(s.invoke(request), Outcome::NeedsApproval { .. }));
    assert_eq!(s.list_layers().len(), 1, "nothing removed unapproved");
    check(Edit {
        row: "terrain.layer.remove",
        direct: |s, id, _| s.remove_terrain_layer(id).unwrap(),
        state: layers_state,
        repeat_unchanged: false,
        ..EDIT
    });
}

/// `terrain.compare.toggle` shows the original it captured (presentation
/// only, no commit); `terrain.baseline.revert` resets the layer to it as one
/// undo step, also after edits; without a captured original it fails.
#[test]
fn terrain_compare_toggle_and_baseline_revert_restore_the_original() {
    let (_dir, mut s, id) = terrain_session();
    s.take_change_events();
    let original = terrain_state(&s, &id);
    let revert = json!({"layer_id": id});
    assert_eq!(
        problems(&call(&mut s, "terrain.baseline.revert", revert.clone())),
        vec![("/layer_id".to_string(), "missing_target".to_string())],
        "no original captured yet"
    );
    let revision = s.revision();
    let on = json!({"layer_id": id, "enabled": true});
    assert_eq!(
        result(call(&mut s, "terrain.compare.toggle", on.clone())),
        json!(true)
    );
    assert!(s.terrain_comparing_original(&id).unwrap());
    assert_eq!(
        call(&mut s, "terrain.compare.toggle", on.clone()),
        Outcome::Unchanged { revision }
    );
    assert_eq!(s.revision(), revision, "comparison commits nothing");
    assert!(s.take_change_events().is_empty());
    // Edits end the comparison, not the original.
    let args = json!({"layer_id": id, "map_scale_denominator": 50000.0});
    result(call(&mut s, "terrain.scale.set", args));
    let pipeline = json!({"layer_id": id, "pipeline": turned(&s, &id)});
    result(call(&mut s, "terrain.pipeline.set", pipeline));
    assert!(!s.terrain_comparing_original(&id).unwrap());
    let edited = terrain_state(&s, &id);
    let revision = s.revision();
    assert_eq!(
        result(call(&mut s, "terrain.baseline.revert", revert.clone())),
        json!(true)
    );
    assert_eq!(s.revision(), revision + 1);
    assert_eq!(terrain_state(&s, &id), original);
    s.undo().unwrap();
    assert_eq!(terrain_state(&s, &id), edited, "one undo step");
    s.redo().unwrap();
    let revision = s.revision();
    assert_eq!(
        call(&mut s, "terrain.baseline.revert", revert.clone()),
        Outcome::Unchanged { revision }
    );
    // Off, then on again: the same original.
    let off = json!({"layer_id": id, "enabled": false});
    assert_eq!(
        call(&mut s, "terrain.compare.toggle", off.clone()),
        Outcome::Unchanged { revision }
    );
    result(call(&mut s, "terrain.compare.toggle", on.clone()));
    assert_eq!(
        result(call(&mut s, "terrain.compare.toggle", off.clone())),
        json!(true)
    );
    assert!(!s.terrain_comparing_original(&id).unwrap());
    // Locked and read-only.
    assert!(s.set_layer_locked(&id, true).unwrap());
    assert_eq!(
        call(&mut s, "terrain.baseline.revert", revert.clone()),
        denied("terrain.baseline.revert", "unlocked")
    );
    s.set_terrain_edit_permission(false);
    assert_eq!(
        call(&mut s, "terrain.baseline.revert", revert.clone()),
        denied("terrain.baseline.revert", "terrain_writable")
    );
    let (_dir, mut s, id) = terrain_session();
    conformance::assert_reads_every_argument(
        &mut s,
        "terrain.compare.toggle",
        json!({"layer_id": id, "enabled": true}),
    );
    let (_dir, mut s, id) = terrain_session();
    result(call(
        &mut s,
        "terrain.compare.toggle",
        json!({"layer_id": id, "enabled": true}),
    ));
    conformance::assert_reads_every_argument(
        &mut s,
        "terrain.baseline.revert",
        json!({"layer_id": id}),
    );
}

// --------------------------------------------------------------- inspections

fn inspect(s: &mut Session, row: &str, args: Value, direct: Value) {
    s.take_change_events();
    assert_inspect_matches(s, row, args.clone(), direct);
    conformance::assert_reads_every_argument(s, row, args);
}

#[test]
fn terrain_layer_get_matches_session() {
    let (_dir, mut s, id) = terrain_session();
    let direct = result_json(&s.terrain_summary(&id).unwrap()).unwrap();
    inspect(&mut s, "terrain.layer.get", json!({"layer_id": id}), direct);
    // Another kind of layer, and a layer that does not exist.
    let (mut v, _d, vector) = conformance::session_with_layer();
    assert_eq!(
        v.invoke(InvokeRequest::new(
            "terrain.layer.get",
            json!({"layer_id": vector})
        )),
        denied("terrain.layer.get", "terrain_layer")
    );
    let missing = "00000000-0000-4000-8000-00000000dead";
    assert_eq!(
        problems(&v.invoke(InvokeRequest::new(
            "terrain.layer.get",
            json!({"layer_id": missing})
        ))),
        vec![("/layer_id".to_string(), "missing_target".to_string())]
    );
}

#[test]
fn terrain_layer_check_matches_session() {
    let (_dir, mut s, id) = terrain_session();
    let direct = result_json(&Session::validate_terrain_document(
        &s.terrain_document(&id).unwrap(),
    ))
    .unwrap();
    assert_eq!(direct, json!([]));
    inspect(
        &mut s,
        "terrain.layer.check",
        json!({"layer_id": id}),
        direct,
    );
}

#[test]
fn terrain_pipeline_get_matches_session() {
    let (_dir, mut s, id) = terrain_session();
    let direct = pipeline_json(&s, &id);
    inspect(
        &mut s,
        "terrain.pipeline.get",
        json!({"layer_id": id}),
        direct,
    );
}

#[test]
fn terrain_pipeline_check_matches_session() {
    let (_dir, mut s, id) = terrain_session();
    let mut document = s.terrain_document(&id).unwrap();
    document.pipeline = serde_json::from_value(turned(&s, &id)).unwrap();
    document.map_scale_denominator = Some(100_000.);
    let direct = json!(terrain_editor_diagnostics(&document));
    let args = json!({"layer_id": id, "pipeline": turned(&s, &id),
                      "map_scale_denominator": 100000.0});
    inspect(&mut s, "terrain.pipeline.check", args, direct);
    // An invalid candidate is reported, not committed.
    let mut broken = turned(&s, &id);
    broken["output"] = json!({"input": "node", "id": "00000000-0000-4000-8000-0000000000ff"});
    let outcome = s.invoke(InvokeRequest::new(
        "terrain.pipeline.check",
        json!({"layer_id": id, "pipeline": broken}),
    ));
    assert!(!result(outcome).as_array().unwrap().is_empty());
}

#[test]
fn terrain_kernel_describe_matches_session() {
    let mut s = Session::new("kernel");
    let direct = result_json(&crate::terrain_execution::compiled_kernel_info()).unwrap();
    inspect(&mut s, "terrain.kernel.describe", json!({}), direct);
}

#[test]
fn terrain_catalog_list_matches_session() {
    let mut s = Session::new("catalog");
    let catalog = result_json(&terrain_operation_catalog().unwrap()).unwrap();
    assert_inspect_matches(
        &mut s,
        "terrain.catalog.list",
        json!({}),
        json!({"catalog": catalog, "default_node": null}),
    );
    // A default node: the catalog's defaults under a fresh id.
    let mut got = result(s.invoke(InvokeRequest::new(
        "terrain.catalog.list",
        json!({"key": "tint_v1"}),
    )));
    let mut direct = result_json(&default_terrain_node("tint_v1", &[], None).unwrap()).unwrap();
    direct["id"] = Value::Null;
    got["default_node"]["id"] = Value::Null;
    assert_eq!(got["default_node"], direct);
    conformance::assert_reads_every_argument(
        &mut s,
        "terrain.catalog.list",
        json!({"key": "classic"}),
    );
    assert_eq!(
        problems(&s.invoke(InvokeRequest::new(
            "terrain.catalog.list",
            json!({"key": "nope"})
        ))),
        vec![("/key".to_string(), "enum".to_string())]
    );
}

#[test]
fn terrain_node_list_matches_session() {
    let (_dir, mut s, id) = terrain_session();
    let direct = result_json(&s.terrain_editor_node_summaries(&id).unwrap()).unwrap();
    assert_eq!(direct[0]["key"], "classic");
    assert_eq!(direct[1]["key"], "shade_to_color_v1");
    inspect(&mut s, "terrain.node.list", json!({"layer_id": id}), direct);
}

#[test]
fn terrain_node_describe_matches_session() {
    let (_dir, mut s, id) = terrain_session();
    let node = s.terrain_document(&id).unwrap().pipeline.nodes[0].clone();
    let direct = json!({
        "key": terrain_operation_key(&node).unwrap(),
        "parameters": result_json(&terrain_node_parameters(&node).unwrap()).unwrap(),
        "ports": result_json(&terrain_node_ports(&node).unwrap()).unwrap(),
        "effective_details": s.terrain_node_effective_details(&id, &node, 50_000.).unwrap(),
    });
    let args = json!({"layer_id": id, "node": result_json(&node).unwrap(),
                      "map_scale_denominator": 50000.0});
    inspect(&mut s, "terrain.node.describe", args, direct);
}

#[test]
fn terrain_preset_list_matches_session() {
    let (_dir, mut s, id) = terrain_session();
    assert!(s.save_new_terrain_preset(&id, "zeta").unwrap());
    assert!(s.save_new_terrain_preset(&id, "alpha").unwrap());
    let mut presets = s.list_terrain_presets();
    presets.sort_by(|a, b| a.id.cmp(&b.id));
    let direct = result_json(&presets).unwrap();
    assert_eq!(direct[0]["id"], "alpha");
    inspect(&mut s, "terrain.preset.list", json!({}), direct);
}

#[test]
fn terrain_builtin_preset_list_matches_session() {
    let mut s = Session::new("builtin");
    let mut presets = builtin_terrain_presets().unwrap();
    presets.sort_by(|a, b| a.id.cmp(&b.id));
    let direct = result_json(&presets).unwrap();
    assert_eq!(direct.as_array().unwrap().len(), 7);
    inspect(&mut s, "terrain.builtin_preset.list", json!({}), direct);
}

#[test]
fn terrain_mask_list_matches_session() {
    let (dir, mut s, id) = terrain_session();
    lakes(&mut s, &id, dir.path());
    let args = json!({"layer_id": id, "shade": node_ref(&s, &id, 0),
                      "polygon_layer": lakes_id(&s), "feather": 60.0});
    result(call(&mut s, "terrain.lake_flattening.add", args));
    let direct = result_json(&s.terrain_mask_metadata(&id).unwrap()).unwrap();
    // The vector mask and its feather.
    assert_eq!(direct.as_array().unwrap().len(), 2);
    assert_eq!(direct[0]["vector_layer"], json!(lakes_id(&s)));
    inspect(&mut s, "terrain.mask.list", json!({"layer_id": id}), direct);
}

#[test]
fn terrain_render_status_get_matches_session() {
    let (_dir, mut s, _id) = terrain_session();
    let direct = result_json(&s.terrain_render_status()).unwrap();
    assert_eq!(direct, json!([]), "no renderer before the canvas draws");
    inspect(&mut s, "terrain.render_status.get", json!({}), direct);
}

#[test]
fn terrain_contour_source_describe_matches_session() {
    let (_dir, mut s, id) = terrain_session();
    let direct = result_json(&s.contour_source_info(&id).unwrap()).unwrap();
    assert_eq!(direct["width"], 16);
    inspect(
        &mut s,
        "terrain.contour_source.describe",
        json!({"layer_id": id}),
        direct,
    );
}

#[test]
fn terrain_class_source_describe_matches_session() {
    let (_dir, mut s, id) = terrain_session();
    let direct = result_json(&s.class_source_info(&id).unwrap()).unwrap();
    inspect(
        &mut s,
        "terrain.class_source.describe",
        json!({"layer_id": id}),
        direct,
    );
}

#[test]
fn terrain_source_describe_matches_session() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("dem.tif");
    gradient_geotiff(&path);
    let mut source = TerrainSourceRequest::linked(path.to_str().unwrap());
    source.vertical_unit = Some(VerticalUnit::Metres);
    let direct = result_json(
        &inspect_elevation_source(
            &source,
            &TerrainResolver::default(),
            StatsMode::default(),
            &read_control(),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(direct["source"]["size"], json!([16, 16]));
    // Each inspection names the source with a fresh id; the rest is the
    // same.
    let without_id = |mut v: Value| {
        v["source"]["id"] = Value::Null;
        v
    };
    let mut s = Session::new("inspect");
    let args = json!({"source": result_json(&source).unwrap()});
    let got = result(s.invoke(InvokeRequest::new("terrain.source.describe", args.clone())));
    assert_eq!(without_id(got), without_id(direct));
    assert_eq!(s.revision(), 0);
    assert!(s.take_change_events().is_empty());
    conformance::assert_reads_every_argument(&mut s, "terrain.source.describe", args);
}

#[test]
fn terrain_sources_refuse_remote_locations_on_local_rows() {
    let mut s = Session::new("remote");
    let https = json!({"location": {"type": "https", "url": "https://example.invalid/dem.tif"},
                       "band": 1, "horizontal_crs": null, "vertical_unit": null,
                       "expected_revision": null, "tile_selection": null});
    let outcome = s.invoke(InvokeRequest::new(
        "terrain.source.describe",
        json!({"source": https}),
    ));
    assert_eq!(
        problems(&outcome),
        vec![("/source".to_string(), "enum".to_string())]
    );
    let outcome = s.invoke(InvokeRequest::new(
        "terrain.layer.import",
        json!({"sources": [https], "copy_into_map": true, "processing_crs": "EPSG:2056",
               "resolution": 10.0, "map_scale_denominator": 25000.0, "name": "Remote"}),
    ));
    assert_eq!(
        problems(&outcome),
        vec![("/sources".to_string(), "enum".to_string())]
    );
    assert!(s.list_layers().is_empty());
    assert!(s.job_list().is_empty(), "no job for a refused call");
}

/// The Network rows are staged for download approval before anything is
/// contacted; an incomplete tile template is the caller's error. (Nothing
/// here reaches the network: a real remote import is not run headlessly.)
#[test]
fn terrain_url_rows_need_download_approval_and_validate_their_template() {
    let mut s = Session::new("url");
    let template = "https://example.invalid/{z}/{x}/{y}.png";
    for (row, extra) in [
        ("terrain.source_url.describe", json!({})),
        (
            "terrain.layer_url.import",
            json!({"copy_into_map": true, "processing_crs": "EPSG:3857", "resolution": 30.0,
                   "map_scale_denominator": 25000.0, "name": "Remote"}),
        ),
    ] {
        let args = merged(json!({"url": template, "encoding": "terrarium"}), extra);
        let request = InvokeRequest::new(row, args.clone());
        match s.invoke(request.clone()) {
            Outcome::NeedsApproval { effect, scope, .. } => {
                assert_eq!(scope, row);
                assert_eq!(
                    effect,
                    crate::capabilities::find(row).unwrap().effect,
                    "{row}"
                );
            }
            other => panic!("{row}: {}", other.to_json()),
        }
        assert_eq!(
            s.policy_check(&request).map(|d| matches!(d, crate::policy::Decision::NeedsApproval { reason_code, .. } if reason_code == "policy.download")),
            Ok(true),
            "{row}"
        );
        // Approved, a template without its tile selection is refused.
        assert_eq!(
            problems(&invoke_approved(&mut s, request)),
            vec![(
                "/tile_selection".to_string(),
                "missing_required".to_string()
            )],
            "{row}"
        );
    }
    assert!(s.list_layers().is_empty());
    let mut s = Session::new("url");
    let full = json!({"url": template, "band": 1, "vertical_unit": "metres",
                      "horizontal_crs": "EPSG:3857", "encoding": "terrarium",
                      "tile_selection": {"zoom": 12, "min_x": 1, "min_y": 1, "max_x": 1,
                                         "max_y": 0},
                      "tile_size": 256, "attribution": "test"});
    // An inverted selection fails in the provider, before any request.
    let outcome = invoke_approved(
        &mut s,
        InvokeRequest::new("terrain.source_url.describe", full.clone()),
    );
    assert!(
        !matches!(outcome, Outcome::Success { .. }),
        "{}",
        outcome.to_json()
    );
    conformance::assert_reads_every_argument(&mut s, "terrain.source_url.describe", full);
}

// --------------------------------------------------------------------- jobs

fn import_args(path: &Path) -> Value {
    json!({
        "sources": [{"location": {"type": "linked_file", "path": path},
                     "band": 1, "horizontal_crs": null, "vertical_unit": "metres",
                     "expected_revision": null, "tile_selection": null}],
        "copy_into_map": true,
        "processing_crs": "EPSG:2056",
        "resolution": 10.0,
        "map_scale_denominator": 25000.0,
        "name": "Relief",
    })
}

/// The 256 MiB budget the derived-vector rows use.
fn big_control() -> TerrainReadControl {
    TerrainReadControl::new(256 * 1024 * 1024).unwrap()
}

fn named(s: &Session, name: &str) -> String {
    s.list_layers()
        .into_iter()
        .find(|l| l.name == name)
        .unwrap()
        .id
}

fn job(s: &Session, id: &Value) -> JobRecord {
    s.job_record(id.as_str().unwrap()).unwrap()
}

/// `terrain.layer.import` is `snapshot_terrain_import` → `prepare` →
/// `commit_terrain_import`, as one inline import job and one undo step; a
/// replayed idempotency key returns that job and imports nothing.
#[test]
fn terrain_layer_import_matches_session() {
    let (dir, direct, direct_id) = terrain_session();
    let path = dir.path().join("dem.tif");
    let mut s = Session::new("import");
    let request = InvokeRequest::new("terrain.layer.import", import_args(&path))
        .with_idempotency_key(Some("import-1".into()));
    let outcome = s.invoke(request.clone());
    let Outcome::Success {
        revision, result, ..
    } = outcome
    else {
        panic!("{}", outcome.to_json());
    };
    assert_eq!(revision, 1);
    assert_eq!(s.take_change_events().len(), 1);
    let id = result["layer"]["id"].as_str().unwrap().to_string();
    assert_eq!(result["layer"]["kind"], "terrain");
    let record = job(&s, &result["job_id"]);
    assert_eq!(record.state, JobState::Completed);
    assert_eq!(record.kind, crate::JobKind::Import);
    assert_eq!(record.operation_id.as_deref(), Some("terrain.layer.import"));
    assert_eq!(record.result, Some(json!({"layer_id": id})));
    // The same document as the direct import, but for its own ids.
    let ours = s.terrain_document(&id).unwrap();
    let theirs = direct.terrain_document(&direct_id).unwrap();
    assert_eq!(ours.processing, theirs.processing);
    assert_eq!(ours.preprocessing, theirs.preprocessing);
    assert_eq!(ours.map_scale_denominator, theirs.map_scale_denominator);
    assert_eq!(ours.sources.len(), theirs.sources.len());
    assert_eq!(ours.sources[0].band, theirs.sources[0].band);
    assert_eq!(terrain_state(&s, &id), terrain_state(&direct, &direct_id));
    // A replay returns the job, imports nothing.
    let replay = s.invoke(request);
    let Outcome::Success {
        result: again,
        summary,
        ..
    } = replay
    else {
        panic!("{}", replay.to_json());
    };
    assert_eq!(again["id"], result["job_id"]);
    assert!(summary.contains("already completed"), "{summary}");
    assert_eq!(s.list_layers().len(), 1);
    assert_eq!(s.revision(), 1);
    s.undo().unwrap();
    assert!(s.list_layers().is_empty(), "one undo step");
    // Every argument, into a group.
    let (mut g, _d, vector) = conformance::session_with_layer();
    let group = g.group_layers(&[vector], "Group").unwrap().id;
    let full = merged(import_args(&path), json!({"parent_id": group}));
    conformance::assert_reads_every_argument(&mut g, "terrain.layer.import", full);
    let terrain = g
        .list_layers()
        .into_iter()
        .find(|l| l.kind == "terrain")
        .unwrap();
    assert_eq!(terrain.parent_id.as_deref(), Some(group.as_str()));
    // Read-only: denied, no job.
    let mut r = Session::new("read only");
    r.set_terrain_edit_permission(false);
    assert_eq!(
        r.invoke(InvokeRequest::new(
            "terrain.layer.import",
            import_args(&path)
        )),
        denied("terrain.layer.import", "terrain_writable")
    );
    assert!(r.job_list().is_empty());
}

/// Cancels the first job that reports `stage`, from another thread,
/// through the registry, before the observer returns.
struct CancelOnPrepare {
    stage: &'static str,
    minimum_done: u64,
    requests: Mutex<Option<mpsc::Sender<String>>>,
    done: Mutex<mpsc::Receiver<()>>,
}
impl JobObserver for CancelOnPrepare {
    fn job_event(&self, event: &JobEvent) {
        let preparing = event
            .job
            .progress
            .as_ref()
            .is_some_and(|p| p.stage == self.stage && p.done >= self.minimum_done);
        if !preparing {
            return;
        }
        let requests = self.requests.lock().unwrap().take();
        if let Some(requests) = requests {
            requests.send(event.job.id.to_string()).unwrap();
            self.done
                .lock()
                .unwrap()
                .recv_timeout(std::time::Duration::from_secs(10))
                .expect("registry cancellation hang ceiling");
        }
    }
}

/// Run `row` with `args` while another thread cancels its job at `prepare`.
fn cancelled_during_prepare(s: &mut Session, row: &str, args: Value) -> (Outcome, JobRecord) {
    cancelled_during(s, row, args, "prepare")
}

/// Run `row` with `args` while another thread cancels its job at `stage`.
fn cancelled_during(
    s: &mut Session,
    row: &str,
    args: Value,
    stage: &'static str,
) -> (Outcome, JobRecord) {
    cancelled_during_progress(s, row, args, stage, 0)
}

fn cancelled_during_progress(
    s: &mut Session,
    row: &str,
    args: Value,
    stage: &'static str,
    minimum_done: u64,
) -> (Outcome, JobRecord) {
    let registry = s.jobs();
    let (requests, received) = mpsc::channel::<String>();
    let (done, finished) = mpsc::channel();
    s.set_job_observer(Some(Arc::new(CancelOnPrepare {
        stage,
        minimum_done,
        requests: Mutex::new(Some(requests)),
        done: Mutex::new(finished),
    })));
    let canceller = std::thread::spawn(move || {
        let id = received
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("terrain progress hang ceiling");
        assert!(registry.cancel(&id).unwrap(), "acknowledged at once");
        done.send(()).unwrap();
        id
    });
    let outcome = s.invoke(InvokeRequest::new(row, args));
    let id = canceller.join().unwrap();
    s.set_job_observer(None);
    (outcome, s.job_record(&id).unwrap())
}

#[test]
fn terrain_jobs_cancel_stale_missing_asset_and_invalid_units_commit_nothing() {
    let (dir, mut s, terrain) = terrain_session();
    let path = dir.path().join("dem.tif");
    s.take_change_events();
    let revision = s.revision();
    let layers = s.list_layers().len();
    let contours = json!({"source_layer_id": terrain, "interval_m": 20.0, "name": "Contours"});
    // Cancelled while preparing: `cancelled`, the job cancelled, nothing in
    // the document.
    for (row, args) in [
        ("terrain.layer.import", import_args(&path)),
        ("terrain.contours.run", contours.clone()),
    ] {
        let (outcome, record) = cancelled_during_prepare(&mut s, row, args);
        assert_eq!(outcome, Outcome::Cancelled { job_id: None }, "{row}");
        assert_eq!(record.state, JobState::Cancelled, "{row}");
        assert!(record.cancel_requested);
        assert_eq!(record.result, None);
        assert_eq!(s.revision(), revision, "{row}: committed");
        assert_eq!(s.list_layers().len(), layers, "{row}: a layer was added");
        assert!(s.take_change_events().is_empty());
    }
    // A stale expected revision: refused before any job is registered.
    let jobs = s.job_list().len();
    for (row, args) in [
        ("terrain.layer.import", import_args(&path)),
        ("terrain.contours.run", contours.clone()),
        ("terrain.mask.verify", json!({"layer_id": terrain})),
        ("terrain.source.verify", json!({"layer_id": terrain})),
    ] {
        let mut request = InvokeRequest::new(row, args);
        request.expected_revision = Some(revision - 1);
        assert_eq!(
            s.invoke(request),
            Outcome::StaleRevision {
                expected: revision - 1,
                actual: revision
            },
            "{row}"
        );
    }
    assert_eq!(s.job_list().len(), jobs, "a stale call registered a job");
    // A missing DEM: `failed`, the job failed, no layer.
    let missing = dir.path().join("missing.tif");
    let outcome = s.invoke(InvokeRequest::new(
        "terrain.layer.import",
        import_args(&missing),
    ));
    assert!(
        matches!(outcome, Outcome::Failed { .. }),
        "{}",
        outcome.to_json()
    );
    let record = s
        .job_list()
        .into_iter()
        .find(|j| j.state == JobState::Failed)
        .expect("a failed job");
    assert_eq!(record.operation_id.as_deref(), Some("terrain.layer.import"));
    assert!(record.diagnostic.is_some());
    assert_eq!(s.list_layers().len(), layers);
    assert_eq!(s.revision(), revision);
    // Invalid units: interval in both or neither unit, an unknown vertical unit.
    for args in [
        json!({"source_layer_id": terrain, "interval_m": 20.0, "interval_ft": 50.0, "name": "C"}),
        json!({"source_layer_id": terrain, "name": "C"}),
    ] {
        assert_eq!(
            problems(&s.invoke(InvokeRequest::new("terrain.contours.run", args))),
            vec![("/interval_m".to_string(), "missing_required".to_string())]
        );
    }
    assert_eq!(
        problems(&s.invoke(InvokeRequest::new(
            "terrain.contours.run",
            json!({"source_layer_id": terrain, "interval_m": 20.0, "base_ft": 3.0, "name": "C"})
        ))),
        vec![("/base_ft".to_string(), "unknown_field".to_string())]
    );
    let mut yards = import_args(&path);
    yards["sources"][0]["vertical_unit"] = json!("yards");
    assert_eq!(
        problems(&s.invoke(InvokeRequest::new("terrain.layer.import", yards))),
        vec![("/sources".to_string(), "type".to_string())]
    );
    assert_eq!(s.list_layers().len(), layers);
    assert_eq!(s.revision(), revision);
    assert_eq!(s.job_list().len(), jobs + 1, "only the missing DEM's job");
    assert!(s.take_change_events().is_empty());
}

#[test]
fn terrain_surface_preview_publish_and_inspect_match_the_staged_recipe() {
    let (dir, mut s, source) = terrain_session();
    let before = s.revision();
    let untouched = s.terrain_document(&source).unwrap();
    let args = json!({"source_layer_id":source, "azimuth_deg":305., "altitude_deg":53.,
        "z_factor":1.3, "contour_interval_m":20., "fill_small_voids":true, "name":"Terrain surface", "add_to_map":false});
    let preview = result(s.invoke(InvokeRequest::new("terrain.surface.run", args.clone())));
    assert_eq!(s.revision(), before);
    assert_eq!(s.list_layers().len(), 1);
    assert_eq!(preview["published"], false);
    assert!(preview["preview_width"].as_u64().unwrap() > 0);
    assert_eq!(job(&s, &preview["job_id"]).state, JobState::Completed);

    let mut publish = args.clone();
    publish["add_to_map"] = true.into();
    let result_group = result(s.invoke(InvokeRequest::new("terrain.surface.run", publish)));
    let id = result_group["layer"]["id"].as_str().unwrap();
    assert_eq!(result_group["layer"]["kind"], "group");
    assert_eq!(s.revision(), before + 1);
    assert_eq!(s.list_layers().len(), 4);
    assert_eq!(s.project().schema_version, 8);
    assert_eq!(result_group["contour_count"], preview["contour_count"]);
    assert_eq!(s.terrain_document(&source).unwrap(), untouched);
    let children = s
        .list_layers()
        .into_iter()
        .filter(|l| l.parent_id.as_deref() == Some(id))
        .collect::<Vec<_>>();
    assert_eq!(children.len(), 2);
    let relief = s
        .terrain_document(&children.iter().find(|l| l.kind == "terrain").unwrap().id)
        .unwrap();
    assert!(relief.preprocessing.unwrap().void_fill.is_some());
    let contours = s
        .terrain_vector_lineage(&children.iter().find(|l| l.kind == "vector").unwrap().id)
        .unwrap()
        .unwrap();
    assert!(contours.input.preprocessing.void_fill.is_none());
    assert_eq!(
        contours.feature_count,
        result_group["contour_count"].as_u64().unwrap()
    );
    let inspect = InvokeRequest::new("terrain.surface_recipe.get", json!({"layer_id":id}));
    let saved = result(s.invoke(inspect.clone()));
    assert_eq!(saved["recipe"]["fill_small_voids"], true);
    assert_eq!(saved["recipe"]["source_layer"], source);
    assert_eq!(saved["recipe"]["azimuth_deg"], 305.);
    let package = dir.path().join("surface.bcarto");
    let manifest = s.save_package(&package).unwrap();
    assert_eq!(manifest.schema_version, 8);
    let mut reopened = Session::open_package(&package).unwrap();
    assert_eq!(result(reopened.invoke(inspect)), saved);
    assert_eq!(s.undo().unwrap().as_deref(), Some("Build Terrain Surface"));
    assert_eq!(s.list_layers().len(), 1);
    assert_eq!(s.project().schema_version, 6);
    s.redo().unwrap();
    assert_eq!(s.project().schema_version, 8);
    assert_eq!(s.list_layers().len(), 4);
}

#[cfg(unix)]
#[test]
fn terrain_surface_refuses_changed_reference_and_native_close_before_publication() {
    for boundary in ["before_add", "after_sql", "retarget_alias", "native_close"] {
        let dir = tempfile::tempdir().unwrap();
        let dem = dir.path().join("member.tif");
        gradient_geotiff(&dem);
        let link = dir.path().join("reference.tif");
        std::os::unix::fs::symlink(&dem, &link).unwrap();
        let vrt = dir.path().join("inner.vrt");
        remote_child_vrt(&vrt, link.to_str().unwrap());
        let root = dir.path().join("outer.vrt");
        remote_child_vrt(&root, vrt.to_str().unwrap());
        let mut s = Session::new("Surface reference");
        let mut spec = crate::terrain::test_support::import_spec(&root);
        spec.ownership = TerrainSourceOwnership::Linked;
        let input = s
            .snapshot_terrain_import(spec, read_control())
            .unwrap()
            .prepare()
            .unwrap();
        let layer = s
            .commit_terrain_import(input, "Reference in place")
            .unwrap();
        s.db = Some(carto_data::Database::open_in_memory().unwrap());
        let tables = |s: &Session| {
            s.db.as_ref()
                .unwrap()
                .list_tables()
                .unwrap()
                .into_iter()
                .map(|t| t.name)
                .collect::<Vec<_>>()
        };
        let before_tables = tables(&s);
        let before = (
            s.project_json().unwrap(),
            s.revision(),
            s.history.undo_step_id(),
        );
        s.take_change_events();
        let recipe = carto_core::TerrainSurfaceRecipe {
            source_layer: layer.id.parse().unwrap(),
            azimuth_deg: 315.,
            altitude_deg: 45.,
            z_factor: 1.,
            fill_small_voids: false,
            contour_interval_m: 10.,
        };
        let snapshot = s.snapshot_terrain_surface(recipe, big_control()).unwrap();
        let job_id = snapshot.job_id().to_string();
        let prepared = snapshot.prepare().unwrap();
        assert!(prepared.contour_count() > 0);
        if boundary == "before_add" {
            std::fs::rename(&dem, dir.path().join("moved.tif")).unwrap();
            assert!(prepared.verify_for_publication().is_err());
        } else {
            let prepared = prepared.verify_for_publication().unwrap();
            let owner = s.agent_document_control();
            let commit = owner.native_commit_control().unwrap();
            let (entered, reached) = mpsc::channel();
            let (released, release) = mpsc::channel();
            s.terrain_job_before_publication =
                Some(Arc::new(crate::jobs::TerrainJobPublicationGate {
                    entered,
                    release: Mutex::new(release),
                }));
            let captured = owner.clone();
            std::thread::scope(|scope| {
                let task = scope.spawn(|| {
                    s.with_native_edit(&captured, &commit, |s| {
                        s.commit_terrain_surface(prepared, "Composite")
                    })
                });
                reached
                    .recv_timeout(std::time::Duration::from_secs(15))
                    .unwrap();
                if boundary == "after_sql" {
                    std::fs::write(&dem, b"replacement elevation bytes").unwrap();
                } else if boundary == "retarget_alias" {
                    let other = dir.path().join("other.tif");
                    gradient_geotiff(&other);
                    std::fs::remove_file(&link).unwrap();
                    std::os::unix::fs::symlink(other, &link).unwrap();
                } else {
                    owner.invalidate();
                }
                released.send(()).unwrap();
                assert!(task.join().unwrap().is_err());
            });
        }
        assert_eq!(
            (
                s.project_json().unwrap(),
                s.revision(),
                s.history.undo_step_id()
            ),
            before
        );
        assert!(s.take_change_events().is_empty());
        assert_eq!(
            tables(&s),
            before_tables,
            "{boundary}: SQL table survived refusal"
        );
        assert_ne!(s.job_record(&job_id).unwrap().state, JobState::Completed);
    }
}

/// `terrain.contours.run` is `snapshot_contours` → `prepare` →
/// `commit_contours`, as one inline import job and one undo step.
#[test]
fn terrain_contours_run_matches_session() {
    let (_dir, mut s, terrain) = terrain_session();
    let (_d2, mut direct, other) = terrain_session();
    let settings = crate::derived_terrain::ContourSettings {
        interval: 20.,
        base: 0.,
        unit: crate::derived_terrain::ContourUnit::Metres,
        index_every: 5,
        index_offset: 0,
        simplification: crate::derived_terrain::ContourSimplification::None,
    };
    let prepared = direct
        .snapshot_contours(
            crate::derived_terrain::ContourSpec {
                source: other.parse().unwrap(),
                aoi: None,
                settings,
                parent: None,
                replace: None,
            },
            big_control(),
        )
        .unwrap()
        .prepare()
        .unwrap();
    let expected = prepared.descriptor().feature_count;
    direct.commit_contours(prepared, "Contours").unwrap();
    s.take_change_events();
    let revision = s.revision();
    let args = json!({"source_layer_id": terrain, "interval_m": 20.0, "name": "Contours"});
    let got = result(s.invoke(InvokeRequest::new("terrain.contours.run", args)));
    assert_eq!(s.revision(), revision + 1);
    assert_eq!(got["feature_count"], expected);
    assert_eq!(got["layer"]["kind"], "vector");
    let record = job(&s, &got["job_id"]);
    assert_eq!(record.state, JobState::Completed);
    assert_eq!(record.kind, crate::JobKind::Terrain);
    assert_eq!(record.label, "Generate contours");
    assert_eq!(
        record.progress.as_ref().map(|p| p.stage.as_str()),
        Some("commit")
    );
    let layer = got["layer"]["id"].as_str().unwrap();
    assert_eq!(
        s.contour_source_info(layer).unwrap().settings,
        direct
            .contour_source_info(&named(&direct, "Contours"))
            .unwrap()
            .settings
    );
    s.undo().unwrap();
    assert_eq!(s.list_layers().len(), 1, "one undo step");
    s.redo().unwrap();
    // Feet, a window and a replacement regenerate the layer in place.
    let feet = json!({"source_layer_id": terrain, "interval_ft": 50.0, "base_ft": 0.0,
                      "aoi": {"x": 0, "y": 0, "width": 8, "height": 8},
                      "replace_layer_id": layer, "name": "Contours"});
    let replaced = result(s.invoke(InvokeRequest::new("terrain.contours.run", feet)));
    assert_eq!(replaced["layer"]["id"], layer, "regenerated in place");
    assert_eq!(
        s.contour_source_info(layer).unwrap().settings.unit,
        crate::derived_terrain::ContourUnit::InternationalFeet
    );
    // Locked, then read-only.
    let (_d3, mut r, terrain) = terrain_session();
    let args = json!({"source_layer_id": terrain, "interval_m": 20.0, "name": "Contours"});
    assert!(r.set_layer_locked(&terrain, true).unwrap());
    assert_eq!(
        r.invoke(InvokeRequest::new("terrain.contours.run", args.clone())),
        denied("terrain.contours.run", "unlocked")
    );
    r.set_terrain_edit_permission(false);
    assert_eq!(
        r.invoke(InvokeRequest::new("terrain.contours.run", args)),
        denied("terrain.contours.run", "terrain_writable")
    );
    // Every declared argument is read (the feet pair cannot be given with
    // the metres pair).
    let (_d4, mut t, terrain) = terrain_session();
    let generated = result(t.invoke(InvokeRequest::new(
        "terrain.contours.run",
        json!({"source_layer_id": terrain, "interval_m": 20.0, "name": "Contours"}),
    )));
    let generated = generated["layer"]["id"].as_str().unwrap().to_string();
    let parent = t
        .group_layers(std::slice::from_ref(&generated), "Generated")
        .unwrap()
        .id;
    let full = json!({"source_layer_id": terrain, "interval_m": 25.0, "base_m": 0.0,
                      "index_every": 5, "index_offset": 0, "simplify_tolerance": 1.0,
                      "aoi": {"x": 0, "y": 0, "width": 16, "height": 16},
                      "replace_layer_id": generated, "parent_id": parent,
                      "name": "Contours"});
    conformance_reads(
        &mut t,
        "terrain.contours.run",
        full,
        &["interval_ft", "base_ft"],
    );
}

/// [`conformance::assert_reads_every_argument`] for a row whose arguments
/// exclude each other: `absent` are declared but cannot be given together
/// with the others, so they must at least be read.
fn conformance_reads(s: &mut Session, row: &str, args: Value, absent: &[&str]) {
    let spec = crate::capabilities::find(row).unwrap();
    let request = InvokeRequest::new(row, args.clone());
    let (outcome, read) = s.dispatch(
        request,
        crate::capabilities::registry::Registry::with_fakes(),
    );
    assert!(
        matches!(outcome, Outcome::Success { .. }),
        "{}",
        outcome.to_json()
    );
    let read: Vec<String> = read.unwrap().names_read().map(str::to_string).collect();
    for p in spec.arguments {
        assert!(
            read.iter().any(|r| r == p.name),
            "{row}: the handler never reads {}",
            p.name
        );
        assert!(
            args.get(p.name).is_some() || absent.contains(&p.name),
            "{row}: {} not given",
            p.name
        );
    }
}

#[test]
fn terrain_classes_run_matches_session() {
    let (_dir, mut s, terrain) = terrain_session();
    let (_d2, mut direct, other) = terrain_session();
    let mut settings = crate::derived_terrain::ClassSettings::slope();
    settings.boundaries_deg = vec![0., 15., 30., 90.];
    let prepared = direct
        .snapshot_classes(
            crate::derived_terrain::ClassSpec {
                source: other.parse().unwrap(),
                aoi: None,
                settings,
                parent: None,
                replace: None,
            },
            big_control(),
        )
        .unwrap()
        .prepare()
        .unwrap();
    let expected = prepared.descriptor().feature_count;
    direct.commit_classes(prepared, "Slope").unwrap();
    s.take_change_events();
    let revision = s.revision();
    let args = json!({"source_layer_id": terrain, "kind": "slope",
                      "boundaries": [0.0, 15.0, 30.0, 90.0], "name": "Slope"});
    let got = result(s.invoke(InvokeRequest::new("terrain.classes.run", args)));
    assert_eq!(s.revision(), revision + 1);
    assert_eq!(got["feature_count"], expected);
    let record = job(&s, &got["job_id"]);
    assert_eq!(record.state, JobState::Completed);
    assert_eq!(record.kind, crate::JobKind::Terrain);
    assert_eq!(record.label, "Generate classes");
    let layer = got["layer"]["id"].as_str().unwrap().to_string();
    assert_eq!(
        result_json(&s.class_source_info(&layer).unwrap().settings).unwrap(),
        result_json(
            &direct
                .class_source_info(&named(&direct, "Slope"))
                .unwrap()
                .settings
        )
        .unwrap()
    );
    s.undo().unwrap();
    assert_eq!(s.list_layers().len(), 1, "one undo step");
    s.redo().unwrap();
    let parent = s
        .group_layers(std::slice::from_ref(&layer), "Generated")
        .unwrap()
        .id;
    let full = json!({"source_layer_id": terrain, "kind": "slope",
                      "boundaries": [0.0, 20.0, 90.0],
                      "aoi": {"x": 0, "y": 0, "width": 16, "height": 16},
                      "replace_layer_id": layer, "parent_id": parent, "name": "Slope"});
    conformance::assert_reads_every_argument(&mut s, "terrain.classes.run", full);
    s.set_terrain_edit_permission(false);
    assert_eq!(
        s.invoke(InvokeRequest::new(
            "terrain.classes.run",
            json!({"source_layer_id": terrain, "kind": "aspect",
                   "boundaries": [0.0, 180.0], "name": "Aspect"})
        )),
        denied("terrain.classes.run", "terrain_writable")
    );
}

#[test]
fn terrain_mask_verify_runs_one_inline_job_and_changes_nothing() {
    let (dir, mut s, id) = terrain_session();
    lakes(&mut s, &id, dir.path());
    let args = json!({"layer_id": id, "shade": node_ref(&s, &id, 0),
                      "polygon_layer": lakes_id(&s), "feather": 60.0});
    result(call(&mut s, "terrain.lake_flattening.add", args));
    s.take_change_events();
    let revision = s.revision();
    let direct = result_json(
        &s.verify_terrain_masks_job(&id, big_control(), JobRequest::default())
            .unwrap()
            .into_new()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(direct.as_array().unwrap().len(), 1);
    let request = InvokeRequest::new("terrain.mask.verify", json!({"layer_id": id}))
        .with_idempotency_key(Some("masks".into()));
    let got = result(s.invoke(request.clone()));
    assert_eq!(got["dependencies"], direct);
    let record = job(&s, &got["job_id"]);
    assert_eq!(record.kind, crate::JobKind::Terrain);
    assert_eq!(record.state, JobState::Completed);
    assert_eq!(record.label, "Verify terrain masks");
    assert_eq!(record.result, Some(json!({"dependencies": direct})));
    assert_eq!(result(s.invoke(request))["id"], got["job_id"], "replayed");
    assert_eq!(s.revision(), revision);
    assert!(s.take_change_events().is_empty());
    conformance::assert_reads_every_argument(
        &mut s,
        "terrain.mask.verify",
        json!({"layer_id": id}),
    );
}

#[test]
fn terrain_source_verify_runs_one_inline_job_and_changes_nothing() {
    let (_dir, mut s, id) = terrain_session();
    s.take_change_events();
    let revision = s.revision();
    let got = result(s.invoke(InvokeRequest::new(
        "terrain.source.verify",
        json!({"layer_id": id}),
    )));
    assert_eq!(got["ready"], true, "{got}");
    assert_eq!(got["diagnostics"], json!([]));
    let record = job(&s, &got["job_id"]);
    assert_eq!(record.kind, crate::JobKind::Terrain);
    assert_eq!(record.label, "Verify terrain sources");
    assert_eq!(record.state, JobState::Completed);
    assert_eq!(
        record.result,
        Some(json!({"ready": true, "diagnostics": []}))
    );
    let direct = s
        .verify_terrain_sources_job(&id, big_control(), JobRequest::default())
        .unwrap()
        .into_new()
        .unwrap();
    assert!(direct.ready);
    assert_eq!(s.revision(), revision);
    assert!(!s.can_redo());
    assert!(s.take_change_events().is_empty());
    conformance::assert_reads_every_argument(
        &mut s,
        "terrain.source.verify",
        json!({"layer_id": id}),
    );
}

#[test]
fn terrain_pipeline_run_streams_a_local_dem_without_document_edits() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("dem.tif");
    gradient_geotiff(&path);
    let mut s = Session::new("run");
    let args = json!({"dem": path, "vertical_unit": "metres", "processing_crs": "EPSG:2056",
                      "origin_x": 2600000.0, "origin_y": 1200000.0, "resolution": 10.0,
                      "width": 16, "height": 16, "backend": "cpu", "tile_size": 8});
    let got = result(s.invoke(InvokeRequest::new("terrain.pipeline.run", args.clone())));
    assert_eq!(got["tiles"], 4);
    assert!(got["valid_cells"].as_u64().unwrap() > 0, "{got}");
    assert_eq!(s.revision(), 0);
    let records = s.job_list();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].kind, crate::JobKind::Terrain);
    assert_eq!(records[0].label, "Run terrain pipeline");
    assert_eq!(records[0].state, JobState::Completed);
    // The same report as the session's runner, but for timings.
    let budget = crate::terrain_execution::TerrainMemoryBudget::new(
        256 << 20,
        crate::terrain_execution::physical_memory_bytes().unwrap(),
    )
    .unwrap();
    let mut source = TerrainSourceRequest::linked(path.to_str().unwrap());
    source.vertical_unit = Some(VerticalUnit::Metres);
    let direct = crate::terrain_execution::run_terrain_pipeline(
        crate::terrain_execution::TerrainRunRequest {
            source,
            pipeline: None,
            map_scale_denominator: 25_000.,
            grid: ProcessingGrid {
                crs: carto_core::Crs::Epsg { code: 2056 },
                origin: [2_600_000., 1_200_000.],
                resolution_m: 10.,
                width: 16,
                height: 16,
            },
            tile_size: 8,
            backend: crate::terrain_execution::Backend::Cpu,
        },
        &budget,
        &budget.control(),
    )
    .unwrap();
    for key in ["tiles", "valid_cells", "checksum", "map_scale_denominator"] {
        assert_eq!(got[key], direct[key], "{key}");
    }
    // A URL is refused; every argument is read.
    let mut remote = args.clone();
    remote["dem"] = json!("https://example.invalid/dem.tif");
    assert_eq!(
        problems(&s.invoke(InvokeRequest::new("terrain.pipeline.run", remote))),
        vec![("/dem".to_string(), "format".to_string())]
    );
    let (_d, mut t, id) = terrain_session();
    let full = merged(
        args,
        json!({"pipeline": pipeline_json(&t, &id), "map_scale": 50000.0,
               "budget_bytes": 67108864}),
    );
    conformance::assert_reads_every_argument(&mut t, "terrain.pipeline.run", full);
}

#[test]
fn terrain_benchmark_run_reports_a_small_procedural_workload() {
    let mut s = Session::new("benchmark");
    let args = json!({"width": 256, "height": 256, "tile_size": 128, "backend": "cpu",
                      "budget_bytes": 67108864});
    let got = result(s.invoke(InvokeRequest::new("terrain.benchmark.run", args.clone())));
    assert!(got.is_object(), "{got}");
    let records = s.job_list();
    assert_eq!(records[0].label, "Terrain benchmark");
    assert_eq!(records[0].state, JobState::Completed);
    assert_eq!(s.revision(), 0);
    conformance::assert_reads_every_argument(&mut s, "terrain.benchmark.run", args);
}

#[test]
fn terrain_operation_cancel_routes_to_the_job_registry() {
    let mut s = Session::new("cancel");
    let spec = JobSpec::import("terrain.layer.import", JobRequest::default());
    let JobTicket::New(handle) = s.register_job(spec).unwrap() else {
        panic!("a new job");
    };
    handle.start().unwrap();
    let id = handle.id().to_string();
    let got = result(s.invoke(InvokeRequest::new(
        "terrain.operation.cancel",
        json!({"job_id": id}),
    )));
    assert_eq!(got, json!({"job_id": id, "acknowledged": true}));
    assert_eq!(s.job_record(&id).unwrap().state, JobState::Cancelling);
    let _ = handle.finish::<()>(Err(crate::SessionError::Cancelled), Vec::new(), None);
    assert_eq!(s.job_record(&id).unwrap().state, JobState::Cancelled);
    let again = result(s.invoke(InvokeRequest::new(
        "terrain.operation.cancel",
        json!({"job_id": id}),
    )));
    assert_eq!(again["acknowledged"], false);
    for unknown in ["00000000-0000-4000-8000-000000000000", "not-a-job"] {
        assert_eq!(
            problems(&s.invoke(InvokeRequest::new(
                "terrain.operation.cancel",
                json!({"job_id": unknown})
            ))),
            vec![("/job_id".to_string(), "missing_target".to_string())]
        );
    }
    assert_eq!(s.revision(), 0);
    conformance::assert_reads_every_argument(
        &mut s,
        "terrain.operation.cancel",
        json!({"job_id": id}),
    );
}

/// The render controls through `invoke`, on this machine's terrain
/// renderer: cancel a request, retry it, read the status. Without a
/// renderer, cancel and retry fail and the status is empty.
#[test]
fn terrain_render_cancel_retry_and_status_through_invoke() {
    let (_dir, mut s, id) = terrain_session();
    let args = json!({"layer_id": id, "request_id": "none"});
    for row in ["terrain.render.cancel", "terrain.render.retry"] {
        assert!(matches!(
            s.invoke(InvokeRequest::new(row, args.clone())),
            Outcome::Failed { message } if message.contains("has not started")
        ));
    }
    let gpu = crate::terrain_execution::TerrainExecutor::new(
        crate::terrain_execution::Backend::RequireMetal,
        0,
    );
    if !gpu.metal_available() {
        assert!(
            std::env::var_os("CARTO_REQUIRE_GPU").is_none_or(|v| v != "1"),
            "Metal required"
        );
        eprintln!("skipped terrain_render_cancel_retry_and_status_through_invoke: no Metal device");
        return;
    }
    s.synchronize_terrain_scene(TerrainQuality::Final).unwrap();
    let statuses = result(s.invoke(InvokeRequest::new("terrain.render_status.get", json!({}))));
    assert_eq!(statuses, result_json(&s.terrain_render_status()).unwrap());
    let request = statuses[0]["request_id"].as_str().unwrap().to_string();
    let revision = s.revision();
    let cancel = json!({"layer_id": id, "request_id": request});
    assert_eq!(
        result(s.invoke(InvokeRequest::new("terrain.render.cancel", cancel))),
        json!(true)
    );
    let cancelled = result(s.invoke(InvokeRequest::new("terrain.render_status.get", json!({}))));
    assert_eq!(cancelled[0]["stage"], "cancelled");
    let renamed = cancelled[0]["request_id"].as_str().unwrap().to_string();
    let retry = json!({"layer_id": id, "request_id": renamed});
    assert_eq!(
        result(s.invoke(InvokeRequest::new("terrain.render.retry", retry.clone()))),
        json!(true)
    );
    let resumed = result(s.invoke(InvokeRequest::new("terrain.render_status.get", json!({}))));
    assert_ne!(resumed[0]["stage"], "cancelled");
    assert_eq!(s.revision(), revision, "render controls commit nothing");
    assert!(!s.can_redo());
    conformance::assert_reads_every_argument(&mut s, "terrain.render.retry", retry);
    let status = result(s.invoke(InvokeRequest::new("terrain.render_status.get", json!({}))));
    let current = status[0]["request_id"].as_str().unwrap().to_string();
    conformance::assert_reads_every_argument(
        &mut s,
        "terrain.render.cancel",
        json!({"layer_id": id, "request_id": current}),
    );
}

// ------------------------------------------------------- local-only reads

/// A 16 × 16 VRT whose only child is the remote `child`.
fn remote_child_vrt(path: &Path, child: &str) {
    std::fs::write(
        path,
        format!(
            r#"<VRTDataset rasterXSize="16" rasterYSize="16">
  <SRS>EPSG:2056</SRS>
  <GeoTransform>2600000, 10, 0, 1200000, 0, -10</GeoTransform>
  <VRTRasterBand dataType="Float32" band="1">
    <SimpleSource>
      <SourceFilename relativeToVRT="0">{child}</SourceFilename>
      <SourceBand>1</SourceBand>
    </SimpleSource>
  </VRTRasterBand>
</VRTDataset>
"#
        ),
    )
    .unwrap();
}

/// The local rows read local files only: a linked VRT whose child is
/// `https://` or `/vsicurl/` is refused as `validation_error` code `enum`
/// before any request (the child is a closed local port, so a request
/// would fail as `failed`, not as this refusal), and a layer whose terrain
/// reads a remote source is `denied prerequisite.network` on the
/// layer-reading job rows, before any job is registered.
#[test]
fn terrain_local_rows_refuse_a_vrt_with_a_remote_child_without_network() {
    let dir = tempfile::tempdir().unwrap();
    for (i, child) in [
        "https://127.0.0.1:9/child.tif",
        "/vsicurl/https://127.0.0.1:9/child.tif",
    ]
    .into_iter()
    .enumerate()
    {
        let vrt = dir.path().join(format!("remote-{i}.vrt"));
        remote_child_vrt(&vrt, child);
        let mut s = Session::new("local");
        let source = json!({"location": {"type": "linked_file", "path": vrt},
                            "band": 1, "horizontal_crs": null, "vertical_unit": "metres",
                            "expected_revision": null, "tile_selection": null});
        let outcome = s.invoke(InvokeRequest::new(
            "terrain.source.describe",
            json!({"source": source}),
        ));
        assert_eq!(
            problems(&outcome),
            vec![("/source".to_string(), "enum".to_string())],
            "{child}"
        );
        let mut import = import_args(&vrt);
        import["copy_into_map"] = json!(false);
        let outcome = s.invoke(InvokeRequest::new("terrain.layer.import", import));
        assert_eq!(
            problems(&outcome),
            vec![("/sources".to_string(), "enum".to_string())],
            "{child}"
        );
        assert!(s.list_layers().is_empty());
        let run = json!({"dem": vrt, "vertical_unit": "metres", "processing_crs": "EPSG:2056",
                         "origin_x": 2600000.0, "origin_y": 1200000.0, "resolution": 10.0,
                         "width": 16, "height": 16, "backend": "cpu"});
        let outcome = s.invoke(InvokeRequest::new("terrain.pipeline.run", run));
        assert_eq!(
            problems(&outcome),
            vec![("/dem".to_string(), "enum".to_string())],
            "{child}"
        );
        assert_eq!(s.revision(), 0);
    }
    // A layer whose source is remote (as terrain.layer_url.import links
    // one): the layer-reading job rows are denied before any job.
    let (_dir, mut s, id) = terrain_session();
    let layer = s.existing_layer(&id).unwrap();
    let Some(carto_core::LayerKind::Terrain { document }) =
        s.project.layer_mut(layer).map(|l| &mut l.kind)
    else {
        panic!("a terrain layer");
    };
    document.sources[0].location = TerrainLocation::Https {
        url: "https://127.0.0.1:9/dem.tif".into(),
    };
    let jobs = s.job_list().len();
    for (row, args) in [
        ("terrain.source.verify", json!({"layer_id": id})),
        ("terrain.mask.verify", json!({"layer_id": id})),
        (
            "terrain.contours.run",
            json!({"source_layer_id": id, "interval_m": 20.0, "name": "C"}),
        ),
        (
            "terrain.classes.run",
            json!({"source_layer_id": id, "kind": "slope",
                   "boundaries": [0.0, 15.0, 90.0], "name": "S"}),
        ),
    ] {
        assert_eq!(
            s.invoke(InvokeRequest::new(row, args)),
            denied(row, "network"),
            "{row}"
        );
    }
    assert_eq!(s.job_list().len(), jobs, "no job for a refused call");
}

/// A remote source stays a remote link: `copy_into_map: true` is refused
/// before any job or download.
#[test]
fn terrain_layer_url_import_refuses_a_managed_copy_before_any_download() {
    let mut s = Session::new("url copy");
    let args = json!({"url": "https://127.0.0.1:9/dem.tif", "copy_into_map": true,
                      "processing_crs": "EPSG:2056", "resolution": 10.0,
                      "map_scale_denominator": 25000.0, "name": "Remote"});
    assert_eq!(
        problems(&invoke_approved(
            &mut s,
            InvokeRequest::new("terrain.layer_url.import", args)
        )),
        vec![("/copy_into_map".to_string(), "range".to_string())]
    );
    assert!(s.job_list().is_empty());
    assert!(s.list_layers().is_empty());
}

/// The original is the terrain when compare was first used on the layer:
/// an edit made before that call is part of it, and baseline.revert keeps
/// that edit.
#[test]
fn terrain_compare_toggle_after_an_edit_keeps_that_edit_in_the_original() {
    let (_dir, mut s, id) = terrain_session();
    let scale = |v: f64| json!({"layer_id": id, "map_scale_denominator": v});
    result(call(&mut s, "terrain.scale.set", scale(50_000.)));
    let first = terrain_state(&s, &id);
    let on = json!({"layer_id": id, "enabled": true});
    let off = json!({"layer_id": id, "enabled": false});
    result(call(&mut s, "terrain.compare.toggle", on));
    result(call(&mut s, "terrain.compare.toggle", off));
    result(call(&mut s, "terrain.scale.set", scale(100_000.)));
    assert_eq!(
        result(call(
            &mut s,
            "terrain.baseline.revert",
            json!({"layer_id": id})
        )),
        json!(true)
    );
    assert_eq!(
        terrain_state(&s, &id),
        first,
        "the original includes the edit before the first compare"
    );
    assert_eq!(
        s.terrain_document(&id).unwrap().map_scale_denominator,
        Some(50_000.)
    );
}

/// Every cancellable terrain job row ends `cancelled` with nothing
/// committed when its job is cancelled from outside the invoke (the
/// registry, as Engine.cancel_job and job.registry.cancel do), and a
/// replayed idempotency key returns the job it started.
#[test]
fn terrain_job_rows_cancel_from_the_registry_and_replay_their_key() {
    let (dir, mut s, terrain) = terrain_session();
    lakes(&mut s, &terrain, dir.path());
    let args = json!({"layer_id": terrain, "shade": node_ref(&s, &terrain, 0),
                      "polygon_layer": lakes_id(&s), "feather": 60.0});
    result(call(&mut s, "terrain.lake_flattening.add", args));
    let dem = dir.path().join("run.tif");
    gradient_geotiff(&dem);
    let run = json!({"dem": dem, "vertical_unit": "metres", "processing_crs": "EPSG:2056",
                     "origin_x": 2600000.0, "origin_y": 1200000.0, "resolution": 10.0,
                     "width": 16, "height": 16, "backend": "cpu", "tile_size": 8});
    let classes = json!({"source_layer_id": terrain, "kind": "slope",
                         "boundaries": [0.0, 15.0, 90.0], "name": "Slope"});
    let contours = json!({"source_layer_id": terrain, "interval_m": 20.0, "name": "Contours"});
    s.take_change_events();
    let revision = s.revision();
    let layers = s.list_layers().len();
    for (row, args, stage) in [
        ("terrain.classes.run", classes.clone(), "prepare"),
        (
            "terrain.mask.verify",
            json!({"layer_id": terrain}),
            "verify",
        ),
        (
            "terrain.source.verify",
            json!({"layer_id": terrain}),
            "verify",
        ),
        ("terrain.pipeline.run", run.clone(), "run"),
    ] {
        let (outcome, record) = cancelled_during(&mut s, row, args, stage);
        assert_eq!(outcome, Outcome::Cancelled { job_id: None }, "{row}");
        assert_eq!(record.state, JobState::Cancelled, "{row}");
        assert_eq!(record.operation_id.as_deref(), Some(row));
        assert_eq!(s.revision(), revision, "{row}: committed");
        assert_eq!(s.list_layers().len(), layers, "{row}");
        assert!(s.take_change_events().is_empty(), "{row}");
    }
    // Replays: the job the key started, nothing more.
    for (row, args) in [
        ("terrain.contours.run", contours),
        ("terrain.classes.run", classes),
        ("terrain.source.verify", json!({"layer_id": terrain})),
        ("terrain.pipeline.run", run),
    ] {
        let request =
            InvokeRequest::new(row, args).with_idempotency_key(Some(format!("key {row}")));
        result(s.invoke(request.clone()));
        let jobs = s.job_list().len();
        let revision = s.revision();
        let layers = s.list_layers().len();
        let replay = result(s.invoke(request));
        assert_eq!(replay["operation_id"], json!(row), "{row}: {replay}");
        assert_eq!(replay["state"], json!("completed"), "{row}");
        assert_eq!(s.job_list().len(), jobs, "{row}: a second job");
        assert_eq!(s.revision(), revision, "{row}");
        assert_eq!(s.list_layers().len(), layers, "{row}");
    }
}

/// Discovery is what the model reads before calling the long-running rows. The
/// cancellation contract must be on each row, rather than only the cancel tool.
#[test]
fn terrain_job_discovery_exposes_inline_cancel_limits() {
    let mut session = Session::new("Cancellation contracts");
    for id in [
        "terrain.layer.import",
        "terrain.layer_url.import",
        "terrain.pipeline.run",
        "terrain.mask.verify",
        "terrain.source.verify",
        "terrain.contours.run",
        "terrain.classes.run",
    ] {
        let described = result(session.invoke(InvokeRequest::new(
            "capability.registry.describe",
            json!({"id": id}),
        )));
        let row = &described["capability"];
        assert_eq!(row["cancellable"], true, "{id}");
        let summary = row["summary"].as_str().unwrap();
        for required in [
            "Runs inline",
            "another invoke cannot interrupt",
            "Host Stop/Engine.cancel_job",
            "acknowledgement does not mean physical completion",
        ] {
            assert!(summary.contains(required), "{id}: missing {required}");
        }
    }
    let benchmark = result(session.invoke(InvokeRequest::new(
        "capability.registry.describe",
        json!({"id": "terrain.benchmark.run"}),
    )));
    assert_eq!(benchmark["capability"]["version"], 2);
    assert_eq!(benchmark["capability"]["cancellable"], true);
    let summary = benchmark["capability"]["summary"].as_str().unwrap();
    for required in [
        "1024 × 1024 by default",
        "Runs inline",
        "another invoke cannot interrupt",
        "Host Stop/Engine.cancel_job",
        "between tiles",
        "acknowledgement does not mean physical completion",
    ] {
        assert!(summary.contains(required), "benchmark: missing {required}");
    }
}

/// A listening socket independently proves that production local handlers do
/// not connect. A URL in a comment is harmless; nested SourceFilename and the
/// generated vector's own lineage determine whether the input is remote.
#[test]
fn terrain_local_rows_check_generated_lineage_and_current_nested_descriptors_without_connections() {
    use carto_core::{LayerKind, VectorSource};
    use std::net::{TcpListener, TcpStream};
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let probe = TcpStream::connect(address).unwrap();
    drop(listener.accept().unwrap());
    drop(probe);
    listener.set_nonblocking(true).unwrap();
    let remote = format!("https://{address}/dem.tif");
    let (dir, mut s, terrain) = terrain_session();
    let generated = result(s.invoke(InvokeRequest::new(
        "terrain.contours.run",
        json!({"source_layer_id": terrain, "interval_m": 20.0, "name": "Contours"}),
    )));
    let generated_id = generated["layer"]["id"].as_str().unwrap().to_string();
    let replay = InvokeRequest::new(
        "terrain.contours.run",
        json!({"source_layer_id": generated_id, "interval_m": 20.0, "name": "Second contours"}),
    )
    .with_idempotency_key(Some("generated-source-replay".into()));
    let completed = result(s.invoke(replay.clone()));

    let nested = dir.path().join("nested.dat");
    let root = dir.path().join("hidden.tif");
    let local = dir.path().join("dem.tif");
    remote_child_vrt(&nested, local.to_str().unwrap());
    remote_child_vrt(&root, nested.to_str().unwrap());
    let xml = std::fs::read_to_string(&root)
        .unwrap()
        .replace("<SRS>", &format!("<!-- {remote} -->\n<SRS>"));
    std::fs::write(&root, xml).unwrap();
    let layer = s.existing_layer(&generated_id).unwrap();
    let LayerKind::Vector {
        source: VectorSource::Table {
            derived: Some(derived),
            ..
        },
        ..
    } = &mut s.project.layer_mut(layer).unwrap().kind
    else {
        panic!("generated vector")
    };
    let original_location = derived.input.sources[0].location.clone();
    derived.input.sources[0].location = TerrainLocation::LinkedFile {
        path: root.to_string_lossy().into_owned(),
    };
    s.validate_local_terrain_input(&generated_id, &read_control())
        .unwrap();
    let revision = s.revision();
    let jobs = s.job_list().len();
    for location in [
        TerrainLocation::Https {
            url: remote.clone(),
        },
        TerrainLocation::TerrainTiles {
            template: format!("https://{address}/{{z}}/{{x}}/{{y}}.png"),
            encoding: TerrainEncoding::MapboxTerrainRgb,
            tile_size: 256,
            min_zoom: 0,
            max_zoom: 14,
        },
        TerrainLocation::LinkedFile {
            path: root.to_string_lossy().into_owned(),
        },
    ] {
        // The saved manifests still describe the prior local preparation.
        remote_child_vrt(&nested, &format!("/vsicurl/{remote}"));
        let LayerKind::Vector {
            source:
                VectorSource::Table {
                    derived: Some(derived),
                    ..
                },
            ..
        } = &mut s.project.layer_mut(layer).unwrap().kind
        else {
            unreachable!()
        };
        derived.input.sources[0].location = location;
        let replayed = result(s.invoke(replay.clone()));
        assert_eq!(
            replayed["id"], completed["job_id"],
            "replay reports the original completed job without reopening changed inputs"
        );
        for (row, args) in [
            (
                "terrain.contours.run",
                json!({"source_layer_id": generated_id, "interval_m": 20.0, "name": "C"}),
            ),
            (
                "terrain.classes.run",
                json!({"source_layer_id": generated_id, "kind": "slope", "boundaries": [0.0, 15.0, 90.0], "name": "S"}),
            ),
        ] {
            assert_eq!(
                s.invoke(InvokeRequest::new(row, args)),
                denied(row, "network"),
                "{row}"
            );
        }
        assert!(
            matches!(listener.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock),
            "no TCP connection"
        );
    }
    assert_eq!(s.revision(), revision);
    assert_eq!(s.job_list().len(), jobs, "denied before job registration");
    let LayerKind::Vector {
        source: VectorSource::Table {
            derived: Some(derived),
            ..
        },
        ..
    } = &mut s.project.layer_mut(layer).unwrap().kind
    else {
        unreachable!()
    };
    derived.input.sources[0].location = original_location;
    result(s.invoke(InvokeRequest::new("terrain.classes.run", json!({"source_layer_id": generated_id, "kind": "slope", "boundaries": [0.0, 15.0, 90.0], "name": "Local classes"}))));
}

mod preflight_stop {
    use super::*;
    use carto_terrain::{
        NativeResourceAdmission, NativeResourceGrant, NativeResourceRequest, TerrainMemoryBudget,
        TerrainReadError,
    };
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

    enum PreflightEvent {
        Entered,
        Returned(String),
    }
    #[derive(Default)]
    struct Host {
        calls: AtomicUsize,
        used: Arc<AtomicU64>,
        gate: Mutex<Option<(mpsc::Sender<PreflightEvent>, mpsc::Receiver<()>)>>,
    }
    #[derive(Debug)]
    struct Grant {
        used: Arc<AtomicU64>,
        bytes: u64,
    }
    impl NativeResourceGrant for Grant {}
    impl Drop for Grant {
        fn drop(&mut self) {
            self.used.fetch_sub(self.bytes, Ordering::AcqRel);
        }
    }
    impl NativeResourceAdmission for Host {
        fn reserve(
            &self,
            request: NativeResourceRequest,
        ) -> Result<Arc<dyn NativeResourceGrant>, TerrainReadError> {
            self.calls.fetch_add(1, Ordering::AcqRel);
            self.used.fetch_add(request.bytes, Ordering::AcqRel);
            let grant = Arc::new(Grant {
                used: self.used.clone(),
                bytes: request.bytes,
            });
            // A fixture holds the actual acquisition reservation callback. No
            // simulated parser, global hook or timing-based Stop is involved.
            let gate = self.gate.lock().unwrap().take();
            if let Some((reached, release)) = gate {
                reached.send(PreflightEvent::Entered).unwrap();
                release
                    .recv_timeout(std::time::Duration::from_secs(30))
                    .expect("release held descriptor reservation");
            }
            Ok(grant)
        }
        fn capacity_epoch(&self, _: u64) -> u64 {
            0
        }
    }
    #[derive(Default)]
    struct JobAdmissionCalls(AtomicUsize);
    impl crate::JobAdmission for JobAdmissionCalls {
        fn admit(
            &self,
            _: &JobSpec,
            _: &[JobRecord],
            _: &crate::JobAdmissionIdentity,
        ) -> crate::Admission {
            self.0.fetch_add(1, Ordering::AcqRel);
            crate::Admission::Admit
        }
    }
    fn local_vrt_session() -> (tempfile::TempDir, Session, String) {
        let dir = tempfile::tempdir().unwrap();
        let dem = dir.path().join("dem.tif");
        gradient_geotiff(&dem);
        let vrt = dir.path().join("local.vrt");
        remote_child_vrt(&vrt, dem.to_str().unwrap());
        let mut spec = crate::terrain::test_support::import_spec(&vrt);
        spec.ownership = TerrainSourceOwnership::Linked;
        let mut session = Session::new("Stopped local descriptor");
        let prepared = session
            .snapshot_terrain_import(spec, read_control())
            .unwrap()
            .prepare()
            .unwrap();
        let id = session
            .commit_terrain_import(prepared, "Relief")
            .unwrap()
            .id;
        session.take_change_events();
        (dir, session, id)
    }
    fn rows(id: &str) -> [(&'static str, Value); 4] {
        [
            (
                "terrain.contours.run",
                json!({"source_layer_id": id, "interval_m": 20.0, "name": "Contours"}),
            ),
            (
                "terrain.classes.run",
                json!({"source_layer_id": id, "kind": "slope", "boundaries": [0.0, 15.0, 90.0], "name": "Slope"}),
            ),
            ("terrain.source.verify", json!({"layer_id": id})),
            ("terrain.mask.verify", json!({"layer_id": id})),
        ]
    }
    fn private_budget(host: &Arc<Host>) -> TerrainMemoryBudget {
        let budget = TerrainMemoryBudget::new(128 << 20, u64::MAX).unwrap();
        budget.install_resources(host.clone()).unwrap();
        budget
    }
    #[test]
    fn terrain_preflight_unit_stop_during_descriptor_reservation_starts_no_later_read() {
        for index in 0..4 {
            let (_dir, mut session, id) = local_vrt_session();
            let (row, args) = rows(&id).into_iter().nth(index).unwrap();
            let host = Arc::new(Host::default());
            let budget = private_budget(&host);
            let read = budget.control();
            // A real VRT requires metadata, XML and child reservations. This
            // positive control proves that a second reservation is reachable.
            session.validate_local_terrain_input(&id, &read).unwrap();
            assert!(host.calls.load(Ordering::Acquire) >= 3);
            assert_eq!(budget.used_bytes(), 0);
            assert_eq!(host.used.load(Ordering::Acquire), 0);
            host.calls.store(0, Ordering::Release);
            let (reached, events) = mpsc::channel();
            let (release, resume) = mpsc::channel();
            *host.gate.lock().unwrap() = Some((reached.clone(), resume));
            session.terrain_source_validation_control = Some(read.clone());
            let control = session
                .begin_agent_run(&session.document_id().to_string())
                .unwrap();
            let worker_control = control.clone();
            let worker = std::thread::spawn(move || {
                // This is a private read-preflight unit, not authorized tool
                // dispatch. No domain handler, registration or publisher runs.
                // The separate public guard control below records that gap.
                session.active_agent_control = Some(worker_control);
                let args = crate::capabilities::registry::Arguments::new(
                    args.as_object().unwrap().clone(),
                    crate::capabilities::registry::Registry::PRODUCTION,
                );
                let result = super::super::remote_layer(&session, &args, &id, row);
                reached
                    .send(PreflightEvent::Returned(format!("{result:?}")))
                    .unwrap();
                (session, result, _dir)
            });
            match events.recv_timeout(std::time::Duration::from_secs(30)) {
                Ok(PreflightEvent::Entered) => {}
                Ok(PreflightEvent::Returned(result)) => {
                    let (_session, _, _directory) = worker.join().unwrap();
                    panic!(
                        "{row} private preflight returned before descriptor reservation: {result}"
                    );
                }
                Err(error) => panic!(
                    "{row} reached neither descriptor reservation nor an early outcome: {error}"
                ),
            }
            let held = budget.used_bytes();
            assert!(held > 0);
            assert_eq!(host.used.load(Ordering::Acquire), held);
            assert_eq!(host.calls.load(Ordering::Acquire), 1);
            assert!(control.stop());
            assert!(matches!(
                read.check_cancelled(),
                Err(TerrainReadError::Cancelled)
            ));
            assert_eq!(budget.used_bytes(), held, "Stop retains entered callback");
            assert_eq!(host.used.load(Ordering::Acquire), held);
            assert_eq!(host.calls.load(Ordering::Acquire), 1);
            release.send(()).unwrap();
            let (_session, result, _directory) = worker.join().unwrap();
            assert!(
                matches!(&result, Err(crate::SessionError::Cancelled)),
                "{row}: {result:?}"
            );
            assert_eq!(
                host.calls.load(Ordering::Acquire),
                1,
                "no second reservation"
            );
            assert_eq!(budget.used_bytes(), 0);
            assert_eq!(host.used.load(Ordering::Acquire), 0);
        }
    }

    #[test]
    fn terrain_preview_job_rows_refuse_before_preflight_without_admitted_scope() {
        for index in 0..4 {
            let (_directory, mut session, id) = local_vrt_session();
            let (row, args) = rows(&id).into_iter().nth(index).unwrap();
            let host = Arc::new(Host::default());
            let budget = private_budget(&host);
            session.terrain_source_validation_control = Some(budget.control());
            let jobs = session.jobs();
            let before_jobs = jobs.list();
            let admissions = Arc::new(JobAdmissionCalls::default());
            jobs.set_admission(Some(admissions.clone()));
            let before = session.project_json().unwrap();
            let undo = session.history.undo_step_id();
            let redo = session.history.redo_step_id();
            let control = session
                .begin_agent_run_scoped(
                    &session.document_id().to_string(),
                    Some(vec!["layer.tree.list".into()]),
                    false,
                )
                .unwrap();
            let outcome = session.invoke_agent_controlled(
                &control,
                InvokeRequest::new(row, args)
                    .with_idempotency_key(Some("guarded-descriptor-read".into())),
            );
            assert_eq!(
                outcome,
                Outcome::Unavailable {
                    state: "outside-interactive-preview".into(),
                    owner: None,
                    milestone: Some("M3.1 Full Agent".into()),
                },
                "{row}: full-agent job admission never expands the immutable preview scope"
            );
            assert_eq!(host.calls.load(Ordering::Acquire), 0);
            assert_eq!(budget.used_bytes(), 0);
            assert_eq!(host.used.load(Ordering::Acquire), 0);
            assert_eq!(admissions.0.load(Ordering::Acquire), 0);
            assert_eq!(jobs.list(), before_jobs);
            assert_eq!(session.project_json().unwrap(), before);
            assert_eq!(session.history.undo_step_id(), undo);
            assert_eq!(session.history.redo_step_id(), redo);
            assert!(session.take_change_events().is_empty());
        }
    }

    #[test]
    fn terrain_preflight_cancellation_is_not_source_verification_diagnostics() {
        for index in 0..4 {
            let (_dir, mut session, id) = local_vrt_session();
            let (row, args) = rows(&id).into_iter().nth(index).unwrap();
            let before = session.project_json().unwrap();
            let before_jobs = session.job_list();
            let read = read_control();
            read.cancel();
            session.terrain_source_validation_control = Some(read);
            // No active run can mask a swallowed cancellation with the later
            // registration gate: this exercises the adapter's typed result.
            let outcome = call(&mut session, row, args);
            assert!(
                matches!(outcome, Outcome::Cancelled { job_id: None }),
                "{row}: {outcome:?}"
            );
            assert_eq!(session.project_json().unwrap(), before);
            assert_eq!(session.job_list(), before_jobs);
            assert!(session.take_change_events().is_empty());
        }
        let (dir, mut session, id) = local_vrt_session();
        std::fs::remove_file(dir.path().join("local.vrt")).unwrap();
        let before = session.project_json().unwrap();
        let verification = result(call(
            &mut session,
            "terrain.source.verify",
            json!({"layer_id": id}),
        ));
        assert_eq!(verification["ready"], false);
        assert!(!verification["diagnostics"].as_array().unwrap().is_empty());
        assert_eq!(session.project_json().unwrap(), before);
        assert_eq!(
            job(&session, &verification["job_id"]).state,
            JobState::Completed
        );
        assert!(session.take_change_events().is_empty());
    }
}

#[test]
fn terrain_benchmark_bounds_and_registry_cancellation() {
    let mut s = Session::new("bounded benchmark");
    for (args, field) in [
        (json!({"width": 0}), "/width"),
        (json!({"width": 2049}), "/width"),
        (json!({"height": 18446744073709551615u64}), "/height"),
        (json!({"tile_size": 0}), "/tile_size"),
        (
            json!({"width": 2048, "height": 2048, "tile_size": 1}),
            "/tile_size",
        ),
    ] {
        assert_eq!(
            problems(&s.invoke(InvokeRequest::new("terrain.benchmark.run", args))),
            vec![(field.into(), "range".into())]
        );
    }
    assert!(s.job_list().is_empty(), "invalid work never admits a job");
    let schema = crate::capabilities::registry::argument_schema(
        crate::capabilities::find("terrain.benchmark.run").unwrap(),
    );
    for name in ["width", "height"] {
        assert_eq!(schema["properties"][name]["minimum"], 1);
        assert_eq!(schema["properties"][name]["maximum"], 2048);
    }
    assert_eq!(schema["properties"]["tile_size"]["maximum"], 1024);
    let (outcome, record) = cancelled_during_progress(
        &mut s,
        "terrain.benchmark.run",
        json!({"width": 1024, "height": 1024, "tile_size": 128, "backend": "cpu"}),
        "run",
        1,
    );
    assert!(matches!(outcome, Outcome::Cancelled { .. }), "{outcome:?}");
    assert_eq!(record.state, JobState::Cancelled);
    assert_eq!(
        record.progress.unwrap().done,
        1,
        "cancel after exactly one completed tile"
    );
    assert!(record.result.is_none(), "no partial success report");
    assert_eq!(s.revision(), 0);
    let defaults = result(s.invoke(InvokeRequest::new(
        "terrain.benchmark.run",
        json!({"backend": "cpu"}),
    )));
    assert_eq!(defaults["width"], 1024);
    assert_eq!(defaults["height"], 1024);
    assert_eq!(defaults["tiles"], 4);
    assert!(crate::terrain_execution::validate_agent_benchmark(2048, 2048, 32).is_ok());
    assert!(
        s.terrain_benchmark_job(
            (u64::MAX, 1),
            512,
            crate::terrain_execution::Backend::Cpu,
            67108864,
            JobRequest::default()
        )
        .is_err()
    );
}

/// The authorized native source workflow remains usable. The same prepared
/// HTTPS lineage is refused by local rows and by worker resolver defenses, with
/// a real controlled HTTP source recording every successful request.
#[test]
fn terrain_local_worker_authority_is_retained_and_native_explicit_verification_works() {
    use crate::derived_terrain::{ClassSettings, ClassSpec, ContourSettings, ContourSpec};
    use carto_testkit::terrain::http::{HttpResource, TerrainHttpServer};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("dem.tif");
    gradient_geotiff(&path);
    let server = TerrainHttpServer::start();
    server.set(
        "/dem.tif",
        HttpResource::new(
            std::fs::read(&path).unwrap(),
            "\"terrain-v1\"",
            "image/tiff",
        ),
    );
    let local_url = server.url("/dem.tif");
    let resolver: Arc<TerrainUrlResolver> = Arc::new(move |_| Ok(local_url.clone()));
    let mut spec = crate::terrain::test_support::import_spec(&path);
    spec.ownership = crate::TerrainSourceOwnership::Linked;
    spec.sources[0].location = TerrainLocation::Https {
        url: "https://terrain.example.invalid/dem.tif".into(),
    };
    let mut s = Session::new("remote native");
    let prepared = s
        .snapshot_terrain_import(spec, big_control())
        .unwrap()
        .with_url_resolver(resolver.clone())
        .prepare()
        .unwrap();
    let terrain = s
        .commit_terrain_import(prepared, "Remote terrain")
        .unwrap()
        .id;
    assert!(!server.requests().is_empty(), "actual fixture acquisition");
    let count = server.requests().len();
    let refused = || super::local_only_url_resolver();
    let contour_spec = ContourSpec {
        source: terrain.parse().unwrap(),
        aoi: None,
        settings: ContourSettings::default(),
        parent: None,
        replace: None,
    };
    let error = s
        .snapshot_contours(contour_spec.clone(), big_control())
        .unwrap()
        .with_url_resolver(refused())
        .prepare()
        .err()
        .expect("local contour worker refused");
    assert!(
        matches!(
            error,
            crate::SessionError::Terrain(TerrainReadError::NetworkRequired)
        ),
        "{error}"
    );
    let class_spec = ClassSpec {
        source: terrain.parse().unwrap(),
        aoi: None,
        settings: ClassSettings::slope(),
        parent: None,
        replace: None,
    };
    let error = s
        .snapshot_classes(class_spec, big_control())
        .unwrap()
        .with_url_resolver(refused())
        .prepare()
        .err()
        .expect("local class worker refused");
    assert!(
        matches!(
            error,
            crate::SessionError::Terrain(TerrainReadError::NetworkRequired)
        ),
        "{error}"
    );
    let control = big_control();
    let error = s
        .capture_terrain_render(&terrain, TerrainQuality::Final, &control)
        .unwrap()
        .with_url_resolver(refused())
        .prepare(s.db.as_ref(), &control)
        .err()
        .expect("local render capture refused");
    assert!(
        matches!(error, TerrainReadError::NetworkRequired),
        "{error}"
    );
    let error = s
        .snapshot_terrain_sources(&terrain)
        .unwrap()
        .with_url_resolver(refused())
        .verify(&big_control())
        .expect_err("local verification refused");
    assert!(
        matches!(
            error,
            crate::SessionError::Terrain(TerrainReadError::NetworkRequired)
        ),
        "{error}"
    );
    assert_eq!(
        server.requests().len(),
        count,
        "all local workers reject before HTTP"
    );
    let verification = s
        .snapshot_terrain_sources(&terrain)
        .unwrap()
        .with_url_resolver(resolver.clone())
        .verify(&big_control())
        .unwrap();
    assert!(
        s.finish_terrain_source_verification(verification)
            .unwrap()
            .ready
    );
    assert!(
        server.requests().len() > count,
        "explicit native verification reopens actual HTTP source"
    );
    let prepared = s
        .snapshot_contours(contour_spec, big_control())
        .unwrap()
        .with_url_resolver(resolver)
        .prepare()
        .unwrap();
    let generated = s
        .commit_contours(prepared, "Native remote contours")
        .unwrap()
        .id;
    let count = server.requests().len();
    let jobs = s.job_list().len();
    for (row, args) in [
        ("terrain.source.verify", json!({"layer_id": terrain})),
        ("terrain.mask.verify", json!({"layer_id": terrain})),
        (
            "terrain.contours.run",
            json!({"source_layer_id": generated, "interval_m": 20.0, "name": "C"}),
        ),
        (
            "terrain.classes.run",
            json!({"source_layer_id": generated, "kind": "slope", "boundaries": [0.0, 15.0, 90.0], "name": "S"}),
        ),
    ] {
        assert_eq!(
            s.invoke(InvokeRequest::new(row, args)),
            denied(row, "network"),
            "{row}"
        );
    }
    assert_eq!(
        server.requests().len(),
        count,
        "local rows add no HTTP request"
    );
    assert_eq!(s.job_list().len(), jobs, "local rows add no job");
}
