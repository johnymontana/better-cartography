//! Refresh a catalog layer (#360) against the #335 loopback fault server:
//! no public network, no real provider. The fixture provider pins v1's
//! digest, so the refresh runs on an unpinned `FixtureProvider::new` of the
//! same dataset and release serving v1's file mutated in the test.

use std::sync::{Arc, OnceLock};

use carto_catalog::{Catalog, FIXTURE_ASSET_PATH, FixtureProvider, ResolvedAsset};
use carto_testkit::catalog::fixtures;
use carto_testkit::catalog::server::{FaultServer, Resource};
use serde_json::{Value, json};

use super::*;
use crate::{AreaKind, Bbox, JobState, LabelOverride, PlanRequest};

const VIEW: [f64; 4] = [10.0, 50.0, 10.1, 50.08];

fn serve(server: &FaultServer, bytes: Vec<u8>, etag: &str) {
    server.set_resource(
        FIXTURE_ASSET_PATH,
        Resource::new(bytes, etag, "application/geo+json"),
    );
}

/// v1 as the test's new release: A's population changed, B moved, C
/// removed, G added inside the area, `elevation_m` added to every feature
/// and `class` renamed `kind`.
fn mutated() -> Vec<u8> {
    let mut doc: Value =
        serde_json::from_slice(&fixtures::read("vector/places-v1.geojson")).unwrap();
    let features = doc["features"].as_array_mut().unwrap();
    features.retain(|f| f["id"] != "C");
    for (i, f) in features.iter_mut().enumerate() {
        let p = f["properties"].as_object_mut().unwrap();
        let class = p.remove("class").unwrap();
        p.insert("kind".into(), class);
        p.insert("elevation_m".into(), json!(200 + i as i64));
        match f["id"].as_str() {
            Some("A") => f["properties"]["population"] = json!(1300),
            Some("B") => f["geometry"]["coordinates"] = json!([10.022, 50.052]),
            _ => {}
        }
    }
    features.push(
        json!({"type":"Feature","id":"G","geometry":{"type":"Point","coordinates":[10.07,50.01]},
        "properties":{"kind":"village","name":"Greystone","population":410,"elevation_m":205}}),
    );
    serde_json::to_vec(&doc).unwrap()
}

/// The fixture pack with v1 unpinned: what the catalog "pins now" for the
/// refresh (same release id, no digest), so changed bytes verify.
fn unpinned(s: &mut Session, server: &FaultServer) {
    let provider = FixtureProvider::new(
        &server.base_url(),
        vec![ResolvedAsset {
            location: server.url(FIXTURE_ASSET_PATH),
            bytes: None,
            sha256: None,
            etag: None,
            last_modified: None,
            bbox: None,
            pinned: None,
            published_checksum: None,
            item: None,
        }],
        None,
    );
    s.set_acquisition_catalog(Arc::new(
        Catalog::from_providers(vec![Box::new(provider)], "2026-10-19").unwrap(),
    ));
}

struct Fixture {
    s: Session,
    _dir: tempfile::TempDir,
    staging: tempfile::TempDir,
    layer: String,
    d_rowid: i64,
}

/// A lon/lat document with a local layer and Fixture Places added from v1;
/// D's name edited by hand (a Command) and label overrides on D and C.
fn fixture(server: &FaultServer) -> Fixture {
    fixture_with_source(server, None)
}

fn fixture_with_source(server: &FaultServer, source: Option<Vec<u8>>) -> Fixture {
    let custom = source.is_some();
    serve(
        server,
        source.unwrap_or_else(|| fixtures::read("vector/places-v1.geojson")),
        "\"v1\"",
    );
    let dir = tempfile::tempdir().unwrap();
    let local = dir.path().join("square.geojson");
    std::fs::write(
        &local,
        r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"n":1},
        "geometry":{"type":"Polygon","coordinates":[[[9,49],[11,49],[11,51],[9,51],[9,49]]]}}]}"#,
    )
    .unwrap();
    let mut s = Session::new("Refresh");
    s.set_crs("EPSG:4326").unwrap();
    s.import_vector(&local, None).unwrap();
    s.set_catalog_fixture_base_url(Some(&server.base_url()))
        .unwrap();
    if custom {
        unpinned(&mut s, server);
    }
    let staging = tempfile::tempdir().unwrap();
    let plan = s
        .catalog_plan(PlanRequest {
            area_rule: Default::default(),
            dataset_id: "fixture.places".into(),
            area: AreaKind::CurrentView {
                extent: Bbox::new(VIEW[0], VIEW[1], VIEW[2], VIEW[3]),
            },
            clip: true,
            layer_name: None,
            credential: CredentialRef::None,
            zoom: None,
            service_options: None,
            ogc_imagery: None,
        })
        .unwrap();
    let layer = s
        .run_acquisition(plan, JobRequest::default(), options(&staging))
        .unwrap()
        .into_new()
        .unwrap()
        .layer
        .id;
    s.set_column(
        &layer,
        "name",
        "CASE WHEN id = 'D' THEN 'Dunmore Edited' ELSE name END",
    )
    .unwrap();
    let rowid = |s: &Session, key: &str| -> i64 {
        let table = s.describe_layer(&layer).unwrap().table;
        let rows = s
            .database()
            .unwrap()
            .query_json(&format!(
                "SELECT rowid AS r FROM \"{table}\" WHERE id = '{key}'"
            ))
            .unwrap();
        serde_json::from_str::<Value>(&rows[0]).unwrap()["r"]
            .as_i64()
            .unwrap()
    };
    let d_rowid = rowid(&s, "D");
    let c_rowid = rowid(&s, "C");
    for (id, text) in [(d_rowid, "Dunmore (by hand)"), (c_rowid, "Cedar (by hand)")] {
        s.set_label_override(
            &layer,
            id,
            LabelOverride {
                text: Some(text.into()),
                ..LabelOverride::default()
            },
        )
        .unwrap();
    }
    unpinned(&mut s, server);
    serve(server, mutated(), "\"v2\"");
    s.take_change_events();
    Fixture {
        s,
        _dir: dir,
        staging,
        layer,
        d_rowid,
    }
}

fn options(staging: &tempfile::TempDir) -> AcquisitionOptions {
    AcquisitionOptions {
        staging_dir: Some(staging.path().to_path_buf()),
        ..AcquisitionOptions::default()
    }
}

fn preview(f: &mut Fixture) -> RefreshPreview {
    let opts = options(&f.staging);
    f.s.run_refresh_preview(&f.layer, JobRequest::default(), opts)
        .unwrap()
        .into_new()
        .unwrap()
}

/// The layer's rows by key: `{key: [name, population, class, x]}`.
fn rows_by_key(s: &Session, layer: &str) -> std::collections::BTreeMap<String, Value> {
    let table = s.describe_layer(layer).unwrap().table;
    s.database()
        .unwrap()
        .query_json(&format!(
            "SELECT coalesce(id, '-') AS id, name, population, class, round(ST_X(geom), 4) AS x \
             FROM \"{table}\" ORDER BY rowid"
        ))
        .unwrap()
        .iter()
        .map(|r| {
            let v: Value = serde_json::from_str(r).unwrap();
            let key = v["id"].as_str().unwrap().to_string();
            let key = if key == "E" {
                format!("E {}", v["name"].as_str().unwrap())
            } else {
                key
            };
            (key, json!([v["name"], v["population"], v["class"], v["x"]]))
        })
        .collect()
}

fn overrides(s: &Session, layer: &str) -> std::collections::BTreeMap<i64, LabelOverride> {
    let id: carto_core::LayerId = layer.parse().unwrap();
    match &s.project().layer(id).unwrap().kind {
        carto_core::LayerKind::Vector {
            label_overrides, ..
        } => label_overrides.clone(),
        _ => panic!("a vector layer"),
    }
}

fn keys(list: &[String]) -> Vec<&str> {
    list.iter().map(String::as_str).collect()
}

