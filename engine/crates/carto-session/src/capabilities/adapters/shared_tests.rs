//! Conformance for the shared document/layer/view/projection adapters (#628).
use crate::capabilities::conformance::{
    self, assert_inspect_matches, assert_reads_every_argument, invoke_approved,
};
use crate::capabilities::registry::result_json;
use crate::invoke::{InvokeRequest, Outcome};
use crate::{Bbox, Session};
use serde_json::{Value, json};

fn inspect(s: &mut Session, id: &str, args: Value, direct: Value) {
    s.take_change_events();
    assert_inspect_matches(s, id, args.clone(), direct);
    assert_reads_every_argument(s, id, args);
}
fn successful(outcome: Outcome) -> Value {
    match outcome {
        Outcome::Success { result, .. } => result,
        other => panic!("{}", other.to_json()),
    }
}
fn state(s: &Session) -> Value {
    fn strip(v: &mut Value) {
        match v {
            Value::Object(o) => {
                o.remove("revision");
                for v in o.values_mut() {
                    strip(v);
                }
            }
            Value::Array(a) => {
                for v in a {
                    strip(v);
                }
            }
            _ => {}
        }
    }
    let mut v: Value = serde_json::from_str(&s.project_json().unwrap()).unwrap();
    strip(&mut v);
    v
}

#[test]
fn document_project_and_history_adapters_match_session() {
    let (mut s, _dir, id) = conformance::session_with_layer();
    let direct = serde_json::from_str(&s.project_json().unwrap()).unwrap();
    inspect(&mut s, "document.project.get", json!({}), direct);
    let direct = json!({"can_undo":s.can_undo(),"can_redo":s.can_redo(),"undo_label":s.undo_label(),"redo_label":s.redo_label()});
    inspect(&mut s, "document.history.get", json!({}), direct);
    s.rename_layer(&id, "Renamed").unwrap();
    let before = state(&s);
    let undo = s.undo().unwrap();
    let undone = state(&s);
    s.redo().unwrap();
    assert_eq!(
        successful(s.invoke(InvokeRequest::new("document.history.undo", json!({})))),
        json!(undo)
    );
    assert_eq!(state(&s), undone);
    assert_eq!(
        successful(s.invoke(InvokeRequest::new("document.history.redo", json!({})))),
        json!(undo)
    );
    assert_eq!(state(&s), before);
    assert_reads_every_argument(&mut s, "document.history.undo", json!({}));
    assert_reads_every_argument(&mut s, "document.history.redo", json!({}));
    let mut empty = Session::new("Empty");
    for id in ["document.history.undo", "document.history.redo"] {
        assert_eq!(
            empty.invoke(InvokeRequest::new(id, json!({}))),
            Outcome::Unchanged { revision: 0 }
        );
    }
}

#[test]
fn layer_adapter_edits_match_session_and_one_history_step() {
    for operation in [
        "layer.name.set",
        "layer.opacity.set",
        "layer.blend.set",
        "layer.scale_range.set",
        "layer.visibility.set",
        "layer.tree.move",
        "layer.tree.ungroup",
        "layer.tree.remove",
    ] {
        let (mut s, _dir, layer) = conformance::session_with_layer();
        let (args, direct): (Value, fn(&mut Session, &str)) = match operation {
            "layer.name.set" => (json!({"layer_id":layer,"name":" Updated "}), |s, id| {
                s.rename_layer(id, " Updated ").unwrap();
            }),
            "layer.opacity.set" => (json!({"layer_id":layer,"opacity":0.4}), |s, id| {
                s.set_layer_opacity(id, 0.4).unwrap();
            }),
            "layer.blend.set" => (json!({"layer_id":layer,"blend":"multiply"}), |s, id| {
                s.set_layer_blend(id, "multiply").unwrap();
            }),
            "layer.scale_range.set" => (
                json!({"layer_id":layer,"min_scale":100.0,"max_scale":100000.0}),
                |s, id| {
                    s.set_layer_scale_range(id, Some(100.0), Some(100000.0))
                        .unwrap();
                },
            ),
            "layer.visibility.set" => (json!({"layer_id":layer,"visible":false}), |s, id| {
                s.set_layer_visibility(id, false).unwrap();
            }),
            "layer.tree.move" => {
                s.group_layers(&[&layer], "Group").unwrap();
                (json!({"layer_id":layer,"index":0}), |s, id| {
                    s.move_layer(id, None, 0).unwrap();
                })
            }
            "layer.tree.ungroup" => {
                let group = s.group_layers(&[&layer], "Group").unwrap().id;
                // The operation targets the group, not its child.
                let before = state(&s);
                s.ungroup_layer(&group).unwrap();
                let after = state(&s);
                s.undo().unwrap();
                let args = json!({"layer_id":group});
                successful(s.invoke(InvokeRequest::new(operation, args.clone())));
                assert_eq!(state(&s), after);
                s.undo().unwrap();
                assert_eq!(state(&s), before);
                s.redo().unwrap();
                assert_eq!(state(&s), after);
                assert_reads_every_argument(&mut s, operation, args);
                continue;
            }
            "layer.tree.remove" => (json!({"layer_ids":[layer]}), |s, id| {
                s.remove_layers(&[id]).unwrap();
            }),
            _ => unreachable!(),
        };
        let before = state(&s);
        direct(&mut s, &layer);
        let after = state(&s);
        let label = s.undo_label().unwrap().to_string();
        s.undo().unwrap();
        assert_eq!(state(&s), before);
        let revision = s.revision();
        successful(invoke_approved(
            &mut s,
            InvokeRequest::new(operation, args.clone()),
        ));
        assert_eq!(s.revision(), revision + 1);
        assert_eq!(s.undo_label(), Some(label.as_str()));
        assert_eq!(state(&s), after);
        s.undo().unwrap();
        assert_eq!(state(&s), before);
        s.redo().unwrap();
        assert_eq!(state(&s), after);
        if operation != "layer.tree.move" {
            assert_reads_every_argument(&mut s, operation, args);
        }
    }
    // Nested move reads its optional parent too; index clamps at the end.
    let (mut s, _dir, id) = conformance::session_with_layer();
    let group = s.group_layers(&[&id], "Parent").unwrap().id;
    assert_reads_every_argument(
        &mut s,
        "layer.tree.move",
        json!({"layer_id":id,"parent_id":group,"index":usize::MAX}),
    );
}

