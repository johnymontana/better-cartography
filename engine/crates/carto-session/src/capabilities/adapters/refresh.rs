//! The catalog refresh rows (#360): `catalog.refresh.preview` runs
//! `Session::run_refresh_preview` inline (as `catalog.acquisition.run`
//! runs its job: Stop and `Engine.cancel_job` reach it through the
//! registry), and `catalog.refresh.apply` applies the staged preview or,
//! without a `refresh_id`, previews and applies in one step.

use super::super::registry::{Arguments, Handler, Reply, result_json};
use crate::invoke::Outcome;
use crate::jobs::{JobRecord, JobState};
use crate::{
    AcquisitionOptions, EditPolicy, RefreshApplyRequest, RefreshMappingChoice, Session,
    SessionError, Started,
};

/// A retried `catalog.refresh.apply` key: the recorded job's truth. Only a
/// completed job whose result is a `RefreshOutcome` (it names the new
/// `table` and `snapshot`) applied anything; a completed job without one
/// was a preview, so nothing was applied under this key. A failed job
/// (the apply was refused) or a cancelled one is reported as such.
fn replayed(s: &Session, record: &JobRecord) -> Outcome {
    let applied = record
        .result
        .as_ref()
        .filter(|r| r.get("table").is_some() && r.get("snapshot").is_some());
    match (record.state, applied) {
        (JobState::Completed, Some(result)) => {
            let mut result = result.clone();
            result["existing"] = serde_json::Value::Bool(true);
            Outcome::Success {
                revision: s.revision(),
                result,
                summary: format!(
                    "Job {} already applied this refresh; nothing was downloaded or applied again",
                    record.id.as_str()
                ),
            }
        }
        (JobState::Completed, None) => Outcome::problem(
            "/layer_id",
            "stale_preview",
            format!(
                "job {} with this idempotency key only previewed the refresh; nothing was \
                 applied. Apply its preview with a refresh_id, or use a new key",
                record.id.as_str()
            ),
        ),
        _ => super::data::existing(s, record),
    }
}

/// A refusal of the contract's: a terrain or raster layer is unavailable
/// until M3.5 #318; the rest are the session's validation problems.
fn refusal(error: SessionError) -> Result<Reply, SessionError> {
    if let SessionError::Validation(problems) = &error
        && problems.first().is_some_and(|p| p.code == "unavailable")
    {
        return Ok(Reply::Outcome(Outcome::Unavailable {
            state: "unavailable".into(),
            owner: None,
            milestone: Some("M3.5 #318".into()),
        }));
    }
    Err(error)
}

fn preview(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let layer_id = a.layer_id("layer_id")?;
    let request = super::data::job_request(a);
    if let Some(reply) = super::data::retried(s, &request) {
        return Ok(reply);
    }
    let preview = match s.run_refresh_preview(&layer_id, request, AcquisitionOptions::default()) {
        Ok(Started::New(preview)) => preview,
        Ok(Started::Existing(record)) => {
            return Ok(Reply::Outcome(super::data::existing(s, &record)));
        }
        Err(error) => return refusal(error),
    };
    let c = &preview.counts;
    let summary = format!(
        "Refresh preview for “{}”: {} added, {} removed, {} changed, {} unchanged; {}",
        preview.layer_name,
        c.added,
        c.removed,
        c.changed,
        c.unchanged,
        if preview.applicable {
            "nothing changed yet; apply it with catalog.refresh.apply and this refresh_id"
        } else {
            "it cannot be applied as proposed (see blockers)"
        }
    );
    Ok(Reply::value(result_json(&preview)?, summary))
}