#[test]
fn refresh_preview_reports_exact_counts_schema_and_edits() {
    let server = FaultServer::start();
    let mut f = fixture(&server);
    let before = f.s.project_json().unwrap();
    let revision = f.s.revision();
    let p = preview(&mut f);
    // A preview changes nothing.
    assert_eq!(f.s.project_json().unwrap(), before);
    assert_eq!(f.s.revision(), revision);
    assert!(f.s.take_change_events().is_empty());
    assert_eq!(p.revision, revision);
    assert_eq!(p.layer_name, "Fixture Places");
    assert_eq!(p.dataset_id, "fixture.places");
    assert_eq!(p.from_release.id, "v1");
    assert_eq!(p.to_release.id, "v1");
    assert!(p.same_release);
    assert!(p.clip);
    assert_eq!(p.area.frozen_at_revision, revision);
    assert_eq!(p.feature_key.column, "id");
    assert_eq!(
        p.counts,
        RefreshCounts {
            live_total: 7,
            candidate_total: 7,
            added: 1,
            removed: 1,
            changed: 3,
            changed_attributes: 2,
            changed_geometry: 1,
            unchanged: 0,
            ambiguous: 1,
            unkeyed_live: 1,
            unkeyed_candidate: 1,
        }
    );
    assert_eq!(keys(&p.added), ["G"]);
    assert_eq!(keys(&p.removed), ["C"]);
    assert_eq!(keys(&p.ambiguous), ["E"]);
    let changed: Vec<(&str, bool, Vec<&str>)> = p
        .changed
        .iter()
        .map(|c| {
            (
                c.key.as_str(),
                c.geometry_changed,
                c.attributes.iter().map(|a| a.column.as_str()).collect(),
            )
        })
        .collect();
    assert_eq!(
        changed,
        [
            ("A", false, vec!["population"]),
            ("B", true, vec![]),
            ("D", false, vec!["name"]),
        ]
    );
    let d = &p.changed[2].attributes[0];
    assert_eq!(
        (d.live.clone(), d.candidate.clone()),
        (json!("Dunmore Edited"), json!("Dunmore"))
    );
    assert_eq!(p.edits.detection, "three_way");
    assert!(p.analysis.has_baseline && p.analysis.requires_review());
    assert_eq!(p.analysis.conflict_count, 0);
    assert!(
        p.analysis
            .fields
            .iter()
            .any(|d| d.column == "name" && d.local == 1 && d.upstream == 0)
    );
    assert_eq!(keys(&p.edits.candidates), ["D"]);
    assert_eq!(p.edits.default, EditPolicy::KeepMine);
    let class = p.schema.mapping.iter().find(|m| m.from == "class").unwrap();
    assert_eq!(
        (class.to.as_deref(), class.kind.as_str()),
        (Some("kind"), "renamed")
    );
    assert!(class.evidence.as_deref().unwrap().contains("3 of 3"));
    assert!(
        p.schema
            .mapping
            .iter()
            .all(|m| m.from == "class" || m.kind == "same")
    );
    assert_eq!(p.schema.added.len(), 1);
    assert_eq!(p.schema.added[0].name, "elevation_m");
    assert_eq!(p.schema.crs_from, p.schema.crs_to);
    assert!(p.references.is_empty());
    assert_eq!(p.label_overrides.kept, 1);
    assert_eq!(keys(&p.label_overrides.lost), ["C"]);
    assert!(p.blockers.is_empty() && p.applicable);
    // The job: completed, its stages the runner's then compare, its result
    // the preview.
    let record =
        f.s.job_list()
            .into_iter()
            .rev()
            .find(|j| j.operation_id.as_deref() == Some(REFRESH_PREVIEW_OPERATION))
            .unwrap();
    assert_eq!(record.state, JobState::Completed);
    assert_eq!(record.label, "Refreshing Fixture Places");
    assert_eq!(record.kind, crate::JobKind::Import);
    assert_eq!(record.progress.unwrap().stage, REFRESH_COMPARE_STAGE);
    assert_eq!(record.result.unwrap(), serde_json::to_value(&p).unwrap());
    assert_eq!(f.s.staged_refresh_preview(), Some(&p));
}

#[test]
fn refresh_apply_keeps_my_edits_and_undo_restores_the_old_snapshot() {
    let server = FaultServer::start();
    let mut f = fixture(&server);
    let style = f.s.style_json(&f.layer).unwrap();
    let old_table = f.s.describe_layer(&f.layer).unwrap().table;
    let old_rows = rows_by_key(&f.s, &f.layer);
    let old_overrides = overrides(&f.s, &f.layer);
    let old_source = f.s.layer_source(&f.layer).unwrap().unwrap().snapshot;
    let p = preview(&mut f);
    let revision = f.s.revision();
    let outcome =
        f.s.apply_refresh(RefreshApplyRequest {
            review: approved(&p),
            refresh_id: p.refresh_id.clone(),
            edits: EditPolicy::KeepMine,
            mapping: None,
        })
        .unwrap();
    assert_eq!(f.s.revision(), revision + 1, "one commit");
    assert_eq!(f.s.undo_label(), Some("Refresh “Fixture Places”"));
    assert_eq!(f.s.staged_refresh_preview(), None);
    assert_eq!(outcome.kept, ["D"]);
    assert_eq!(outcome.counts, p.counts);
    assert_eq!(outcome.previous_release.id, "v1");
    assert_ne!(outcome.table, old_table);
    assert_eq!(f.s.describe_layer(&f.layer).unwrap().table, outcome.table);
    // Styles survive untouched; the live column names are kept.
    assert_eq!(f.s.style_json(&f.layer).unwrap(), style);
    let columns: Vec<String> =
        f.s.describe_layer(&f.layer)
            .unwrap()
            .columns
            .iter()
            .map(|c| c.name.clone())
            .collect();
    assert!(columns.contains(&"class".to_string()), "{columns:?}");
    assert!(columns.contains(&"elevation_m".to_string()), "{columns:?}");
    assert!(!columns.contains(&"kind".to_string()), "{columns:?}");
    let rows = rows_by_key(&f.s, &f.layer);
    assert_eq!(rows["D"], json!(["Dunmore Edited", 80, "hamlet", 10.05]));
    assert_eq!(rows["A"][1], json!(1300));
    assert_eq!(rows["B"][3], json!(10.022));
    assert_eq!(rows["G"], json!(["Greystone", 410, "village", 10.07]));
    assert!(!rows.contains_key("C"));
    // D's override follows D to its new rowid; C's is gone and reported.
    let new = overrides(&f.s, &f.layer);
    assert_eq!(new.len(), 1);
    let table = &outcome.table;
    let d_now: Value = serde_json::from_str(
        &f.s.database()
            .unwrap()
            .query_json(&format!(
                "SELECT rowid AS r FROM \"{table}\" WHERE id = 'D'"
            ))
            .unwrap()[0],
    )
    .unwrap();
    let (rowid, label) = new.iter().next().unwrap();
    assert_eq!(*rowid, d_now["r"].as_i64().unwrap());
    assert_eq!(label.text.as_deref(), Some("Dunmore (by hand)"));
    assert_eq!(outcome.label_overrides.kept, 1);
    assert_eq!(keys(&outcome.label_overrides.lost), ["C"]);
    // The new source record.
    let source = f.s.layer_source(&f.layer).unwrap().unwrap().snapshot;
    assert_eq!(source, outcome.snapshot);
    assert_eq!(source.plan_id, p.plan_id);
    assert_eq!(
        source.requested_area.bounds,
        old_source.requested_area.bounds
    );
    assert_eq!(source.requested_area.kind, old_source.requested_area.kind);
    assert_eq!(source.resolved_assets[0].etag.as_deref(), Some("\"v2\""));
    let tail: Vec<&str> = source.transformations.iter().map(String::as_str).collect();
    assert_eq!(
        tail,
        [
            carto_catalog::KEPT_INTERSECTING_AREA,
            &format!("refreshed from release v1 (plan {})", old_source.plan_id),
            "kept your values for 1 feature",
            "kept column class for provider column kind",
        ]
    );
    let after = (rows.clone(), new.clone(), source.clone());
    // Undo restores the old table, rows, overrides and source exactly.
    f.s.undo().unwrap();
    assert_eq!(f.s.describe_layer(&f.layer).unwrap().table, old_table);
    assert_eq!(rows_by_key(&f.s, &f.layer), old_rows);
    assert_eq!(overrides(&f.s, &f.layer), old_overrides);
    assert_eq!(
        f.s.layer_source(&f.layer).unwrap().unwrap().snapshot,
        old_source
    );
    assert_eq!(f.s.style_json(&f.layer).unwrap(), style);
    // Redo re-applies it.
    f.s.redo().unwrap();
    assert_eq!(
        (
            rows_by_key(&f.s, &f.layer),
            overrides(&f.s, &f.layer),
            f.s.layer_source(&f.layer).unwrap().unwrap().snapshot
        ),
        after
    );
    // Save and reopen keep the new snapshot and rows.
    let package = f._dir.path().join("refresh.bcarto");
    f.s.save_package(&package).unwrap();
    let reopened = Session::open_package(&package).unwrap();
    assert_eq!(
        reopened.layer_source(&f.layer).unwrap().unwrap().snapshot,
        source
    );
    assert_eq!(rows_by_key(&reopened, &f.layer), rows);
}

#[test]
fn refresh_apply_take_theirs_takes_the_new_values() {
    let server = FaultServer::start();
    let mut f = fixture(&server);
    let p = preview(&mut f);
    let outcome =
        f.s.apply_refresh(RefreshApplyRequest {
            review: approved(&p),
            refresh_id: p.refresh_id,
            edits: EditPolicy::TakeTheirs,
            mapping: None,
        })
        .unwrap();
    assert_eq!(outcome.kept, ["D"]);
    let rows = rows_by_key(&f.s, &f.layer);
    assert_eq!(rows["D"], json!(["Dunmore Edited", 80, "hamlet", 10.05]));
    assert_eq!(rows["A"], json!(["Alder", 1300, "town", 10.01]));
    assert_eq!(rows["B"][3], json!(10.022));
    assert!(
        outcome
            .snapshot
            .transformations
            .iter()
            .any(|t| t.starts_with("kept your values"))
    );
    let _ = f.d_rowid;
}