#[test]
fn layer_group_adapter_matches_session_and_returns_stable_ids() {
    let (mut s, _dir, id) = conformance::session_with_layer();
    let before = state(&s);
    let direct = s.group_layers(&[&id], "Group").unwrap();
    let after = state(&s);
    s.undo().unwrap();
    let args = json!({"layer_ids":[id],"name":"Group"});
    let result = successful(s.invoke(InvokeRequest::new("layer.tree.group", args.clone())));
    let created = result["id"].as_str().unwrap();
    let expected = after.to_string().replace(&direct.id, created);
    assert_eq!(state(&s), serde_json::from_str::<Value>(&expected).unwrap());
    assert_eq!(s.list_layers()[1].parent_id.as_deref(), Some(created));
    s.undo().unwrap();
    assert_eq!(state(&s), before);
    s.redo().unwrap();
    assert_eq!(s.list_layers()[0].id, created);
    assert_reads_every_argument(&mut s, "layer.tree.group", args);
}

#[test]
fn layer_adapter_locks_missing_ids_validation_and_noops_preserve_state() {
    let (mut s, _dir, id) = conformance::session_with_layer();
    let revision = s.revision();
    assert_eq!(
        s.invoke(InvokeRequest::new(
            "layer.name.set",
            json!({"layer_id":id,"name":"square"})
        )),
        Outcome::Unchanged { revision }
    );
    let group = s.group_layers(&[&id], "Duplicate").unwrap().id;
    s.set_layer_locked(&group, true).unwrap();
    let before = state(&s);
    let revision = s.revision();
    for (op, args) in [
        ("layer.name.set", json!({"layer_id":id,"name":"Other"})),
        ("layer.opacity.set", json!({"layer_id":id,"opacity":0.5})),
        ("layer.blend.set", json!({"layer_id":id,"blend":"multiply"})),
        ("layer.scale_range.set", json!({"layer_id":id})),
        ("layer.tree.move", json!({"layer_id":id,"index":0})),
        ("layer.tree.group", json!({"layer_ids":[id],"name":"Other"})),
        ("layer.tree.ungroup", json!({"layer_id":group})),
        ("layer.tree.remove", json!({"layer_ids":[group,id,id]})),
    ] {
        assert!(
            matches!(invoke_approved(&mut s,InvokeRequest::new(op,args)),Outcome::Denied{reason_code,..} if reason_code=="prerequisite.unlocked"),
            "{op}"
        );
        assert_eq!(state(&s), before);
        assert_eq!(s.revision(), revision);
    }
    // Visibility on a locked child is intentional native/session behavior.
    successful(s.invoke(InvokeRequest::new(
        "layer.visibility.set",
        json!({"layer_id":id,"visible":false}),
    )));
    s.undo().unwrap();
    s.set_layer_locked(&group, false).unwrap();
    let before = state(&s);
    for (op, args) in [
        ("layer.opacity.set", json!({"layer_id":id,"opacity":1.1})),
        ("layer.blend.set", json!({"layer_id":id,"blend":"invented"})),
        ("layer.tree.move", json!({"layer_id":id,"index":-1})),
    ] {
        assert!(matches!(
            s.invoke(InvokeRequest::new(op, args)),
            Outcome::ValidationError { .. }
        ));
        assert_eq!(state(&s), before);
    }
    let missing = uuid::Uuid::new_v4().to_string();
    let Outcome::ValidationError { errors } = s.invoke(InvokeRequest::new(
        "layer.visibility.set",
        json!({"layer_id":missing,"visible":false}),
    )) else {
        panic!("missing target accepted")
    };
    assert_eq!(errors[0].path, "/layer_id");
    assert_eq!(errors[0].code, "missing_target");
    assert_eq!(state(&s), before);
}

