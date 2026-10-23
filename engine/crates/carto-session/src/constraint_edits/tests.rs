use super::*;
use crate::capabilities::conformance::session_with_layer;
use crate::{
    ChangeSetSpec, ChangeStep, ConstraintPatch, InvokeRequest, Lifetime, LifetimeKind, Outcome,
};
use serde_json::{Value, json};

fn region(a: f64, b: f64) -> Bbox {
    Bbox::new(a, a, b, b)
}
fn record(s: &Session, layer: &str, kind: &str, bounds: Option<Bbox>) -> ConstraintRecord {
    serde_json::from_value(
        json!({"id":"", "kind":kind, "text":"Explicit test constraint",
        "scope":{"document_id":s.document_id().to_string(), "layer_ids":[layer], "region":bounds},
        "provenance":{"source":"user_explicit", "event_id":1},
        "lifetime":{"kind":"until_revoked"}, "active":true}),
    )
    .unwrap()
}
fn placed(p: [f64; 2]) -> LabelOverride {
    LabelOverride {
        position: Some(p),
        ..Default::default()
    }
}
fn run(s: &mut Session, op: &str, args: Value) -> Outcome {
    s.invoke(InvokeRequest::new(op, args))
}
fn denied(value: Outcome, op: &str) {
    let Outcome::Denied {
        reason_code,
        scope,
        diagnostic: Some(diagnostic),
    } = value
    else {
        panic!("{value:?}");
    };
    assert_eq!(reason_code, "policy.constraint");
    assert_eq!(scope, op);
    assert!(diagnostic.contains("agent.constraint.list") && diagnostic.len() <= 3072);
}
fn begin(
    s: &mut Session,
    key: &str,
    op: &str,
    args: Value,
) -> Result<crate::ChangeSetRecord, crate::ChangeSetError> {
    s.begin_change_set(ChangeSetSpec {
        operation_id: key.into(),
        label: "Constrained edits".into(),
        expected_revision: Some(s.revision()),
        reads: vec![],
        steps: vec![ChangeStep {
            operation: op.into(),
            arguments: args,
        }],
    })
}

#[test]
fn constraint_label_rows_share_live_preservation_and_native_manual_undo_remains_available() {
    for (op, args) in [
        (
            "label.override.set",
            json!({"feature_id":0,"override":{"text":"Changed"}}),
        ),
        ("label.override.remove", json!({"feature_id":0})),
        ("label.layer_overrides.remove", json!({})),
    ] {
        let (mut s, _dir, id) = session_with_layer();
        s.set_label_override(&id, 0, placed([0.5, 0.5])).unwrap();
        let c = s
            .add_constraint(record(&s, &id, "preserve_manual_labels", None))
            .unwrap();
        let mut args = args;
        args["layer_id"] = json!(id);
        let before = s.project_json().unwrap();
        let revision = s.revision();
        s.take_change_events();
        denied(run(&mut s, op, args.clone()), op);
        assert!(matches!(
            begin(&mut s, "refused", op, args.clone()),
            Err(crate::ChangeSetError::Session(SessionError::Constraint(_)))
        ));
        assert_eq!(s.project_json().unwrap(), before);
        assert_eq!(s.revision(), revision);
        assert!(s.take_change_events().is_empty());
        // Exact no-op bypasses neither a source read nor a new effect.
        assert!(matches!(
            run(
                &mut s,
                "label.override.set",
                json!({"layer_id":id,"feature_id":0,"override":{"position":[0.5,0.5]}})
            ),
            Outcome::Unchanged { .. }
        ));
        assert!(s.set_label_override(&id, 0, placed([0.75, 0.75])).unwrap());
        s.undo().unwrap();
        assert_eq!(
            s.label_overrides(&id).unwrap()[0].1.position,
            Some([0.5, 0.5])
        );
        assert_eq!(s.constraints()[0], c);
        s.remove_constraint(&c.id).unwrap();
        assert!(run(&mut s, op, args).is_ok());
    }
}