#[test]
fn refresh_stale_preview_and_missing_columns_change_nothing() {
    let server = FaultServer::start();
    let mut f = fixture(&server);
    // A data edit between preview and apply: refused, nothing changes.
    let p = preview(&mut f);
    f.s.set_column(&f.layer, "population", "population + 1")
        .unwrap();
    let before = f.s.project_json().unwrap();
    let rows = rows_by_key(&f.s, &f.layer);
    let error =
        f.s.apply_refresh(RefreshApplyRequest {
            review: approved(&p),
            refresh_id: p.refresh_id.clone(),
            edits: EditPolicy::KeepMine,
            mapping: None,
        })
        .unwrap_err();
    let SessionError::Validation(problems) = &error else {
        panic!("{error}")
    };
    assert_eq!(
        (problems[0].path.as_str(), problems[0].code.as_str()),
        ("/layer_id", "stale")
    );
    assert_eq!(f.s.project_json().unwrap(), before);
    assert_eq!(rows_by_key(&f.s, &f.layer), rows);
    // The stale preview is gone: its id is no longer staged.
    let error =
        f.s.apply_refresh(RefreshApplyRequest {
            review: approved(&p),
            refresh_id: p.refresh_id,
            edits: EditPolicy::KeepMine,
            mapping: None,
        })
        .unwrap_err();
    let SessionError::Validation(problems) = &error else {
        panic!("{error}")
    };
    assert_eq!(problems[0].code, "stale_preview");
    // A style naming `class`, mapped away from `kind`: missing_columns.
    let mut style: carto_core::VectorStyle =
        serde_json::from_str(&f.s.style_json(&f.layer).unwrap()).unwrap();
    style.rules[0].filter = Some("class <> 'hamlet'".into());
    f.s.set_style(&f.layer, style).unwrap();
    let p = preview(&mut f);
    assert!(p.applicable, "class is renamed, not dropped");
    // Map class to name instead: refused, a mapped column keeps its type
    // and the name column has its own; a dropped class blocks.
    let error =
        f.s.apply_refresh(RefreshApplyRequest {
            review: approved(&p),
            refresh_id: p.refresh_id.clone(),
            edits: EditPolicy::KeepMine,
            mapping: Some(vec![RefreshMappingChoice {
                from: "class".into(),
                to: "name".into(),
            }]),
        })
        .unwrap_err();
    let SessionError::Validation(problems) = &error else {
        panic!("{error}")
    };
    assert_eq!(problems[0].code, "ambiguous_mapping");
    // A served release without `kind` at all: class is dropped and the
    // style's filter names it.
    let mut doc: Value = serde_json::from_slice(&mutated()).unwrap();
    for feature in doc["features"].as_array_mut().unwrap() {
        feature["properties"]
            .as_object_mut()
            .unwrap()
            .remove("kind");
    }
    serve(&server, serde_json::to_vec(&doc).unwrap(), "\"v3\"");
    let p = preview(&mut f);
    assert!(!p.applicable);
    assert_eq!(p.blockers[0].code, "missing_columns");
    assert_eq!(p.references[0].column, "class");
    assert_eq!(p.references[0].place, "style");
    let class = p.schema.mapping.iter().find(|m| m.from == "class").unwrap();
    assert_eq!(class.kind, "dropped");
    assert!(
        class
            .evidence
            .as_deref()
            .unwrap()
            .contains("under either edits policy, even a column you made")
    );
    let before = f.s.project_json().unwrap();
    let error =
        f.s.apply_refresh(RefreshApplyRequest {
            review: approved(&p),
            refresh_id: p.refresh_id,
            edits: EditPolicy::KeepMine,
            mapping: None,
        })
        .unwrap_err();
    let SessionError::Validation(problems) = &error else {
        panic!("{error}")
    };
    assert_eq!(
        (problems[0].path.as_str(), problems[0].code.as_str()),
        ("/mapping", "missing_columns")
    );
    assert_eq!(f.s.project_json().unwrap(), before);
}

#[test]
fn refresh_cancel_at_each_stage_stages_nothing() {
    let server = FaultServer::start();
    let mut f = fixture(&server);
    let before = f.s.project_json().unwrap();
    for stage in [
        Stage::ResolveRelease,
        Stage::Download,
        Stage::Verify,
        Stage::ClipWrite,
    ] {
        let job = Arc::new(OnceLock::<String>::new());
        let registry = f.s.jobs();
        let hook_job = job.clone();
        let opts = AcquisitionOptions {
            staging_dir: Some(f.staging.path().to_path_buf()),
            stage_hook: Some(Arc::new(move |at| {
                if at == stage
                    && let Some(id) = hook_job.get()
                {
                    assert!(registry.cancel(id).unwrap());
                }
            })),
            ..AcquisitionOptions::default()
        };
        let snapshot =
            f.s.begin_refresh_preview(&f.layer, JobRequest::default(), opts)
                .unwrap()
                .into_new()
                .unwrap();
        job.set(snapshot.job_id().to_string()).unwrap();
        let error = snapshot.prepare().unwrap_err();
        assert!(
            matches!(error, SessionError::Cancelled),
            "{stage:?}: {error}"
        );
        assert_eq!(f.s.staged_refresh_preview(), None, "{stage:?}");
        assert_eq!(f.s.project_json().unwrap(), before, "{stage:?}");
        assert_eq!(
            f.s.job_record(job.get().unwrap()).unwrap().state,
            JobState::Cancelled
        );
        assert!(
            std::fs::read_dir(f.staging.path())
                .unwrap()
                .next()
                .is_none()
        );
    }
    // Cancelled after compare, before staging: nothing is staged.
    let snapshot =
        f.s.begin_refresh_preview(&f.layer, JobRequest::default(), options(&f.staging))
            .unwrap()
            .into_new()
            .unwrap();
    let id = snapshot.job_id().to_string();
    let prepared = snapshot.prepare().unwrap();
    assert_eq!(prepared.preview().counts.added, 1);
    assert!(f.s.cancel_job(&id).unwrap());
    assert!(matches!(
        f.s.stage_refresh(prepared).unwrap_err(),
        SessionError::Cancelled
    ));
    assert_eq!(f.s.staged_refresh_preview(), None);
    // Closing the document cancels a preview being prepared.
    let snapshot =
        f.s.begin_refresh_preview(&f.layer, JobRequest::default(), options(&f.staging))
            .unwrap()
            .into_new()
            .unwrap();
    assert_eq!(f.s.cancel_acquisitions(), 1);
    assert!(matches!(
        snapshot.prepare().unwrap_err(),
        SessionError::Cancelled
    ));
    assert_eq!(f.s.project_json().unwrap(), before);
}

#[test]
fn refresh_late_cancel_rolls_back_the_database_and_history_together() {
    let server = FaultServer::start();
    let mut f = fixture(&server);
    let before = f.s.project_json().unwrap();
    let rows = rows_by_key(&f.s, &f.layer);
    let database = f.s.database().unwrap().id();
    let undo = f.s.undo_label().map(str::to_owned);
    let prepared =
        f.s.begin_refresh_preview(&f.layer, JobRequest::default(), options(&f.staging))
            .unwrap()
            .into_new()
            .unwrap()
            .prepare()
            .unwrap();
    // Pause the one-step flow after the comparison, with its job still
    // running. Stop must revoke final publication even at this boundary.
    let (job, preview) = f.s.stage_unfinished(prepared).unwrap();
    let id = job.id().to_string();
    assert!(f.s.jobs().cancel(&id).unwrap());
    let result = f.s.apply_refresh(RefreshApplyRequest {
        review: approved(&preview),
        refresh_id: preview.refresh_id,
        edits: EditPolicy::KeepMine,
        mapping: None,
    });
    assert!(matches!(
        job.finish(result, vec![], None),
        Err(SessionError::Command(
            carto_core::command::CommandError::Cancelled
        ))
    ));
    assert_eq!(f.s.job_record(&id).unwrap().state, JobState::Cancelled);
    assert!(f.s.staged_refresh_preview().is_none());
    assert_eq!(f.s.database().unwrap().id(), database);
    assert_eq!(rows_by_key(&f.s, &f.layer), rows);
    assert_eq!(f.s.project_json().unwrap(), before);
    assert_eq!(f.s.undo_label().map(str::to_owned), undo);
    assert!(f.s.take_change_events().is_empty());
    assert!(
        std::fs::read_dir(f.staging.path())
            .unwrap()
            .next()
            .is_none()
    );
}

#[test]
fn refresh_late_preview_cannot_replace_a_newer_comparison() {
    let server = FaultServer::start();
    let mut f = fixture(&server);
    let older =
        f.s.begin_refresh_preview(&f.layer, JobRequest::default(), options(&f.staging))
            .unwrap()
            .into_new()
            .unwrap()
            .prepare()
            .unwrap();
    let newer = preview(&mut f);
    assert!(matches!(f.s.stage_refresh(older),
        Err(SessionError::Validation(problems)) if problems.iter().any(|p| p.code == "stale_preview")));
    assert_eq!(f.s.staged_refresh_preview(), Some(&newer));
    assert!(f.s.discard_staged_refresh(Some(&newer.refresh_id)));
    assert!(
        std::fs::read_dir(f.staging.path())
            .unwrap()
            .next()
            .is_none()
    );
}