fn apply(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let layer_id = a.layer_id("layer_id")?;
    let refresh_id = a.opt_str("refresh_id")?;
    let edits = match a.opt_str("edits")?.as_deref() {
        None | Some("keep_mine") => EditPolicy::KeepMine,
        Some("take_theirs") => EditPolicy::TakeTheirs,
        Some(other) => {
            return Err(a.refuse(
                "edits",
                "enum",
                format!("edits is keep_mine or take_theirs, not {other}"),
            ));
        }
    };
    let mapping: Option<Vec<RefreshMappingChoice>> = a.opt("mapping")?;
    let request = super::data::job_request(a);
    let apply = RefreshApplyRequest {
        review: a.opt("review")?,
        refresh_id: refresh_id.clone().unwrap_or_default(),
        edits,
        mapping,
    };
    let outcome = match refresh_id {
        Some(_) => {
            let staged = s.staged_refresh_preview().map(|p| p.layer_id.clone());
            if staged.as_deref() != Some(layer_id.as_str()) {
                return Ok(Reply::Outcome(Outcome::problem(
                    "/refresh_id",
                    "stale_preview",
                    "no staged refresh preview of this layer has this id; preview again",
                )));
            }
            match s.apply_refresh(apply) {
                Ok(outcome) => outcome,
                Err(error) => return refusal(error),
            }
        }
        None => {
            if let Some(record) = s.existing_job(&request) {
                return Ok(Reply::Outcome(replayed(s, &record)));
            }
            match s.run_refresh(&layer_id, apply, request, AcquisitionOptions::default()) {
                Ok(Started::New(outcome)) => outcome,
                Ok(Started::Existing(record)) => {
                    return Ok(Reply::Outcome(replayed(s, &record)));
                }
                Err(error) => return refusal(error),
            }
        }
    };
    let name = s.layer(&outcome.layer_id)?.name;
    let summary = format!(
        "Refreshed “{name}” from {} {} (was {}): {} added, {} removed, {} changed; kept your \
         values for {} features",
        outcome.snapshot.provider_id,
        outcome.snapshot.release.id,
        outcome.previous_release.id,
        outcome.counts.added,
        outcome.counts.removed,
        outcome.counts.changed,
        outcome.kept.len()
    );
    Ok(Reply::Outcome(Outcome::Success {
        revision: s.revision(),
        result: result_json(&outcome)?,
        summary,
    }))
}