#[test]
fn constraint_commit_and_selective_revert_revalidate_without_a_constraint_revision_bump() {
    let (mut s, _dir, id) = session_with_layer();
    s.set_label_override(&id, 0, placed([0.2, 0.2])).unwrap();
    let args = json!({"layer_id":id,"feature_id":0,"override":{"position":[0.4,0.4]}});
    let prepared = begin(&mut s, "waiting", "label.override.set", args.clone()).unwrap();
    let revision = s.revision();
    let c = s
        .add_constraint(record(&s, &id, "preserve_manual_labels", None))
        .unwrap();
    assert_eq!(s.revision(), revision);
    assert_eq!(
        begin(&mut s, "waiting", "label.override.set", args).unwrap(),
        prepared,
        "exact prepare replay is factual; commit still revalidates"
    );
    let before = s.project_json().unwrap();
    denied(
        run(
            &mut s,
            "agent.changeset.commit",
            json!({"operation_id":"waiting"}),
        ),
        "agent.changeset.commit",
    );
    assert_eq!(s.project_json().unwrap(), before);
    assert!(matches!(
        s.commit_change_set("waiting"),
        Err(SessionError::Constraint(_))
    ));
    s.remove_constraint(&c.id).unwrap();
    assert!(matches!(
        s.commit_change_set("waiting").unwrap(),
        crate::ChangeSetOutcome::Committed(_)
    ));
    let c = s
        .add_constraint(record(&s, &id, "preserve_manual_labels", None))
        .unwrap();
    assert!(matches!(
        s.revert_change_set("waiting"),
        Err(SessionError::Constraint(_))
    ));
    denied(
        run(
            &mut s,
            "agent.changeset.revert",
            json!({"operation_id":"waiting"}),
        ),
        "agent.changeset.revert",
    );
    s.remove_constraint(&c.id).unwrap();
    assert!(matches!(
        s.revert_change_set("waiting").unwrap(),
        crate::ChangeSetOutcome::Committed(_)
    ));
    assert_eq!(
        s.label_overrides(&id).unwrap()[0].1.position,
        Some([0.2, 0.2])
    );
}

#[test]
fn constraint_regions_require_whole_features_and_both_positions_without_clipping_inspection() {
    let (mut s, _dir, id) = session_with_layer();
    s.set_crs("EPSG:4326").unwrap();
    s.set_label_override(&id, 0, placed([0.5, 0.5])).unwrap();
    let c = s
        .add_constraint(record(&s, &id, "restrict_region", Some(region(0., 0.75))))
        .unwrap();
    // Anchor is inside, but the square extends beyond the region.
    denied(
        run(
            &mut s,
            "label.override.set",
            json!({"layer_id":id,"feature_id":0,"override":{"position":[0.6,0.6]}}),
        ),
        "label.override.set",
    );
    let query = json!({"layer_ids":[id],"rect":region(0.8,1.1)});
    let Outcome::Success { result: with, .. } = run(&mut s, "view.feature.query", query.clone())
    else {
        panic!("read remains available");
    };
    assert_eq!(with["features"].as_array().unwrap().len(), 1);
    s.remove_constraint(&c.id).unwrap();
    let Outcome::Success {
        result: without, ..
    } = run(&mut s, "view.feature.query", query)
    else {
        panic!()
    };
    assert_eq!(with, without);
    let c = s
        .add_constraint(record(&s, &id, "restrict_region", Some(region(-1., 2.))))
        .unwrap();
    assert!(
        run(
            &mut s,
            "label.override.set",
            json!({"layer_id":id,"feature_id":0,"override":{"position":[1.5,1.5]}})
        )
        .is_ok()
    );
    denied(
        run(
            &mut s,
            "label.override.set",
            json!({"layer_id":id,"feature_id":0,"override":{"position":[3.,3.]}}),
        ),
        "label.override.set",
    );
    s.set_label_override(&id, 0, placed([3., 3.])).unwrap();
    denied(
        run(
            &mut s,
            "label.override.set",
            json!({"layer_id":id,"feature_id":0,"override":{"position":[0.5,0.5]}}),
        ),
        "label.override.set",
    );
    denied(
        run(
            &mut s,
            "label.override.set",
            json!({"layer_id":id,"feature_id":999,"override":{"text":"Unknown"}}),
        ),
        "label.override.set",
    );
    s.remove_constraint(&c.id).unwrap();
}