#[test]
fn refresh_pinned_digest_with_changed_bytes_fails_verify() {
    let server = FaultServer::start();
    let mut f = fixture(&server);
    // The pack pins v1's SHA-256: the mutated bytes cannot pass as v1.
    f.s.set_catalog_fixture_base_url(Some(&server.base_url()))
        .unwrap();
    let before = f.s.project_json().unwrap();
    let error =
        f.s.run_refresh_preview(&f.layer, JobRequest::default(), options(&f.staging))
            .err()
            .expect("refused");
    assert!(
        matches!(
            error,
            SessionError::Acquisition(AcquisitionFailure::Verify { .. })
        ),
        "{error}"
    );
    assert_eq!(f.s.staged_refresh_preview(), None);
    assert_eq!(f.s.project_json().unwrap(), before);
}

#[test]
fn refresh_refuses_a_layer_without_a_source_or_a_key() {
    let server = FaultServer::start();
    let mut f = fixture(&server);
    let local = f.s.list_layers()[0].id.clone();
    let error =
        f.s.begin_refresh_preview(&local, JobRequest::default(), options(&f.staging))
            .err()
            .expect("refused");
    let SessionError::Validation(problems) = &error else {
        panic!("{error}")
    };
    assert_eq!(problems[0].code, "no_source");
    // A dataset without a feature key: refused, never matched by name.
    let id: carto_core::LayerId = f.layer.parse().unwrap();
    let mut project = f.s.project().clone();
    let layer = project.layer_mut(id).unwrap();
    let Some(carto_core::LayerSource::Catalog { snapshot }) = &mut layer.source else {
        panic!("a catalog layer")
    };
    snapshot["feature_key"] = Value::Null;
    let json = serde_json::to_string(&project).unwrap();
    f.s.load_project_json(&json).unwrap();
    let error =
        f.s.begin_refresh_preview(&f.layer, JobRequest::default(), options(&f.staging))
            .err()
            .expect("refused");
    let SessionError::Validation(problems) = &error else {
        panic!("{error}")
    };
    assert_eq!(
        (problems[0].path.as_str(), problems[0].code.as_str()),
        ("/layer_id", "no_feature_key")
    );
}

#[test]
fn refresh_preview_blocks_a_changed_geometry_column_and_discard_frees_it() {
    let server = FaultServer::start();
    let mut f = fixture(&server);
    let p = preview(&mut f);
    assert!(p.applicable);
    // The preview's blockers come from the same check apply runs: a new
    // release whose geometry column is not the layer's blocks it there
    // already (the importer names it `geom`, so it is checked directly).
    let codes = |geometry: &str| -> Vec<String> {
        super::refresh::blockers_for_parts(&p.schema, &p.references, geometry)
            .into_iter()
            .map(|b| b.code)
            .collect()
    };
    assert!(codes(&p.schema.geometry_column).is_empty());
    assert_eq!(codes("the_geom"), ["geometry_column_changed"]);
    let staged = |f: &Fixture| {
        std::fs::read_dir(f.staging.path())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("carto-refresh-")
            })
            .count()
    };
    assert_eq!(staged(&f), 1, "the preview keeps its staging");
    // Another id discards nothing; the staged id drops the preview and its
    // staging, and changes nothing in the document.
    let before = f.s.project_json().unwrap();
    assert!(!f.s.discard_staged_refresh(Some("not-this-one")));
    assert!(f.s.staged_refresh_preview().is_some());
    assert!(f.s.discard_staged_refresh(Some(&p.refresh_id)));
    assert_eq!(f.s.staged_refresh_preview(), None);
    assert_eq!(staged(&f), 0, "the staging is removed");
    assert_eq!(f.s.project_json().unwrap(), before);
    assert!(!f.s.discard_staged_refresh(None));
}

// ---- #883: feature overrides across a refresh ----

use crate::{FeatureOverrideConflictReason, FeatureOverrideResolution};

/// A view wide enough to hold F, which `VIEW` leaves out.
const WIDE: [f64; 4] = [10.0, 50.0, 10.15, 50.08];

/// v1 as a revised release: C removed (its override is orphaned) and F
/// found twice (its override is ambiguous); the rest unchanged.
fn revised() -> Vec<u8> {
    let mut doc: Value =
        serde_json::from_slice(&fixtures::read("vector/places-v1.geojson")).unwrap();
    let features = doc["features"].as_array_mut().unwrap();
    features.retain(|f| f["id"] != "C");
    features.push(json!({"type":"Feature","id":"F",
        "geometry":{"type":"Point","coordinates":[10.13,50.035]},
        "properties":{"class":"hamlet","name":"Fenwick Mill","population":40}}));
    serde_json::to_vec(&doc).unwrap()
}

struct Overrides {
    f: Fixture,
    /// Each frame's page, then the frame.
    pages: [String; 2],
    frames: [String; 2],
}

fn patch(fill: carto_core::Color) -> crate::FeatureOverridePatch {
    crate::FeatureOverridePatch {
        fill: Some(fill),
        ..crate::FeatureOverridePatch::default()
    }
}

/// Fixture Places added from v1 over `WIDE` (live unique keys A, B, C, D
/// and F; E is found twice), two pages with one map frame each, and seven
/// overrides keyed by `id`: layer-wide on A, B, C, D and F, frame 1's on A
/// and frame 2's on B. The server then serves `revised()`.
fn override_fixture(server: &FaultServer) -> Overrides {
    serve(server, fixtures::read("vector/places-v1.geojson"), "\"v1\"");
    let dir = tempfile::tempdir().unwrap();
    let mut s = Session::new("Refresh overrides");
    s.set_crs("EPSG:4326").unwrap();
    s.set_catalog_fixture_base_url(Some(&server.base_url()))
        .unwrap();
    let staging = tempfile::tempdir().unwrap();
    let plan = s
        .catalog_plan(PlanRequest {
            area_rule: Default::default(),
            dataset_id: "fixture.places".into(),
            area: AreaKind::CurrentView {
                extent: Bbox::new(WIDE[0], WIDE[1], WIDE[2], WIDE[3]),
            },
            clip: true,
            layer_name: None,
            credential: CredentialRef::None,
            zoom: None,
            service_options: None,
            ogc_imagery: None,
        })
        .unwrap();
    let layer = s
        .run_acquisition(plan, JobRequest::default(), options(&staging))
        .unwrap()
        .into_new()
        .unwrap()
        .layer
        .id;
    let mut pages = Vec::new();
    let mut frames = Vec::new();
    for _ in 0..2 {
        let page = s
            .add_page(crate::PageSpec {
                name: None,
                size_pt: crate::PageSize::A4.size_pt(false),
                margins_pt: None,
                bleed_pt: None,
                index: None,
            })
            .unwrap()
            .id
            .to_string();
        let spec: crate::FrameSpec = serde_json::from_value(json!({
            "at_pt": [20.0, 20.0], "size_pt": [400.0, 300.0],
            "center": [10.075, 50.04], "scale_denominator": 100000.0
        }))
        .unwrap();
        frames.push(s.add_frame(&page, spec).unwrap().node.id.to_string());
        pages.push(page);
    }
    let red = carto_core::Color::rgb(0xcc, 0, 0);
    for key in ["A", "B", "C", "D", "F"] {
        let edit = s
            .feature_override_set(&layer, key, None, patch(red))
            .unwrap();
        assert_eq!(edit.key_column.as_deref(), Some("id"));
    }
    s.feature_override_set(
        &layer,
        "A",
        Some(&frames[0]),
        patch(carto_core::Color::rgb(0, 0, 0xcc)),
    )
    .unwrap();
    s.feature_override_set(
        &layer,
        "B",
        Some(&frames[1]),
        crate::FeatureOverridePatch {
            hidden: Some(true),
            ..crate::FeatureOverridePatch::default()
        },
    )
    .unwrap();
    unpinned(&mut s, server);
    serve(server, revised(), "\"v2\"");
    s.take_change_events();
    let f = Fixture {
        s,
        _dir: dir,
        staging,
        layer,
        d_rowid: 0,
    };
    Overrides {
        f,
        pages: [pages[0].clone(), pages[1].clone()],
        frames: [frames[0].clone(), frames[1].clone()],
    }
}

fn feature_overrides(s: &Session, layer: &str) -> carto_core::FeatureOverrides {
    let id: carto_core::LayerId = layer.parse().unwrap();
    s.project().layer(id).unwrap().feature_overrides.clone()
}

/// `(scope, key)` of each entry, sorted.
fn scoped(list: &[RefreshFeatureOverride]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = list
        .iter()
        .map(|e| (e.scope.clone(), e.key.clone()))
        .collect();
    out.sort();
    out
}

fn approved(p: &RefreshPreview) -> Option<RefreshApproval> {
    Some(RefreshApproval {
        review_id: p.analysis.review_id.clone(),
        decisions: vec![],
    })
}

fn apply(f: &mut Fixture, p: &RefreshPreview) -> RefreshOutcome {
    f.s.apply_refresh(RefreshApplyRequest {
        review: approved(p),
        refresh_id: p.refresh_id.clone(),
        edits: EditPolicy::KeepMine,
        mapping: None,
    })
    .unwrap()
}