#[test]
fn layer_tree_page_is_bounded_revision_aware_and_keeps_tree_positions() {
    let (mut s, _dir, id) = conformance::session_with_layer();
    s.group_layers(&[&id], "Group").unwrap();
    s.take_change_events();
    let rows = s.list_layers();
    inspect(
        &mut s,
        "layer.blend.list",
        json!({}),
        result_json(&crate::blend_modes()).unwrap(),
    );
    let expected = json!({"layers":[rows[0]],"offset":0,"limit":1,"total":2,"next_offset":1,"revision":s.revision()});
    inspect(
        &mut s,
        "layer.tree.query",
        json!({"offset":0,"limit":1}),
        expected,
    );
    let expected = json!({"layers":[rows[1]],"offset":1,"limit":1,"total":2,"next_offset":null,"revision":s.revision()});
    inspect(
        &mut s,
        "layer.tree.query",
        json!({"offset":1,"limit":1}),
        expected,
    );
    let result = successful(s.invoke(InvokeRequest::new(
        "layer.tree.query",
        json!({"offset":usize::MAX}),
    )));
    assert_eq!(result["layers"], json!([]));
    assert_eq!(result["next_offset"], Value::Null);
    for limit in [0, 501] {
        assert!(matches!(
            s.invoke(InvokeRequest::new(
                "layer.tree.query",
                json!({"limit":limit})
            )),
            Outcome::ValidationError { .. }
        ));
    }
    let mut request = InvokeRequest::new("layer.tree.query", json!({}));
    request.expected_revision = Some(0);
    assert!(matches!(s.invoke(request), Outcome::StaleRevision { .. }));
}

#[test]
fn view_and_projection_inspections_match_session_without_mutation() {
    use base64::Engine as _;
    let (mut s, _dir, id) = conformance::session_with_layer();
    s.set_layer_scale_range(&id, Some(1.0), Some(2.0)).unwrap();
    let extent = Bbox::new(-1.0, -2.0, 3.0, 4.0);
    let calls = [
        (
            "view.extent.get",
            json!({}),
            result_json(&s.view_extent()).unwrap(),
        ),
        (
            "view.data_extent.get",
            json!({}),
            result_json(&s.data_extent().unwrap()).unwrap(),
        ),
        (
            "view.feature_extent.get",
            json!({"layer_id":id,"feature_ids":[0]}),
            result_json(&s.features_extent(&id, &[0]).unwrap()).unwrap(),
        ),
        (
            "view.scale.get",
            json!({"width":800,"height":600}),
            json!(s.view_scale_denominator(800, 600)),
        ),
        (
            "view.scale_hidden.list",
            json!({"width":800,"height":600}),
            result_json(&s.layers_hidden_by_scale(800, 600)).unwrap(),
        ),
        (
            "view.fitted_extent.get",
            json!({"extent":extent,"width":800.0,"height":600.0}),
            result_json(&crate::fit_extent(extent, 800.0, 600.0)).unwrap(),
        ),
        (
            "view.lonlat_extent.get",
            json!({"bounds":{"west":-110.8,"south":43.45,"east":-110.72,"north":43.51}}),
            result_json(
                &s.map_extent_of_lonlat(carto_catalog::GeographicBounds {
                    west: -110.8,
                    south: 43.45,
                    east: -110.72,
                    north: 43.51,
                })
                .unwrap(),
            )
            .unwrap(),
        ),
        ("projection.crs.get", json!({}), json!(s.crs())),
        (
            "projection.crs.query",
            json!({"query":"EPSG:2056","limit":2}),
            result_json(&crate::search_crs("EPSG:2056", 2)).unwrap(),
        ),
        (
            "projection.suggestion.list",
            json!({}),
            result_json(&s.suggest_crs().unwrap()).unwrap(),
        ),
        (
            "projection.crs.preview",
            json!({"crs":"EPSG:4326","width":16,"height":8}),
            json!(
                base64::engine::general_purpose::STANDARD
                    .encode(s.preview_in_crs("EPSG:4326", 16, 8).unwrap())
            ),
        ),
    ];
    let before = state(&s);
    let undo = s.undo_label().unwrap().to_string();
    for (op, args, direct) in calls {
        inspect(&mut s, op, args, direct);
        assert_eq!(state(&s), before);
        assert_eq!(s.undo_label(), Some(undo.as_str()));
    }
    let no_features = result_json(&s.features_extent(&id, &[]).unwrap()).unwrap();
    assert_eq!(no_features, Value::Null);
    inspect(
        &mut s,
        "view.feature_extent.get",
        json!({"layer_id":id,"feature_ids":[]}),
        no_features,
    );
}