#[test]
fn constraint_regional_preservation_checks_geometry_old_and_proposed_positions_and_bulk_is_atomic()
{
    let (mut s, _dir, id) = session_with_layer();
    s.set_crs("EPSG:4326").unwrap();
    s.set_label_override(&id, 0, placed([4., 4.])).unwrap();
    let c = s
        .add_constraint(record(
            &s,
            &id,
            "preserve_manual_labels",
            Some(region(-1., 2.)),
        ))
        .unwrap();
    denied(
        run(
            &mut s,
            "label.override.remove",
            json!({"layer_id":id,"feature_id":0}),
        ),
        "label.override.remove",
    );
    s.remove_constraint(&c.id).unwrap();
    let c = s
        .add_constraint(record(
            &s,
            &id,
            "preserve_manual_labels",
            Some(region(3., 5.)),
        ))
        .unwrap();
    denied(
        run(
            &mut s,
            "label.override.remove",
            json!({"layer_id":id,"feature_id":0}),
        ),
        "label.override.remove",
    );
    s.set_label_override(&id, 0, placed([1.5, 1.5])).unwrap();
    denied(
        run(
            &mut s,
            "label.override.set",
            json!({"layer_id":id,"feature_id":0,"override":{"position":[4.,4.]}}),
        ),
        "label.override.set",
    );
    assert!(
        run(
            &mut s,
            "label.override.set",
            json!({"layer_id":id,"feature_id":0,"override":{"position":[2.,2.]}})
        )
        .is_ok()
    );
    s.set_label_override(&id, 999, placed([4., 4.])).unwrap();
    let before = s.label_overrides(&id).unwrap();
    denied(
        run(
            &mut s,
            "label.layer_overrides.remove",
            json!({"layer_id":id}),
        ),
        "label.layer_overrides.remove",
    );
    assert_eq!(s.label_overrides(&id).unwrap(), before);
    s.remove_constraint(&c.id).unwrap();
}