/// The preview lists 5 kept, 1 orphaned (C) and 1 ambiguous (F) override
/// with their layer, scope, frame and key, changing nothing; the apply
/// keeps the five active, in their own scopes, and holds the two back as
/// conflicts, in the one Undo step that also restores the table and the
/// source record. A frame's override reaches neither the other frame nor
/// the map.
#[test]
fn refresh_holds_back_orphaned_and_ambiguous_feature_overrides_in_one_undo_step() {
    let server = FaultServer::start();
    let mut o = override_fixture(&server);
    let f = &mut o.f;
    let [f1, f2] = o.frames.clone();
    let layer = f.layer.clone();
    let before = feature_overrides(&f.s, &layer);
    assert_eq!(before.len(), 7);
    let old_table = f.s.describe_layer(&layer).unwrap().table;
    let old_source = f.s.layer_source(&layer).unwrap().unwrap().snapshot;
    let project = f.s.project_json().unwrap();
    let p = preview(f);
    assert_eq!(
        f.s.project_json().unwrap(),
        project,
        "a preview changes nothing"
    );
    assert_eq!(keys(&p.removed), ["C"]);
    assert_eq!(keys(&p.ambiguous), ["E", "F"]);
    assert_eq!(p.analysis.split_keys, ["F"]);
    let names = |v: &[(&str, &str)]| -> Vec<(String, String)> {
        v.iter()
            .map(|(s, k)| (s.to_string(), k.to_string()))
            .collect()
    };
    let mut kept = names(&[("layer", "A"), ("layer", "B"), ("layer", "D")]);
    kept.push((format!("frame:{f1}"), "A".into()));
    kept.push((format!("frame:{f2}"), "B".into()));
    kept.sort();
    assert_eq!(scoped(&p.overrides.kept), kept);
    assert_eq!(scoped(&p.overrides.orphaned), names(&[("layer", "C")]));
    assert_eq!(scoped(&p.overrides.ambiguous), names(&[("layer", "F")]));
    let all = p
        .overrides
        .kept
        .iter()
        .chain(&p.overrides.orphaned)
        .chain(&p.overrides.ambiguous);
    for e in all {
        assert_eq!(e.layer_id, layer);
        assert_eq!(e.new_key, None, "keyed by id: the key stays");
        let frame = e.scope.strip_prefix("frame:").map(str::to_owned);
        assert_eq!(e.frame_id, frame);
        let stored = before.get(e.scope.parse().unwrap(), &e.key).unwrap();
        assert_eq!(&e.feature_override, stored);
    }
    // Apply: one commit, the report as previewed.
    let revision = f.s.revision();
    let outcome = apply(f, &p);
    assert_eq!(f.s.revision(), revision + 1, "one commit");
    assert_eq!(f.s.undo_label(), Some("Refresh “Fixture Places”"));
    assert_eq!(outcome.overrides, p.overrides);
    let after = feature_overrides(&f.s, &layer);
    let active: Vec<(String, String)> = after
        .active()
        .map(|(scope, key, _)| (scope.name(), key.clone()))
        .collect();
    let mut sorted = active.clone();
    sorted.sort();
    assert_eq!(sorted, kept, "the five matched overrides stay active");
    let held: Vec<(String, &str, FeatureOverrideConflictReason, &str)> = after
        .conflicts
        .iter()
        .map(|c| {
            (
                c.scope.name(),
                c.key.as_str(),
                c.reason,
                c.from_release.as_str(),
            )
        })
        .collect();
    assert_eq!(
        held,
        [
            (
                "layer".to_string(),
                "C",
                FeatureOverrideConflictReason::Orphaned,
                "v1"
            ),
            (
                "layer".to_string(),
                "F",
                FeatureOverrideConflictReason::Ambiguous,
                "v1"
            ),
        ]
    );
    assert!(after.conflicts.iter().all(|c| !c.kept));
    assert_eq!(after.len(), 7, "nothing dropped");
    assert_eq!(after.key_column.as_deref(), Some("id"));
    let listed = f.s.feature_override_conflicts(&layer).unwrap();
    assert_eq!(listed.conflicts.len(), 2);
    // Two frames: frame 1's A override is in frame 1 only.
    let page = |s: &Session, i: usize| s.compile_canvas_page(&o.pages[i]).unwrap().1;
    let map = |s: &Session| {
        s.render_svg(400, 300, None, &carto_render::SvgOptions::default())
            .unwrap()
            .svg
    };
    assert_eq!(
        after.get(carto_core::feature_override::FeatureScope::Layer, "A"),
        before.get(carto_core::feature_override::FeatureScope::Layer, "A")
    );
    let frame1 = f1.parse().unwrap();
    let frame2 = f2.parse().unwrap();
    assert!(after.frames[&frame1].contains_key("A"));
    assert!(!after.frames[&frame2].contains_key("A"));
    let (page1, page2, the_map) = (page(&f.s, 0), page(&f.s, 1), map(&f.s));
    f.s.feature_override_remove(&layer, "A", Some(&f1)).unwrap();
    assert_ne!(*page(&f.s, 0), *page1, "frame 1 draws its own override");
    assert_eq!(*page(&f.s, 1), *page2, "frame 2 does not");
    assert_eq!(map(&f.s), the_map, "the map does not");
    f.s.undo().unwrap();
    assert_eq!(feature_overrides(&f.s, &layer), after);
    // One Undo restores the previous table, source record and overrides,
    // with no conflicts; Redo applies them again.
    f.s.undo().unwrap();
    assert_eq!(f.s.describe_layer(&layer).unwrap().table, old_table);
    assert_eq!(
        f.s.layer_source(&layer).unwrap().unwrap().snapshot,
        old_source
    );
    let restored = feature_overrides(&f.s, &layer);
    assert_eq!(restored, before);
    assert!(restored.conflicts.is_empty());
    f.s.redo().unwrap();
    assert_eq!(feature_overrides(&f.s, &layer), after);
    assert_eq!(f.s.describe_layer(&layer).unwrap().table, outcome.table);
}

/// Held-back overrides survive save and reopen; keep, relink and reset are
/// one undo step each; a relink onto a key with an override or one naming
/// several features is refused; the cap counts held-back overrides.
#[test]
fn refresh_feature_override_conflicts_resolve_save_and_reopen() {
    let server = FaultServer::start();
    let mut o = override_fixture(&server);
    let f = &mut o.f;
    let layer = f.layer.clone();
    let p = preview(f);
    apply(f, &p);
    let package = f._dir.path().join("conflicts.bcarto");
    f.s.save_package(&package).unwrap();
    let reopened = Session::open_package(&package).unwrap();
    assert_eq!(
        feature_overrides(&reopened, &layer),
        feature_overrides(&f.s, &layer)
    );
    assert_eq!(
        reopened.feature_override_conflicts(&layer).unwrap(),
        f.s.feature_override_conflicts(&layer).unwrap()
    );
    // Keep: one step, recorded, still inactive; again: unchanged.
    let start = feature_overrides(&f.s, &layer);
    let revision = f.s.revision();
    let edit =
        f.s.feature_override_resolve(&layer, "C", None, FeatureOverrideResolution::Keep)
            .unwrap();
    assert!(edit.changed && edit.conflict.as_ref().unwrap().kept);
    assert_eq!(f.s.revision(), revision + 1);
    assert_eq!(f.s.undo_label(), Some("Keep feature override"));
    let again =
        f.s.feature_override_resolve(&layer, "C", None, FeatureOverrideResolution::Keep)
            .unwrap();
    assert!(!again.changed);
    assert_eq!(f.s.revision(), revision + 1);
    let kept = feature_overrides(&f.s, &layer);
    f.s.undo().unwrap();
    assert_eq!(feature_overrides(&f.s, &layer), start);
    f.s.redo().unwrap();
    // Relink refusals: D has an override, F names two features, Z none.
    let problem = |e: SessionError| match e {
        SessionError::Validation(p) => (p[0].path.clone(), p[0].code.clone()),
        other => panic!("{other}"),
    };
    for (to, code) in [("D", "conflict"), ("F", "range"), ("Z", "range")] {
        let relink = FeatureOverrideResolution::Relink { to: to.into() };
        let e = f.s.feature_override_resolve(&layer, "C", None, relink);
        assert_eq!(problem(e.unwrap_err()), ("/to".into(), code.into()), "{to}");
    }
    assert_eq!(feature_overrides(&f.s, &layer), kept);
    // Free D, then relink C's override to D: one step, active again.
    f.s.feature_override_remove(&layer, "D", None).unwrap();
    let freed = feature_overrides(&f.s, &layer);
    let relink = FeatureOverrideResolution::Relink { to: "D".into() };
    let edit =
        f.s.feature_override_resolve(&layer, "C", None, relink)
            .unwrap();
    assert!(edit.changed);
    assert_eq!(edit.relinked_to.as_deref(), Some("D"));
    assert_eq!(edit.conflict, None);
    assert_eq!(f.s.undo_label(), Some("Relink feature override"));
    let report = f.s.feature_override_get(&layer, "D", None).unwrap();
    assert_eq!(
        report.fields.fill.origin,
        crate::FeatureOverrideOrigin::Layer
    );
    f.s.undo().unwrap();
    assert_eq!(feature_overrides(&f.s, &layer), freed);
    f.s.redo().unwrap();
    // Reset F: one step, gone.
    let relinked = feature_overrides(&f.s, &layer);
    let edit =
        f.s.feature_override_resolve(&layer, "F", None, FeatureOverrideResolution::Reset)
            .unwrap();
    assert!(edit.changed && edit.conflict.is_none());
    assert_eq!(f.s.undo_label(), Some("Reset feature override"));
    assert!(feature_overrides(&f.s, &layer).conflicts.is_empty());
    f.s.undo().unwrap();
    assert_eq!(feature_overrides(&f.s, &layer), relinked);
    // The cap counts held-back overrides: a layer at the cap with one of
    // them refuses a new override.
    let id: carto_core::LayerId = layer.parse().unwrap();
    f.s.feature_override_remove(&layer, "D", None).unwrap();
    let o = &mut f.s.project.layer_mut(id).unwrap().feature_overrides;
    assert_eq!(o.conflicts.len(), 1);
    let filler = o.layer["A"].clone();
    let mut i = 0;
    while o.len() < carto_core::feature_override::MAX_FEATURE_OVERRIDES {
        o.layer.insert(format!("x{i}"), filler.clone());
        i += 1;
    }
    let e =
        f.s.feature_override_set(&layer, "D", None, patch(carto_core::Color::BLACK))
            .unwrap_err();
    assert!(e.to_string().contains("already holds 10000"), "{e}");
}