fn review(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let report = s.refresh_review(&a.layer_id("layer_id")?)?;
    let summary = if let Some(diff) = &report.staged {
        format!(
            "{} changed fields, {} unresolved conflicts. {}",
            diff.fields.len(),
            diff.conflicts,
            report.advice
        )
    } else {
        report.advice.clone()
    };
    Ok(Reply::value(result_json(&report)?, summary))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("catalog.refresh_review.get", review),
    ("catalog.refresh.preview", preview),
    ("catalog.refresh.apply", apply),
];

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use carto_catalog::{
        Catalog, CredentialRef, FIXTURE_ASSET_PATH, FixtureProvider, ResolvedAsset,
    };
    use carto_testkit::catalog::server::{FaultServer, Resource};
    use serde_json::{Value, json};

    use crate::capabilities::conformance::{assert_reads_every_argument, invoke_approved};
    use crate::capabilities::registry::result_json;
    use crate::capabilities::{Effect, Kind, Prerequisite, find};
    use crate::invoke::{InvokeRequest, Outcome};
    use crate::policy::{Rule, rule_for};
    use crate::{AcquisitionOptions, AreaKind, Bbox, JobRequest, PlanRequest, Session};

    const PREVIEW: &str = "catalog.refresh.preview";
    const APPLY: &str = "catalog.refresh.apply";

    fn serve(server: &FaultServer, bytes: Vec<u8>, etag: &str) {
        server.set_resource(
            FIXTURE_ASSET_PATH,
            Resource::new(bytes, etag, "application/geo+json"),
        );
    }

    /// v1 with C removed and A's population changed.
    fn changed() -> Vec<u8> {
        let mut doc: Value = serde_json::from_slice(&carto_testkit::catalog::fixtures::read(
            "vector/places-v1.geojson",
        ))
        .unwrap();
        let features = doc["features"].as_array_mut().unwrap();
        features.retain(|f| f["id"] != "C");
        for f in features.iter_mut().filter(|f| f["id"] == "A") {
            f["properties"]["population"] = json!(1300);
        }
        serde_json::to_vec(&doc).unwrap()
    }

    /// A lon/lat document with a local layer and Fixture Places added from
    /// v1, then the unpinned v1 serving `changed()`; the two layer ids.
    fn session(server: &FaultServer) -> (Session, tempfile::TempDir, String, String) {
        serve(
            server,
            carto_testkit::catalog::fixtures::read("vector/places-v1.geojson"),
            "\"v1\"",
        );
        let dir = tempfile::tempdir().unwrap();
        let local = dir.path().join("square.geojson");
        std::fs::write(
            &local,
            r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},
            "geometry":{"type":"Polygon","coordinates":[[[9,49],[11,49],[11,51],[9,51],[9,49]]]}}]}"#,
        )
        .unwrap();
        let mut s = Session::new("Refresh");
        s.set_crs("EPSG:4326").unwrap();
        let local = s.import_vector(&local, None).unwrap().id;
        s.set_catalog_fixture_base_url(Some(&server.base_url()))
            .unwrap();
        let plan = s
            .catalog_plan(PlanRequest {
                area_rule: Default::default(),
                dataset_id: "fixture.places".into(),
                area: AreaKind::CurrentView {
                    extent: Bbox::new(10.0, 50.0, 10.06, 50.065),
                },
                clip: true,
                layer_name: None,
                credential: CredentialRef::None,
                zoom: None,
                service_options: None,
                ogc_imagery: None,
            })
            .unwrap();
        let added = s
            .run_acquisition(plan, JobRequest::default(), AcquisitionOptions::default())
            .unwrap()
            .into_new()
            .unwrap()
            .layer
            .id;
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
        serve(server, changed(), "\"v2\"");
        s.take_change_events();
        (s, dir, local, added)
    }

    fn problem(outcome: &Outcome) -> (&str, &str) {
        let Outcome::ValidationError { errors } = outcome else {
            panic!("{}", outcome.to_json())
        };
        (errors[0].path.as_str(), errors[0].code.as_str())
    }

    /// The preview without its per-run ids.
    fn comparable(mut v: Value) -> Value {
        v["analysis"]["review_id"] = Value::Null;
        for key in ["refresh_id", "job_id"] {
            v.as_object_mut().unwrap().remove(key);
        }
        v
    }

    #[test]
    fn catalog_refresh_review_is_offline_and_excludes_local_values() {
        let server = FaultServer::start();
        let (mut s, _d, local, layer) = session(&server);
        let id = "catalog.refresh_review.get";
        let call = || InvokeRequest::new(id, json!({"layer_id":layer}));
        let start = server.requests().len();
        let Outcome::Success { result, .. } = s.invoke(call()) else {
            panic!("offline inspection")
        };
        assert_eq!(result["has_baseline"], true);
        assert!(result["staged"].is_null());
        assert_eq!(
            problem(&s.invoke(InvokeRequest::new(id, json!({"layer_id":local})))),
            ("/layer_id", "no_source")
        );
        assert_eq!(server.requests().len(), start);
        s.set_column(
            &layer,
            "population",
            "CASE WHEN id='A' THEN 456789 ELSE population END",
        )
        .unwrap();
        let p = s
            .run_refresh_preview(&layer, JobRequest::default(), AcquisitionOptions::default())
            .unwrap()
            .into_new()
            .unwrap();
        let requests = server.requests().len();
        let Outcome::Success { result, .. } = s.invoke(call()) else {
            panic!("offline inspection")
        };
        assert_eq!(result["revision"], s.revision());
        assert_eq!(result["staged"]["review_id"], p.analysis.review_id);
        assert_eq!(result["staged"]["conflicts"], 1);
        assert_eq!(result["staged"]["fields"][0]["column"], "population");
        assert!(!result.to_string().contains("456789"));
        assert!(!result.to_string().contains(FIXTURE_ASSET_PATH));
        s.set_column(&layer, "population", "population + 1")
            .unwrap();
        let Outcome::Success { result, .. } = s.invoke(call()) else {
            panic!("stale diff")
        };
        assert!(result["staged"].is_null());
        assert_eq!(server.requests().len(), requests);
        assert_reads_every_argument(&mut s, id, json!({"layer_id":layer}));
    }

    #[test]
    fn catalog_refresh_preview_matches_session() {
        let server = FaultServer::start();
        let (mut direct, _d, _, added) = session(&server);
        let expected = direct
            .run_refresh_preview(&added, JobRequest::default(), AcquisitionOptions::default())
            .unwrap()
            .into_new()
            .unwrap();
        let (mut s, _e, local, added) = session(&server);
        let before = s.revision();
        let outcome = invoke_approved(
            &mut s,
            InvokeRequest::new(PREVIEW, json!({"layer_id": added})),
        );
        let Outcome::Success {
            revision,
            result,
            summary,
        } = outcome
        else {
            panic!("{}", outcome.to_json())
        };
        assert_eq!(revision, before, "a preview commits nothing");
        let mut expected = result_json(&expected).unwrap();
        expected["layer_id"] = json!(added);
        assert_eq!(comparable(result.clone()), comparable(expected));
        assert_eq!(
            summary,
            "Refresh preview for “Fixture Places”: 0 added, 1 removed, 1 changed, 2 unchanged; \
             nothing changed yet; apply it with catalog.refresh.apply and this refresh_id"
        );
        assert_eq!(
            s.staged_refresh_preview().unwrap().refresh_id,
            result["refresh_id"]
        );
        // A local layer has no source; an unknown one is missing.
        let outcome = invoke_approved(
            &mut s,
            InvokeRequest::new(PREVIEW, json!({"layer_id": local})),
        );
        assert_eq!(problem(&outcome), ("/layer_id", "no_source"));
        assert_reads_every_argument(&mut s, PREVIEW, json!({"layer_id": added}));
    }

    #[test]
    fn catalog_refresh_apply_matches_session() {
        let server = FaultServer::start();
        let (mut direct, _d, _, direct_layer) = session(&server);
        let expected = direct
            .run_refresh(
                &direct_layer,
                crate::RefreshApplyRequest {
                    review: None,
                    refresh_id: String::new(),
                    edits: crate::EditPolicy::KeepMine,
                    mapping: None,
                },
                JobRequest::default(),
                AcquisitionOptions::default(),
            )
            .unwrap()
            .into_new()
            .unwrap();
        let (mut s, _e, _, added) = session(&server);
        let Outcome::Success { result: p, .. } = invoke_approved(
            &mut s,
            InvokeRequest::new(PREVIEW, json!({"layer_id": added})),
        ) else {
            panic!("a preview")
        };
        let before = s.revision();
        let outcome = invoke_approved(
            &mut s,
            InvokeRequest::new(
                APPLY,
                json!({"layer_id": added, "refresh_id": p["refresh_id"], "edits": "keep_mine",
                       "mapping": []}),
            ),
        );
        let Outcome::Success {
            revision,
            result,
            summary,
        } = outcome
        else {
            panic!("{}", outcome.to_json())
        };
        assert_eq!(revision, before + 1, "one commit");
        assert_eq!(s.undo_label(), Some("Refresh “Fixture Places”"));
        assert_eq!(result["kept"], json!([]));
        assert_eq!(result["counts"], result_json(&expected.counts).unwrap());
        assert_eq!(result["kept"], result_json(&expected.kept).unwrap());
        assert_eq!(
            result["snapshot"]["transformations"]
                .as_array()
                .unwrap()
                .len(),
            expected.snapshot.transformations.len()
        );
        assert!(summary.starts_with("Refreshed “Fixture Places” from fixture v1 (was v1)"));
        // Applied once: the id is no longer staged.
        let outcome = invoke_approved(
            &mut s,
            InvokeRequest::new(
                APPLY,
                json!({"layer_id": added, "refresh_id": p["refresh_id"]}),
            ),
        );
        assert_eq!(problem(&outcome), ("/refresh_id", "stale_preview"));
        // Without a refresh_id: preview and apply in one step.
        let outcome = invoke_approved(
            &mut s,
            InvokeRequest::new(APPLY, json!({"layer_id": added, "edits": "take_theirs"})),
        );
        assert!(
            matches!(outcome, Outcome::Success { .. }),
            "{}",
            outcome.to_json()
        );
        assert_reads_every_argument(
            &mut s,
            APPLY,
            json!({"layer_id": added, "refresh_id": "x", "edits": "keep_mine", "mapping": [], "review":{"review_id":"x"}}),
        );
    }

    #[test]
    fn catalog_refresh_apply_refuses_stale_and_missing_columns() {
        let server = FaultServer::start();
        let (mut s, _d, _, added) = session(&server);
        let Outcome::Success { result: p, .. } = invoke_approved(
            &mut s,
            InvokeRequest::new(PREVIEW, json!({"layer_id": added})),
        ) else {
            panic!("a preview")
        };
        s.set_column(&added, "population", "population + 1")
            .unwrap();
        let before = s.project_json().unwrap();
        let outcome = invoke_approved(
            &mut s,
            InvokeRequest::new(
                APPLY,
                json!({"layer_id": added, "refresh_id": p["refresh_id"]}),
            ),
        );
        assert_eq!(problem(&outcome), ("/layer_id", "stale"));
        assert_eq!(s.project_json().unwrap(), before);
        // A release without `class`, which the style's filter names.
        let mut style: carto_core::VectorStyle =
            serde_json::from_str(&s.style_json(&added).unwrap()).unwrap();
        style.rules[0].filter = Some("\"class\" <> 'hamlet'".into());
        s.set_style(&added, style).unwrap();
        let mut doc: Value = serde_json::from_slice(&changed()).unwrap();
        for f in doc["features"].as_array_mut().unwrap() {
            f["properties"].as_object_mut().unwrap().remove("class");
        }
        serve(&server, serde_json::to_vec(&doc).unwrap(), "\"v3\"");
        let Outcome::Success { result: p, .. } = invoke_approved(
            &mut s,
            InvokeRequest::new(PREVIEW, json!({"layer_id": added})),
        ) else {
            panic!("a preview")
        };
        assert_eq!(p["applicable"], false);
        assert_eq!(p["blockers"][0]["code"], "missing_columns");
        let before = s.project_json().unwrap();
        let outcome = invoke_approved(
            &mut s,
            InvokeRequest::new(
                APPLY,
                json!({"layer_id": added, "refresh_id": p["refresh_id"]}),
            ),
        );
        assert_eq!(problem(&outcome), ("/mapping", "missing_columns"));
        assert_eq!(s.project_json().unwrap(), before);
        // A raster or terrain layer with a catalog source is M3.5 #318's.
        let mut project = s.project().clone();
        let source = project
            .layer(added.parse().unwrap())
            .unwrap()
            .source
            .clone();
        let mut raster = carto_core::Layer::raster(
            "Relief",
            carto_core::RasterSource::File {
                path: "/nonexistent/relief.tif".into(),
                managed: None,
            },
            carto_core::RasterStyle::default(),
        );
        raster.source = source;
        let raster_id = raster.id.to_string();
        project.layers.push(raster);
        s.load_project_json(&serde_json::to_string(&project).unwrap())
            .unwrap();
        let requests = server.requests().len();
        let outcome = invoke_approved(
            &mut s,
            InvokeRequest::new(PREVIEW, json!({"layer_id": raster_id})),
        );
        assert_eq!(
            outcome,
            Outcome::Unavailable {
                state: "unavailable".into(),
                owner: None,
                milestone: Some("M3.5 #318".into()),
            }
        );
        assert_eq!(server.requests().len(), requests, "nothing was sent");
    }

    #[test]
    fn catalog_refresh_apply_retried_after_a_refusal_reports_the_refusal() {
        let server = FaultServer::start();
        let (mut s, _d, _, added) = session(&server);
        // A release without `class`, which the style's filter names: the
        // one-step apply is refused with missing_columns.
        let mut style: carto_core::VectorStyle =
            serde_json::from_str(&s.style_json(&added).unwrap()).unwrap();
        style.rules[0].filter = Some("\"class\" <> 'hamlet'".into());
        s.set_style(&added, style).unwrap();
        let mut doc: Value = serde_json::from_slice(&changed()).unwrap();
        for f in doc["features"].as_array_mut().unwrap() {
            f["properties"].as_object_mut().unwrap().remove("class");
        }
        serve(&server, serde_json::to_vec(&doc).unwrap(), "\"v3\"");
        let before = s.project_json().unwrap();
        let call = || {
            InvokeRequest::new(APPLY, json!({"layer_id": added}))
                .with_idempotency_key(Some("refresh-1".into()))
        };
        let outcome = invoke_approved(&mut s, call());
        assert_eq!(problem(&outcome), ("/mapping", "missing_columns"));
        assert_eq!(s.project_json().unwrap(), before);
        let record = s.existing_job(&JobRequest {
            idempotency_key: Some("refresh-1".into()),
            label: None,
        });
        assert_eq!(record.unwrap().state, crate::JobState::Failed);
        // The retry is not reported as done, and nothing is sent again.
        let requests = server.requests().len();
        let outcome = invoke_approved(&mut s, call());
        let Outcome::Failed { message } = &outcome else {
            panic!("{}", outcome.to_json())
        };
        assert!(message.contains("already failed"), "{message}");
        assert!(message.contains("class"), "{message}");
        assert_eq!(server.requests().len(), requests, "nothing was sent");
        assert_eq!(s.project_json().unwrap(), before);
        // A key that only previewed is not an apply either.
        let outcome = invoke_approved(
            &mut s,
            InvokeRequest::new(PREVIEW, json!({"layer_id": added}))
                .with_idempotency_key(Some("preview-1".into())),
        );
        assert!(matches!(outcome, Outcome::Success { .. }));
        let outcome = invoke_approved(
            &mut s,
            InvokeRequest::new(APPLY, json!({"layer_id": added}))
                .with_idempotency_key(Some("preview-1".into())),
        );
        assert_eq!(problem(&outcome), ("/layer_id", "stale_preview"));
        assert_eq!(s.project_json().unwrap(), before);
    }

    #[test]
    fn catalog_refresh_apply_retried_after_success_replays_the_outcome() {
        let server = FaultServer::start();
        let (mut s, _d, _, added) = session(&server);
        let call = || {
            InvokeRequest::new(APPLY, json!({"layer_id": added}))
                .with_idempotency_key(Some("refresh-ok".into()))
        };
        let Outcome::Success { result: first, .. } = invoke_approved(&mut s, call()) else {
            panic!("an apply")
        };
        let revision = s.revision();
        let requests = server.requests().len();
        let outcome = invoke_approved(&mut s, call());
        let Outcome::Success {
            revision: again,
            result,
            ..
        } = outcome
        else {
            panic!("{}", outcome.to_json())
        };
        assert_eq!(again, revision, "applied once");
        assert_eq!(result["existing"], true);
        assert_eq!(result["table"], first["table"]);
        assert_eq!(result["kept"], first["kept"]);
        assert_eq!(server.requests().len(), requests, "nothing was sent");
    }

    #[test]
    fn catalog_refresh_rows_are_download_jobs_the_policy_gates() {
        for id in [PREVIEW, APPLY] {
            let row = find(id).unwrap();
            assert_eq!(row.kind, Kind::Job, "{id}");
            assert_eq!(row.effect, Effect::Download, "{id}");
            assert!(row.cancellable, "{id}");
            assert!(row.prerequisites.contains(&Prerequisite::Network), "{id}");
            assert!(
                row.prerequisites.contains(&Prerequisite::VectorLayer),
                "{id}"
            );
            assert_eq!(
                rule_for(row),
                Rule::Approve {
                    reason_code: "policy.download"
                },
                "{id}"
            );
        }
        assert!(!find(PREVIEW).unwrap().undoable);
        assert!(find(APPLY).unwrap().undoable);
        assert!(
            find(APPLY)
                .unwrap()
                .prerequisites
                .contains(&Prerequisite::Unlocked)
        );
        // Without approval: staged, nothing sent, nothing changed.
        let server = FaultServer::start();
        let (mut s, _d, _, added) = session(&server);
        let requests = server.requests().len();
        let before = s.project_json().unwrap();
        for (id, args) in [
            (PREVIEW, json!({"layer_id": added})),
            (APPLY, json!({"layer_id": added})),
        ] {
            let outcome = s.invoke(InvokeRequest::new(id, args));
            assert!(
                matches!(outcome, Outcome::NeedsApproval { .. }),
                "{id}: {}",
                outcome.to_json()
            );
        }
        assert_eq!(server.requests().len(), requests, "nothing was sent");
        assert_eq!(s.project_json().unwrap(), before);
    }
}