#[test]
fn constraint_expiry_other_layers_stale_ids_and_group_descendants_do_not_broaden_authority() {
    let (mut s, dir, id) = session_with_layer();
    let other = s
        .import_vector(&dir.path().join("square.geojson"), None)
        .unwrap()
        .id;
    s.set_label_override(&id, 0, placed([0.5, 0.5])).unwrap();
    s.set_label_override(&other, 0, placed([0.5, 0.5])).unwrap();
    let c = s
        .add_constraint(record(&s, &id, "preserve_manual_labels", None))
        .unwrap();
    assert!(
        run(
            &mut s,
            "label.override.remove",
            json!({"layer_id":other,"feature_id":0})
        )
        .is_ok()
    );
    s.remove_layer(&id).unwrap();
    s.take_change_events();
    assert!(
        s.constraints()[0].scope.layer_ids.is_empty()
            && !s.constraints()[0].scope.stale_layer_ids.is_empty()
    );
    assert!(
        run(
            &mut s,
            "label.override.set",
            json!({"layer_id":other,"feature_id":0,"override":{"text":"Allowed"}})
        )
        .is_ok()
    );
    s.undo().unwrap(); // undo other edit
    s.undo().unwrap(); // restore exact removed ID and its protection
    denied(
        run(
            &mut s,
            "label.override.remove",
            json!({"layer_id":id,"feature_id":0}),
        ),
        "label.override.remove",
    );
    s.set_constraint(
        &c.id,
        ConstraintPatch {
            lifetime: Some(Lifetime {
                kind: LifetimeKind::UntilRevoked,
                expires_at_revision: Some(s.revision().saturating_sub(1)),
            }),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(
        run(
            &mut s,
            "label.override.remove",
            json!({"layer_id":id,"feature_id":0})
        )
        .is_ok()
    );
    s.remove_constraint(&c.id).unwrap();
    s.set_label_override(&id, 0, placed([0.5, 0.5])).unwrap();
    let group = s
        .group_layers(&[id.as_str()], "Protected descendants")
        .unwrap()
        .id;
    let c = s
        .add_constraint(record(&s, &group, "preserve_manual_labels", None))
        .unwrap();
    denied(
        run(
            &mut s,
            "label.override.remove",
            json!({"layer_id":id,"feature_id":0}),
        ),
        "label.override.remove",
    );
    s.remove_layer(&group).unwrap();
    s.take_change_events();
    assert!(s.constraints()[0].scope.stale_layer_ids.contains(&group));
    assert!(
        run(
            &mut s,
            "label.override.set",
            json!({"layer_id":other,"feature_id":0,"override":{"text":"Outside deleted group"}})
        )
        .is_ok()
    );
    s.undo().unwrap();
    s.undo().unwrap();
    denied(
        run(
            &mut s,
            "label.override.remove",
            json!({"layer_id":id,"feature_id":0}),
        ),
        "label.override.remove",
    );
    s.set_constraint(
        &c.id,
        ConstraintPatch {
            active: Some(false),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(
        run(
            &mut s,
            "label.override.remove",
            json!({"layer_id":id,"feature_id":0})
        )
        .is_ok()
    );
}

#[test]
fn constraint_style_is_layer_wide_and_preservation_keeps_override_storage_separate() {
    let (mut s, _dir, id) = session_with_layer();
    s.set_label_override(&id, 0, placed([0.5, 0.5])).unwrap();
    let c = s
        .add_constraint(record(&s, &id, "preserve_manual_labels", None))
        .unwrap();
    let mut style: Value = serde_json::from_str(&s.style_json(&id).unwrap()).unwrap();
    style["rules"][0]["name"] = json!("Explicit changed rule");
    assert!(
        run(
            &mut s,
            "layer.style.set",
            json!({"layer_id":id,"style":style})
        )
        .is_ok()
    );
    assert_eq!(
        s.label_overrides(&id).unwrap()[0].1.position,
        Some([0.5, 0.5])
    );
    s.remove_constraint(&c.id).unwrap();
    s.set_crs("EPSG:4326").unwrap();
    s.add_constraint(record(&s, &id, "restrict_region", Some(region(-1., 2.))))
        .unwrap();
    style["rules"][0]["name"] = json!("Another changed rule");
    let before = s.project_json().unwrap();
    let revision = s.revision();
    for (op, args) in [
        ("layer.style.set", json!({"layer_id":id,"style":style})),
        (
            "layer.style.set_patch",
            json!({"layer_id":id,"patch":[{"op":"replace","path":"/rules/0/name","value":"Patch change"}]}),
        ),
        (
            "style.simple.set",
            json!({"layer_id":id,"fill":"#123456","stroke":"#654321","width":2.0}),
        ),
    ] {
        denied(run(&mut s, op, args.clone()), op);
        assert!(matches!(
            begin(&mut s, op, op, args),
            Err(crate::ChangeSetError::Session(SessionError::Constraint(_)))
        ));
    }
    assert_eq!(s.project_json().unwrap(), before);
    assert_eq!(s.revision(), revision);
    let presets = s.list_style_presets();
    assert!(presets.iter().any(|preset| matches!(run(&mut s,"style.preset.apply",json!({"layer_id":id,"preset_id":preset.id})),Outcome::Denied{reason_code,..} if reason_code=="policy.constraint")));
    // A human may still change the same style directly, with ordinary Undo.
    assert!(s.set_style_json(&id, &style.to_string()).unwrap());
    s.undo().unwrap();
    let mut after: Value = serde_json::from_str(&s.project_json().unwrap()).unwrap();
    let expected: Value = serde_json::from_str(&before).unwrap();
    after["revision"] = expected["revision"].clone();
    assert_eq!(after, expected);
}

#[test]
fn constraint_document_scope_and_exact_scoped_permission_never_override_domain_constraints() {
    let (mut s, _dir, id) = session_with_layer();
    s.set_label_override(&id, 0, placed([0.5, 0.5])).unwrap();
    let mut c = record(&s, &id, "preserve_manual_labels", None);
    c.scope.layer_ids.clear();
    s.add_constraint(c).unwrap();
    s.grant_scope(crate::policy::ScopeGrant {
        operations: vec!["label.override.remove".into()],
        targets: vec![id.clone(), "0".into()],
        effects: vec![crate::capabilities::Effect::ReversibleEdit],
        max_bytes: None,
        revision: s.revision(),
    });
    denied(
        run(
            &mut s,
            "label.override.remove",
            json!({"layer_id":id,"feature_id":0}),
        ),
        "label.override.remove",
    );
    // New absent overrides remain allowed under global preservation alone.
    assert!(
        run(
            &mut s,
            "label.override.set",
            json!({"layer_id":id,"feature_id":1,"override":{"text":"New"}})
        )
        .is_ok()
    );
}

#[test]
fn constraint_region_crs_is_host_captured_and_unrelated_updates_do_not_rebind_history() {
    let (mut s, _dir, id) = session_with_layer();
    s.set_crs("EPSG:4326").unwrap();
    let mut requested = record(&s, &id, "restrict_region", Some(region(-1., 2.)));
    requested.region_crs = Some("model-selected".into());
    let c = s.add_constraint(requested).unwrap();
    assert_eq!(c.region_crs.as_deref(), Some("EPSG:4326"));
    s.set_crs("EPSG:3857").unwrap();
    s.set_constraint(
        &c.id,
        ConstraintPatch {
            text: Some("Updated wording".into()),
            ..Default::default()
        },
    )
    .unwrap();
    denied(
        run(
            &mut s,
            "label.override.set",
            json!({"layer_id":id,"feature_id":0,"override":{"text":"Changed"}}),
        ),
        "label.override.set",
    );
    let mut old = s.constraints()[0].clone();
    old.region_crs = None;
    s.replace_constraints(vec![old.clone()]);
    assert!(s.constraints()[0].region_crs.is_none());
    s.set_constraint(
        &old.id,
        ConstraintPatch {
            active: Some(true),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(s.constraints()[0].region_crs.is_none());
    let mut scope = old.scope;
    scope.region = Some(region(-1., 200_000.));
    s.set_constraint(
        &old.id,
        ConstraintPatch {
            scope: Some(scope),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(s.constraints()[0].region_crs.as_deref(), Some("EPSG:3857"));
    assert!(
        run(
            &mut s,
            "label.override.set",
            json!({"layer_id":id,"feature_id":0,"override":{"text":"Changed"}})
        )
        .is_ok()
    );
}

#[test]
fn constraint_unverifiable_linked_geometry_refuses_without_a_network_attempt() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let (mut s, _dir, id) = session_with_layer();
    let layer = s.project.layer_mut(id.parse().unwrap()).unwrap();
    let carto_core::LayerKind::Vector { source, .. } = &mut layer.kind else {
        panic!()
    };
    *source = carto_core::VectorSource::File {
        path: format!("http://{}/features.geojson", listener.local_addr().unwrap()).into(),
        layer: None,
        crs: None,
    };
    s.add_constraint(record(&s, &id, "restrict_region", Some(region(-1., 2.))))
        .unwrap();
    denied(
        run(
            &mut s,
            "label.override.set",
            json!({"layer_id":id,"feature_id":0,"override":{"text":"Unknown source"}}),
        ),
        "label.override.set",
    );
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn constraint_invoke_and_changesets_refuse_external_table_sources() {
    for kind in ["restrict_region", "preserve_manual_labels"] {
        for source_kind in ["local_parquet", "remote_parquet", "external_view"] {
            let (mut s, dir, id) = session_with_layer();
            s.set_crs("EPSG:4326").unwrap();
            s.set_label_override(&id, 0, placed([0.5, 0.5])).unwrap();
            let path = dir.path().join("external.parquet");
            let literal = format!("'{}'", path.to_string_lossy().replace('\'', "''"));
            let (table, geometry, _) = s.layer_table(&id).unwrap();
            s.db.as_ref()
                .unwrap()
                .execute_batch(&format!(
                    "COPY (SELECT rowid,{} AS geom FROM {}) TO {literal} (FORMAT PARQUET); \
                 CREATE VIEW external_geometry AS SELECT * FROM read_parquet({literal})",
                    carto_data::quote_ident(geometry),
                    carto_data::quote_ident(table),
                ))
                .unwrap();
            let bytes = std::fs::read(&path).unwrap();
            let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let untrusted = match source_kind {
                "local_parquet" => path.to_string_lossy().into_owned(),
                "remote_parquet" => {
                    format!("http://{}/external.parquet", listener.local_addr().unwrap())
                }
                _ => "external_geometry".into(),
            };
            let layer = s.project.layer_mut(id.parse().unwrap()).unwrap();
            let carto_core::LayerKind::Vector {
                source: carto_core::VectorSource::Table { table, .. },
                ..
            } = &mut layer.kind
            else {
                panic!()
            };
            *table = untrusted;
            s.add_constraint(record(&s, &id, kind, Some(region(-1., 2.))))
                .unwrap();
            let before = s.project_json().unwrap();
            let revision = s.revision();
            let overrides = s.label_overrides(&id).unwrap();
            let undo = s.undo_label().map(str::to_owned);
            let redo = s.redo_label().map(str::to_owned);
            let changesets = s.change_sets();
            s.take_change_events();
            let args = json!({"layer_id":id,"feature_id":0,"override":{"position":[0.6,0.6]}});
            denied(
                run(&mut s, "label.override.set", args.clone()),
                "label.override.set",
            );
            denied(
                run(
                    &mut s,
                    "agent.changeset.begin",
                    json!({
                        "operation_id":"untrusted-source", "label":"Refuse before source acquisition",
                        "expected_revision":revision, "reads":[],
                        "steps":[{"operation":"label.override.set","arguments":args}],
                    }),
                ),
                "agent.changeset.begin",
            );
            assert_eq!(s.project_json().unwrap(), before, "{kind}/{source_kind}");
            assert_eq!(s.revision(), revision);
            assert_eq!(s.label_overrides(&id).unwrap(), overrides);
            assert_eq!(s.undo_label(), undo.as_deref());
            assert_eq!(s.redo_label(), redo.as_deref());
            assert_eq!(s.change_sets(), changesets);
            assert!(s.take_change_events().is_empty());
            assert_eq!(std::fs::read(&path).unwrap(), bytes);
            assert_eq!(
                std::fs::metadata(&path).unwrap().modified().unwrap(),
                modified
            );
            assert_eq!(
                listener.accept().unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock
            );
        }
    }
}

#[test]
fn constraint_raster_region_refuses_before_remote_metadata_acquisition() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let mut s = Session::new("No acquisition for a refused regional style");
    let layer = carto_core::Layer::new(
        "Remote raster",
        carto_core::LayerKind::Raster {
            source: carto_core::RasterSource::File {
                path: format!("http://{}/dem.tif", listener.local_addr().unwrap()).into(),
                managed: None,
            },
            style: crate::RasterStyle::default(),
        },
    );
    let id = layer.id.to_string();
    s.project.layers.push(layer);
    s.add_constraint(record(&s, &id, "restrict_region", Some(region(-1., 2.))))
        .unwrap();
    let args = json!({"layer_id":id,"style":{"bands":{"type":"single_band","band":1,"ramp":"hypsometric","min":0,"max":400}}});
    let before = s.project_json().unwrap();
    denied(
        run(&mut s, "style.raster.set", args.clone()),
        "style.raster.set",
    );
    assert!(matches!(
        begin(&mut s, "remote-raster", "style.raster.set", args),
        Err(crate::ChangeSetError::Session(SessionError::Constraint(_)))
    ));
    assert_eq!(s.project_json().unwrap(), before);
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn constraint_projection_domain_crossing_never_uses_the_visible_remainder_as_whole_feature_proof() {
    for kind in ["restrict_region", "preserve_manual_labels"] {
        let (mut s, _dir, id) = session_with_layer();
        s.set_crs("EPSG:3857").unwrap();
        let (table, geometry, crs) = s.layer_table(&id).unwrap();
        s.db.as_ref()
            .unwrap()
            .execute_batch(&format!(
                "UPDATE {} SET {} = ST_GeomFromText('MULTIPOINT ((0 80),(0 89))')",
                carto_data::quote_ident(table),
                carto_data::quote_ident(geometry)
            ))
            .unwrap();
        // The imported geometry has an R-tree index. DuckDB may implement its
        // UPDATE as delete+insert, so the implicit rowid need not remain zero.
        let db = s.db.as_ref().unwrap();
        let mut statement = db
            .conn()
            .prepare(&format!(
                "SELECT rowid FROM {}",
                carto_data::quote_ident(table)
            ))
            .unwrap();
        let features: Vec<i64> = statement
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            features.len(),
            1,
            "fixture must contain exactly one feature"
        );
        let feature = features[0];
        let source_crs = crs.to_auth_string();
        assert_eq!(source_crs, "EPSG:4326");
        assert_eq!(
            db.strict_feature_extent(table, geometry, feature, &source_crs, &source_crs)
                .unwrap(),
            Some(Bbox::new(0., 80., 0., 89.)),
            "the actual stored feature must have valid finite full source bounds"
        );
        drop(statement);
        s.set_label_override(&id, feature, placed([0., 80.]))
            .unwrap();
        let allowed = Bbox::new(-1000., 0., 1000., 21_000_000.);
        let visible = s.features_extent(&id, &[feature]).unwrap().expect(
            "the actual updated feature must retain a visible lower-latitude part after clipping",
        );
        assert!(
            contains(allowed, visible),
            "fixture actually has an inside-region visible clipped remainder"
        );
        let bounds = if kind == "restrict_region" {
            allowed
        } else {
            region(-1., 1.)
        };
        s.add_constraint(record(&s, &id, kind, Some(bounds)))
            .unwrap();
        let before = s.project_json().unwrap();
        let revision = s.revision();
        let overrides = s.label_overrides(&id).unwrap();
        let undo = s.undo_label().map(str::to_owned);
        let redo = s.redo_label().map(str::to_owned);
        let changesets = s.change_sets();
        s.take_change_events();
        denied(
            run(
                &mut s,
                "label.override.set",
                json!({"layer_id":id,"feature_id":feature,"override":{"text":"Cannot prove full geometry"}}),
            ),
            "label.override.set",
        );
        assert_eq!(s.project_json().unwrap(), before);
        assert_eq!(s.revision(), revision);
        assert_eq!(s.label_overrides(&id).unwrap(), overrides);
        assert_eq!(s.undo_label(), undo.as_deref());
        assert_eq!(s.redo_label(), redo.as_deref());
        assert_eq!(s.change_sets(), changesets);
        assert!(s.take_change_events().is_empty());
    }
}