/// Overrides keyed by rowid are carried as label overrides are: old rowid
/// → feature key → the new table's rowid; the preview names the new key.
#[test]
fn refresh_carries_rowid_keyed_overrides_to_the_new_rows() {
    let server = FaultServer::start();
    let mut o = override_fixture(&server);
    let f = &mut o.f;
    let layer = f.layer.clone();
    let id: carto_core::LayerId = layer.parse().unwrap();
    let rowid = |s: &Session, key: &str| -> String {
        let table = s.describe_layer(&layer).unwrap().table;
        let rows = s
            .database()
            .unwrap()
            .query_json(&format!(
                "SELECT rowid AS r FROM \"{table}\" WHERE id = '{key}' ORDER BY rowid"
            ))
            .unwrap();
        serde_json::from_str::<Value>(&rows[0]).unwrap()["r"]
            .as_i64()
            .unwrap()
            .to_string()
    };
    let (a, c, fk) = (rowid(&f.s, "A"), rowid(&f.s, "C"), rowid(&f.s, "F"));
    let stored = {
        let fo = &mut f.s.project.layer_mut(id).unwrap().feature_overrides;
        let red = fo.layer["A"].clone();
        *fo = carto_core::FeatureOverrides::default();
        for key in [&a, &c, &fk] {
            fo.layer.insert(key.clone(), red.clone());
        }
        fo.clone()
    };
    let p = preview(f);
    assert_eq!(p.overrides.kept.len(), 1);
    assert_eq!(p.overrides.kept[0].key, a);
    assert_eq!(keys(&[p.overrides.orphaned[0].key.clone()]), [c.as_str()]);
    assert_eq!(keys(&[p.overrides.ambiguous[0].key.clone()]), [fk.as_str()]);
    let outcome = apply(f, &p);
    let new_a = rowid(&f.s, "A");
    let expected = (new_a != a).then(|| new_a.clone());
    assert_eq!(outcome.overrides.kept[0].new_key, expected);
    let after = feature_overrides(&f.s, &layer);
    assert_eq!(after.key_column, None);
    assert_eq!(after.layer.keys().collect::<Vec<_>>(), [&new_a]);
    let held: Vec<&str> = after.conflicts.iter().map(|c| c.key.as_str()).collect();
    assert_eq!(held, [c.as_str(), fk.as_str()]);
    f.s.undo().unwrap();
    assert_eq!(feature_overrides(&f.s, &layer), stored);
}

#[test]
fn changed_source_geometry_is_held_and_reedited_atomically() {
    use crate::FeatureGeometryEdit;
    use carto_core::feature_override::SourcePath;
    let server = FaultServer::start();
    let mut o = override_fixture(&server);
    let f = &mut o.f;
    let layer = f.layer.clone();
    // Move only B on the provider, keeping the same feature ID, column
    // schema and all other source geometries as in the shared v2 fixture.
    let mut next_release: Value = serde_json::from_slice(&revised()).unwrap();
    let b = next_release["features"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|f| f["id"] == "B")
        .unwrap();
    b["geometry"]["coordinates"] = json!([10.022, 50.052]);
    serve(
        &server,
        serde_json::to_vec(&next_release).unwrap(),
        "\"v2-moved\"",
    );
    let draft = |s: &Session, key: &str, x: f64| {
        let inspected = s.feature_geometry_get(&layer, key, None).unwrap();
        FeatureGeometryEdit {
            document_id: inspected.document_id,
            revision: inspected.revision,
            base_hash: inspected.base_hash,
            path: Some(SourcePath::Point([x, 1.])),
        }
    };
    for (k, x) in [("A", 2.), ("B", 3.)] {
        let edit = draft(&f.s, k, x);
        f.s.feature_geometry_edit(&layer, k, None, edit).unwrap();
    }
    let old = feature_overrides(&f.s, &layer);
    let p = preview(f);
    assert_eq!(
        p.overrides
            .geometry_changed
            .iter()
            .map(|e| e.key.as_str())
            .collect::<Vec<_>>(),
        ["B"]
    );
    // A local override is independent of the working row. Accept the
    // provider-only geometry change and hold the now incompatible path.
    let keep = apply(f, &p);
    assert_eq!(keep.overrides.geometry_changed.len(), 1);
    assert!(
        f.s.feature_geometry_get(&layer, "B", None)
            .unwrap()
            .held
            .is_some()
    );
    f.s.undo().unwrap();
    assert_eq!(feature_overrides(&f.s, &layer), old);
    let p = preview(f);
    let outcome =
        f.s.apply_refresh(RefreshApplyRequest {
            review: approved(&p),
            refresh_id: p.refresh_id,
            edits: EditPolicy::TakeTheirs,
            mapping: None,
        })
        .unwrap();
    assert_eq!(outcome.overrides.geometry_changed.len(), 1);
    let before = f.s.feature_geometry_get(&layer, "B", None).unwrap();
    assert!(before.held.is_some() && before.representation.is_none());
    assert!(
        f.s.feature_geometry_get(&layer, "A", None)
            .unwrap()
            .representation
            .is_some()
    );
    let held = feature_overrides(&f.s, &layer);
    // Native QA can retain the exact engine-produced fixture in a fresh
    // directory. The ordinary test leaves it under its own TempDir.
    let retained = std::env::var_os("CARTO_REPRESENTATION_FIXTURE_DIR").map(|dir| {
        tempfile::Builder::new()
            .prefix("synthetic-refresh-")
            .tempdir_in(dir)
            .unwrap()
            .keep()
    });
    let held_package = retained
        .as_deref()
        .unwrap_or_else(|| f._dir.path())
        .join("Held representation.bcarto");
    f.s.save_package(&held_package).unwrap();
    let reopened = Session::open_package(&held_package).unwrap();
    assert_eq!(feature_overrides(&reopened, &layer), held);
    let saved = reopened.feature_geometry_get(&layer, "B", None).unwrap();
    assert_eq!(saved.held, before.held);
    assert!(saved.representation.is_none());
    if retained.is_some() {
        eprintln!(
            "Retained synthetic refresh fixture at {}",
            held_package.display()
        );
    }
    assert!(
        held.get(crate::FeatureScope::Layer, "B").is_some(),
        "appearance survives the changed geometry"
    );
    f.s.undo().unwrap();
    assert_eq!(feature_overrides(&f.s, &layer), old);
    f.s.redo().unwrap();
    assert_eq!(feature_overrides(&f.s, &layer), held);
    let replacement = draft(&f.s, "B", 5.);
    f.s.feature_geometry_edit(&layer, "B", None, replacement)
        .unwrap();
    let after = f.s.feature_geometry_get(&layer, "B", None).unwrap();
    assert!(after.held.is_none());
    assert_eq!(
        after.representation.unwrap().path,
        SourcePath::Point([5., 1.])
    );
    f.s.undo().unwrap();
    assert_eq!(feature_overrides(&f.s, &layer), held);
    for action in [
        FeatureOverrideResolution::Keep,
        FeatureOverrideResolution::Reset,
    ] {
        f.s.feature_override_resolve(&layer, "B", None, action.clone())
            .unwrap();
        let list = f.s.feature_override_conflicts(&layer).unwrap();
        let entry = list
            .conflicts
            .iter()
            .find(|c| c.scope == "layer" && c.key == "B");
        if action == FeatureOverrideResolution::Keep {
            assert!(entry.is_some_and(|c| c.kept));
        } else {
            assert!(entry.is_none());
        }
        f.s.undo().unwrap();
        assert_eq!(feature_overrides(&f.s, &layer), held);
    }
    // Another refresh now removes B completely. Holding its remaining
    // appearance must not replace or lose its previously accepted nodes.
    next_release["features"]
        .as_array_mut()
        .unwrap()
        .retain(|f| f["id"] != "B");
    serve(
        &server,
        serde_json::to_vec(&next_release).unwrap(),
        "\"v3\"",
    );
    let third_preview = preview(f);
    let outcome =
        f.s.apply_refresh(RefreshApplyRequest {
            review: approved(&third_preview),
            refresh_id: third_preview.refresh_id,
            edits: EditPolicy::TakeTheirs,
            mapping: None,
        })
        .unwrap();
    assert!(outcome.overrides.orphaned.iter().any(|e| e.key == "B"));
    let missing = feature_overrides(&f.s, &layer);
    let b = missing.conflict(crate::FeatureScope::Layer, "B").unwrap();
    assert_eq!(b.reason, FeatureOverrideConflictReason::Orphaned);
    assert_eq!(
        b.feature_override.geometry,
        held.conflict(crate::FeatureScope::Layer, "B")
            .unwrap()
            .feature_override
            .geometry
    );
    f.s.undo().unwrap();
    assert_eq!(feature_overrides(&f.s, &layer), held);
    f.s.redo().unwrap();
    serve(&server, revised(), "\"v4-returned\"");
    let returned_preview = preview(f);
    f.s.apply_refresh(RefreshApplyRequest {
        review: approved(&returned_preview),
        refresh_id: returned_preview.refresh_id,
        edits: EditPolicy::TakeTheirs,
        mapping: None,
    })
    .unwrap();
    let returned_package = f._dir.path().join("returned.bcarto");
    f.s.save_package(&returned_package).unwrap();
    let mut reopened = Session::open_package(&returned_package).unwrap();
    let returned = reopened.feature_geometry_get(&layer, "B", None).unwrap();
    assert_eq!(
        returned.held_reason,
        Some(FeatureOverrideConflictReason::Orphaned)
    );
    assert!(returned.held.is_some());
    let prior = feature_overrides(&reopened, &layer);
    for path in [returned.held.as_ref().map(|g| g.path.clone()), None] {
        let edit = FeatureGeometryEdit {
            path: path.clone(),
            revision: reopened.revision(),
            document_id: returned.document_id.clone(),
            base_hash: returned.base_hash.clone(),
        };
        reopened
            .feature_geometry_edit(&layer, "B", None, edit)
            .unwrap();
        let inspected = reopened.feature_geometry_get(&layer, "B", None).unwrap();
        assert!(inspected.held.is_none() && inspected.held_reason.is_none());
        assert_eq!(inspected.representation.map(|g| g.path), path);
        let current = feature_overrides(&reopened, &layer);
        let kept_appearance = current.conflict(crate::FeatureScope::Layer, "B").unwrap();
        assert!(kept_appearance.feature_override.geometry.is_none());
        assert_eq!(
            kept_appearance.feature_override.fill,
            b.feature_override.fill
        );
        reopened.undo().unwrap();
        assert_eq!(feature_overrides(&reopened, &layer), prior);
    }
}