/// #56: a place's lon/lat bounds framed in the map CRS; null beyond a
/// Web Mercator map's poles; an inverted rectangle is refused.
#[test]
fn lonlat_extent_is_the_map_envelope_or_null() {
    let (mut s, _dir, _id) = conformance::session_with_layer();
    s.set_crs("EPSG:3857").unwrap();
    let revision = s.revision();
    let reply = |s: &mut Session, bounds: Value| {
        s.invoke(InvokeRequest::new(
            "view.lonlat_extent.get",
            json!({ "bounds": bounds }),
        ))
    };
    let Outcome::Success { result, .. } = reply(
        &mut s,
        json!({"west":-110.8,"south":43.45,"east":-110.72,"north":43.51}),
    ) else {
        panic!("a place in Mercator frames")
    };
    let extent: Bbox = serde_json::from_value(result).unwrap();
    assert!(
        extent.min_x < -12_334_000.0 && extent.max_x > -12_325_290.0,
        "{extent:?}"
    );
    let Outcome::Success { result, .. } = reply(
        &mut s,
        json!({"west":-10.0,"south":80.0,"east":10.0,"north":90.0}),
    ) else {
        panic!("a polar place is a null extent")
    };
    assert_eq!(result, Value::Null);
    assert!(matches!(
        reply(
            &mut s,
            json!({"west":10.0,"south":0.0,"east":-10.0,"north":1.0})
        ),
        Outcome::ValidationError { .. }
    ));
    assert_eq!(s.revision(), revision);
}

#[test]
fn view_and_projection_actions_match_session_and_undo_exactly() {
    for operation in [
        "view.extent.set",
        "view.extent.set_to_data",
        "view.extent.set_to_features",
        "projection.crs.set",
    ] {
        let (mut s, _dir, id) = conformance::session_with_layer();
        let extent = Bbox::new(-1.0, -2.0, 3.0, 4.0);
        s.set_view_extent(extent).unwrap();
        let args = match operation {
            "view.extent.set" => json!({"extent":Bbox::new(0.0,0.0,8.0,5.0)}),
            "view.extent.set_to_data" => json!({}),
            "view.extent.set_to_features" => json!({"layer_id":id,"feature_ids":[0]}),
            "projection.crs.set" => json!({"crs":"EPSG:4326"}),
            _ => unreachable!(),
        };
        let before = state(&s);
        match operation {
            "view.extent.set" => {
                s.set_view_extent(Bbox::new(0.0, 0.0, 8.0, 5.0)).unwrap();
            }
            "view.extent.set_to_data" => {
                assert!(s.zoom_to_all().unwrap());
            }
            "view.extent.set_to_features" => {
                assert!(s.zoom_to_features(&id, &[0]).unwrap());
            }
            "projection.crs.set" => {
                assert!(s.set_crs("EPSG:4326").unwrap());
            }
            _ => unreachable!(),
        }
        let after = state(&s);
        let label = s.undo_label().unwrap().to_string();
        s.undo().unwrap();
        assert_eq!(state(&s), before);
        let revision = s.revision();
        successful(s.invoke(InvokeRequest::new(operation, args.clone())));
        assert_eq!(s.revision(), revision + 1);
        assert_eq!(state(&s), after);
        assert_eq!(s.undo_label(), Some(label.as_str()));
        s.undo().unwrap();
        assert_eq!(state(&s), before);
        s.redo().unwrap();
        assert_eq!(state(&s), after);
        assert_reads_every_argument(&mut s, operation, args);
    }
    let mut empty = Session::new("No data");
    assert_eq!(
        empty.invoke(InvokeRequest::new("view.extent.set_to_data", json!({}))),
        Outcome::Unchanged { revision: 0 }
    );
    assert_eq!(
        empty.invoke(InvokeRequest::new(
            "projection.crs.set",
            json!({"crs":"epsg:3857"})
        )),
        Outcome::Unchanged { revision: 0 }
    );
}