#[test]
fn refresh_refuses_a_provider_rowid_that_hides_label_identities() {
    let server = FaultServer::start();
    let mut f = fixture(&server);
    let mut doc: Value = serde_json::from_slice(&mutated()).unwrap();
    for feature in doc["features"].as_array_mut().unwrap() {
        feature["properties"]["RowID"] = json!(4);
    }
    serve(&server, serde_json::to_vec(&doc).unwrap(), "\"v2-rowid\"");
    let before = overrides(&f.s, &f.layer);
    let error =
        f.s.run_refresh_preview(&f.layer, JobRequest::default(), options(&f.staging))
            .err()
            .expect("shadowed row IDs cannot support a refresh");
    assert!(error.to_string().contains("rowid field"), "{error}");
    assert_eq!(f.s.staged_refresh_preview(), None);
    assert_eq!(overrides(&f.s, &f.layer), before);
}

#[test]
fn refresh_preserves_provider_fields_named_like_sql_aliases() {
    let server = FaultServer::start();
    let add_key = |bytes: &[u8]| {
        let mut doc: Value = serde_json::from_slice(bytes).unwrap();
        for feature in doc["features"].as_array_mut().unwrap() {
            feature["properties"]["__key"] = json!("original");
        }
        serde_json::to_vec(&doc).unwrap()
    };
    let initial = add_key(&fixtures::read("vector/places-v1.geojson"));
    let mut f = fixture_with_source(&server, Some(initial));
    serve(&server, add_key(&mutated()), "\"v2-key\"");
    f.s.set_column(
        &f.layer,
        "__key",
        "CASE WHEN id = 'D' THEN 'local' ELSE __key END",
    )
    .unwrap();
    let p = preview(&mut f);
    assert!(
        p.analysis
            .fields
            .iter()
            .any(|d| d.column == "__key" && d.local == 1 && d.upstream == 0)
    );
    let result =
        f.s.apply_refresh(RefreshApplyRequest {
            review: approved(&p),
            refresh_id: p.refresh_id,
            edits: EditPolicy::KeepMine,
            mapping: None,
        })
        .unwrap();
    let rows =
        f.s.database()
            .unwrap()
            .query_json(&format!(
                "SELECT __key AS kept FROM \"{}\" WHERE id = 'D'",
                result.table
            ))
            .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&rows[0]).unwrap()["kept"],
        "local"
    );
}

#[test]
fn refresh_review_distinguishes_document_forks_at_the_same_revision() {
    let server = FaultServer::start();
    let mut f = fixture(&server);
    let path = f._dir.path().join("original.bcarto");
    f.s.save_package(&path).unwrap();
    let mut review_fork = || {
        f.s = Session::open_package(&path).unwrap();
        f.s.fork_document_identity();
        unpinned(&mut f.s, &server);
        preview(&mut f)
    };
    let a = review_fork();
    let b = review_fork();
    assert_eq!(a.revision, b.revision);
    assert_eq!(a.layer_id, b.layer_id);
    assert_ne!(a.analysis.review_id, b.analysis.review_id);
}

#[test]
fn refresh_long_conflicts_distinguish_hidden_edits_and_apply_the_full_value() {
    let server = FaultServer::start();
    let name = |suffix| format!("{}private-{suffix}", "山".repeat(256));
    let places = |bytes: &[u8], suffix| {
        let mut doc: Value = serde_json::from_slice(bytes).unwrap();
        let d = doc["features"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|v| v["id"] == "D")
            .unwrap();
        d["properties"]["name"] = json!(name(suffix));
        serde_json::to_vec(&doc).unwrap()
    };
    let initial = places(&fixtures::read("vector/places-v1.geojson"), "A");
    let mut f = fixture_with_source(&server, Some(initial));
    f.s.set_column(
        &f.layer,
        "name",
        &format!("CASE WHEN id = 'D' THEN '{}' ELSE name END", name("B")),
    )
    .unwrap();
    serve(&server, places(&mutated(), "C"), "\"v3\"");
    let p = preview(&mut f);
    assert_eq!(p.analysis.conflict_count, 1);
    let conflict = &p.analysis.conflicts[0];
    for (suffix, preview) in [
        ("A", &conflict.base),
        ("B", &conflict.live),
        ("C", &conflict.candidate),
    ] {
        let fingerprint = crate::catalog_service::sha256_hex(name(suffix).as_bytes());
        let text = preview.as_str().unwrap();
        assert!(text.len() <= 256 && text.contains(&fingerprint));
    }
    let d = p.changed.iter().find(|row| row.key == "D").unwrap();
    assert_eq!(d.attributes[0].live, conflict.live);
    assert_eq!(d.attributes[0].candidate, conflict.candidate);
    assert!(!serde_json::to_string(&p).unwrap().contains("private-"));
    f.s.apply_refresh(RefreshApplyRequest {
        refresh_id: p.refresh_id,
        edits: EditPolicy::KeepMine,
        mapping: None,
        review: Some(RefreshApproval {
            review_id: p.analysis.review_id,
            decisions: vec![RefreshResolution {
                key: "D".into(),
                column: "name".into(),
                choice: EditPolicy::TakeTheirs,
            }],
        }),
    })
    .unwrap();
    assert_eq!(rows_by_key(&f.s, &f.layer)["D"][0], name("C"));
    f.s.undo().unwrap();
    assert_eq!(rows_by_key(&f.s, &f.layer)["D"][0], name("B"));
}