#[test]
fn view_projection_bounds_and_stale_requests_preserve_state() {
    let (mut s, _dir, id) = conformance::session_with_layer();
    let before = state(&s);
    let revision = s.revision();
    for (operation, args, path) in [
        (
            "projection.crs.query",
            json!({"query":"world","limit":101}),
            "/limit",
        ),
        (
            "projection.crs.preview",
            json!({"crs":"EPSG:4326","width":1025,"height":8}),
            "/width",
        ),
        (
            "projection.crs.preview",
            json!({"crs":"EPSG:4326","width":8,"height":0}),
            "/height",
        ),
        ("view.scale.get", json!({"width":0,"height":8}), "/width"),
        (
            "view.scale_hidden.list",
            json!({"width":8,"height":-1}),
            "/height",
        ),
        (
            "view.fitted_extent.get",
            json!({"extent":s.view_extent(),"width":0,"height":8}),
            "/width",
        ),
        (
            "view.extent.set",
            json!({"extent":{"min_x":1,"min_y":0,"max_x":0,"max_y":1}}),
            "/extent",
        ),
        (
            "view.extent.set",
            json!({"extent":{"min_x":-1e308,"min_y":0,"max_x":1e308,"max_y":1}}),
            "/extent",
        ),
        (
            "view.fitted_extent.get",
            json!({"extent":s.view_extent(),"width":1e-308,"height":100000}),
            "/width",
        ),
    ] {
        let Outcome::ValidationError { errors } = s.invoke(InvokeRequest::new(operation, args))
        else {
            panic!("{operation} accepted invalid argument")
        };
        assert_eq!(errors[0].path, path);
        assert_eq!(state(&s), before);
        assert_eq!(s.revision(), revision);
    }
    let mut request = InvokeRequest::new("projection.crs.set", json!({"crs":"EPSG:4326"}));
    request.expected_revision = Some(0);
    assert!(matches!(s.invoke(request), Outcome::StaleRevision { .. }));
    assert_eq!(state(&s), before);
    assert_eq!(
        s.invoke(InvokeRequest::new(
            "view.extent.set_to_features",
            json!({"layer_id":id,"feature_ids":[]})
        )),
        Outcome::Unchanged { revision }
    );
    assert!(matches!(
        s.invoke(InvokeRequest::new(
            "projection.crs.set",
            json!({"crs":"not-a-projection"})
        )),
        Outcome::Failed { .. }
    ));
    assert_eq!(state(&s), before);
}

#[test]
fn host_directory_adapters_are_policy_gated_local_and_not_undo_steps() {
    let (mut s, dir, _id) = conformance::session_with_layer();
    let before = state(&s);
    let revision = s.revision();
    let label = s.undo_label().unwrap().to_string();
    for operation in [
        "host.settings.set_tile_cache_directory",
        "host.settings.set_job_journal_directory",
    ] {
        let path = dir.path().join(if operation.contains("tile") {
            "tiles"
        } else {
            "jobs"
        });
        let args = json!({"path":path});
        let request = InvokeRequest::new(operation, args.clone());
        assert!(matches!(
            s.invoke(request.clone()),
            Outcome::NeedsApproval { .. }
        ));
        let result = successful(invoke_approved(&mut s, request));
        assert_eq!(result["path"], json!(path));
        if operation.contains("tile") {
            assert_eq!(s.tile_cache_directory.as_ref(), Some(&path));
        } else {
            assert_eq!(s.job_journal_root.as_ref(), Some(&path));
        }
        assert_eq!(state(&s), before);
        assert_eq!(s.revision(), revision);
        assert_eq!(s.undo_label(), Some(label.as_str()));
        assert_reads_every_argument(&mut s, operation, args);
        successful(invoke_approved(
            &mut s,
            InvokeRequest::new(operation, json!({})),
        ));
        if operation.contains("tile") {
            assert!(s.tile_cache_directory.is_none());
        } else {
            assert!(s.job_journal_root.is_none());
        }
        for path in [
            "relative/cache",
            "https://example.com/cache",
            "/vsicurl/https://example.com/cache",
        ] {
            let Outcome::ValidationError { errors } =
                invoke_approved(&mut s, InvokeRequest::new(operation, json!({"path":path})))
            else {
                panic!("remote/relative path accepted")
            };
            assert_eq!(errors[0].path, "/path");
            assert_eq!(state(&s), before);
            assert_eq!(s.revision(), revision);
        }
    }
}