#[test]
fn refresh_field_conflicts_bind_to_the_reviewed_values_and_survive_reopening() {
    let server = FaultServer::start();
    let mut f = fixture(&server);
    f.s.set_column(
        &f.layer,
        "population",
        "CASE WHEN id = 'D' THEN 81 ELSE population END",
    )
    .unwrap();
    let old = rows_by_key(&f.s, &f.layer);
    let mut doc: Value = serde_json::from_slice(&mutated()).unwrap();
    let d = doc["features"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|v| v["id"] == "D")
        .unwrap();
    d["properties"]["population"] = json!(82);
    d["geometry"]["coordinates"] = json!([10.055, 50.052]);
    serve(&server, serde_json::to_vec(&doc).unwrap(), "\"v3\"");
    let p = preview(&mut f);
    assert_eq!(p.analysis.conflict_count, 1);
    let conflict = &p.analysis.conflicts[0];
    assert_eq!(
        (&conflict.key[..], &conflict.column[..]),
        ("D", "population")
    );
    assert_eq!(
        (&conflict.base, &conflict.live, &conflict.candidate),
        (&json!("80"), &json!("81"), &json!("82"))
    );
    let decision = RefreshResolution {
        key: "D".into(),
        column: "population".into(),
        choice: EditPolicy::TakeTheirs,
    };
    let review = RefreshApproval {
        review_id: p.analysis.review_id.clone(),
        decisions: vec![decision.clone()],
    };
    let request = |review| RefreshApplyRequest {
        refresh_id: p.refresh_id.clone(),
        edits: EditPolicy::KeepMine,
        mapping: None,
        review,
    };
    for invalid in [
        None,
        approved(&p),
        Some(RefreshApproval {
            review_id: "different".into(),
            ..review.clone()
        }),
        Some(RefreshApproval {
            decisions: vec![decision.clone(), decision.clone()],
            ..review.clone()
        }),
    ] {
        assert!(f.s.apply_refresh(request(invalid)).is_err());
        assert_eq!(rows_by_key(&f.s, &f.layer), old);
    }
    f.s.apply_refresh(request(Some(review))).unwrap();
    let new = rows_by_key(&f.s, &f.layer);
    assert_eq!(new["D"], json!(["Dunmore Edited", 82, "hamlet", 10.055]));
    f.s.undo().unwrap();
    assert_eq!(rows_by_key(&f.s, &f.layer), old);
    f.s.redo().unwrap();
    let path = f._dir.path().join("resolved.bcarto");
    f.s.save_package(&path).unwrap();
    let opened = Session::open_package(&path).unwrap();
    let history = opened.refresh_history(&f.layer).unwrap().unwrap();
    assert_eq!(history.decisions, [decision]);
    let d = history.records.iter().find(|r| r.key == "D").unwrap();
    assert!(d.previous_geometry.as_deref().unwrap().contains("10.05"));
    assert!(d.current_geometry.as_deref().unwrap().contains("10.055"));
    assert_eq!(
        d.previous_label.as_ref().unwrap().text.as_deref(),
        Some("Dunmore (by hand)")
    );
    assert_eq!(d.previous_label, d.current_label);
    let c = history.records.iter().find(|r| r.key == "C").unwrap();
    assert!(c.previous_label.is_some() && c.current_label.is_none());
    assert_eq!(history.review_id, p.analysis.review_id);
    assert_eq!(rows_by_key(&opened, &f.layer), new);
    assert_eq!(
        overrides(&opened, &f.layer)
            .values()
            .next()
            .unwrap()
            .text
            .as_deref(),
        Some("Dunmore (by hand)")
    );
    let db = opened.database().unwrap();
    for (table, population) in [(&history.previous_table, 81), (&history.current_table, 82)] {
        let row = db
            .query_json(&format!("SELECT population FROM \"{table}\" WHERE id='D'"))
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&row[0]).unwrap()["population"],
            population
        );
    }
    // The new provider rows are the next original, never the merged rows.
    let p2 = preview(&mut f);
    assert_eq!(p2.analysis.conflict_count, 0);
    assert!(
        p2.analysis
            .fields
            .iter()
            .any(|d| d.column == "name" && d.local == 1 && d.upstream == 0)
    );
}
#[test]
fn refresh_without_a_baseline_requires_explicit_acknowledgement() {
    let server = FaultServer::start();
    let mut f = fixture(&server);
    let db = f.s.database().unwrap();
    let row=db.query_json("SELECT table_name FROM duckdb_tables() WHERE starts_with(table_name, '__carto_refresh_base_')").unwrap();
    let name = serde_json::from_str::<Value>(&row[0]).unwrap()["table_name"]
        .as_str()
        .unwrap()
        .to_owned();
    db.alter_table(&name, &format!("DROP TABLE \"{name}\";"))
        .unwrap();
    let p = preview(&mut f);
    assert!(!p.analysis.has_baseline);
    assert_eq!(p.edits.detection, "unknown");
    assert!(
        f.s.apply_refresh(RefreshApplyRequest {
            refresh_id: p.refresh_id.clone(),
            edits: EditPolicy::KeepMine,
            mapping: None,
            review: None
        })
        .is_err()
    );
    let outcome = apply(&mut f, &p);
    assert_eq!(outcome.kept, ["A", "B", "D"]);
}

#[test]
fn refresh_rejects_different_feature_identity_scope_before_requests() {
    let server = FaultServer::start();
    let mut f = fixture(&server);
    let layer = f.s.project.layer_mut(f.layer.parse().unwrap()).unwrap();
    let Some(carto_core::LayerSource::Catalog { snapshot }) = &mut layer.source else {
        panic!("missing source")
    };
    snapshot["feature_key"]["scope"] = json!("unrelated collection");
    let before = f.s.project_json().unwrap();
    let sent = server.requests().len();
    let info = f.s.refresh_review(&f.layer).unwrap();
    assert!(!info.can_compare && info.advice.contains("scope"));
    let result =
        f.s.begin_refresh_preview(&f.layer, JobRequest::default(), options(&f.staging));
    assert!(
        matches!(result, Err(SessionError::Validation(problems)) if problems.iter().any(|p| p.code == "key_changed"))
    );
    assert_eq!(server.requests().len(), sent);
    assert_eq!(f.s.project_json().unwrap(), before);
}

#[test]
fn refresh_changed_terms_and_replaced_descriptor_invalidate_approval() {
    let server = FaultServer::start();
    let mut f = fixture(&server);
    let layer = f.s.project.layer_mut(f.layer.parse().unwrap()).unwrap();
    let Some(carto_core::LayerSource::Catalog { snapshot }) = &mut layer.source else {
        panic!("missing source")
    };
    snapshot["licence"]["name"] = json!("Previous licence");
    let sent = server.requests().len();
    let offline = f.s.refresh_review(&f.layer).unwrap();
    assert_eq!(offline.terms_changed, Some(true));
    assert_eq!(server.requests().len(), sent);
    let p = preview(&mut f);
    assert!(
        p.analysis
            .warnings
            .iter()
            .any(|w| w.contains("Terms or credit changed"))
    );
    let before = f.s.project_json().unwrap();
    f.s.set_catalog_fixture_base_url(Some(&server.base_url()))
        .unwrap();
    assert!(f.s.refresh_review(&f.layer).unwrap().staged.is_none());
    let result = f.s.apply_refresh(RefreshApplyRequest {
        review: approved(&p),
        refresh_id: p.refresh_id.clone(),
        edits: EditPolicy::KeepMine,
        mapping: None,
    });
    assert!(result.is_err());
    assert_eq!(f.s.project_json().unwrap(), before);
}

#[test]
fn refresh_compares_saved_raster_grids_offline_without_overwriting() {
    let server = FaultServer::start();
    let mut f = fixture(&server);
    let mut saved = f.s.layer_source(&f.layer).unwrap().unwrap().snapshot;
    saved.dataset_id = "stac.test-grid".into();
    saved.provider_id = "stac".into();
    let mut ids = Vec::new();
    for (resolution_m, east) in [(10., 10.1), (20., 10.2)] {
        let lonlat = GeographicBounds {
            west: 10.,
            east,
            south: 50.,
            north: 50.1,
        };
        saved.imagery = Some(carto_catalog::ImageryDelivered {
            scenes: vec![],
            priority: Default::default(),
            rule: "test".into(),
            stretch: Default::default(),
            stretch_applied: [[0., 1.]; 3],
            grid: carto_catalog::CompositeGrid {
                crs: "EPSG:32632".into(),
                resolution_m,
                origin: [570000., 5540000.],
                width: 500,
                height: 500,
                lonlat,
            },
            materialisation: "managed".into(),
        });
        let mut layer = carto_core::Layer::raster(
            "Saved grid",
            carto_core::RasterSource::File {
                path: "grid.tif".into(),
                managed: None,
            },
            Default::default(),
        );
        layer.source = Some(carto_core::LayerSource::Catalog {
            snapshot: serde_json::to_value(&saved).unwrap(),
        });
        ids.push(layer.id.to_string());
        f.s.project.layers.push(layer);
    }
    let sent = server.requests().len();
    let before = f.s.project_json().unwrap();
    let review = f.s.refresh_review(&ids[0]).unwrap();
    assert!(review.raster && !review.can_compare);
    assert_eq!(review.versions[0].grid_changed, Some(true));
    assert_eq!(review.versions[0].footprint_changed, Some(true));
    assert!(
        f.s.begin_refresh_preview(&ids[0], JobRequest::default(), options(&f.staging))
            .is_err()
    );
    assert_eq!(server.requests().len(), sent);
    assert_eq!(f.s.project_json().unwrap(), before);
}

#[test]
fn refresh_blocks_permuted_local_identities_even_when_the_key_set_is_unchanged() {
    let server = FaultServer::start();
    let mut f = fixture(&server);
    f.s.set_column(
        &f.layer,
        "id",
        "CASE WHEN id='A' THEN 'B' WHEN id='B' THEN 'A' ELSE id END",
    )
    .unwrap();
    let before = rows_by_key(&f.s, &f.layer);
    let p = preview(&mut f);
    assert!(!p.applicable);
    assert!(
        p.blockers
            .iter()
            .any(|b| b.code == "local_identity_changed")
    );
    assert_eq!(before, rows_by_key(&f.s, &f.layer));
}
