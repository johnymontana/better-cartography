//! The offline rows (#359): `catalog.offline.describe` reads
//! [`Session::offline_readiness`]; `catalog.offline.run` runs
//! [`Session::run_offline_preparation`] inline, as `catalog.acquisition.run`
//! runs its job.

use super::super::registry::{Arguments, Handler, Reply, result_json};
use crate::invoke::Outcome;
use crate::offline::{OfflineState, SourcePinning};
use crate::{AcquisitionOptions, Session, SessionError, Started};

fn describe(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.opt_layer_id("layer_id")?;
    let report = s.offline_readiness(id.as_deref())?;
    let offline = report
        .layers
        .iter()
        .filter(|l| l.state == OfflineState::Offline)
        .count();
    let pinned = report
        .layers
        .iter()
        .filter(|l| matches!(l.source_pinning, SourcePinning::Pinned { .. }))
        .count();
    let summary = format!(
        "{offline} of {} layer(s) offline; {pinned} with every source file pinned",
        report.layers.len()
    );
    Ok(Reply::value(result_json(&report)?, summary))
}

fn run(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.layer_id("layer_id")?;
    let request = super::data::job_request(a);
    if let Some(record) = s.existing_job(&request) {
        let outcome = match (record.state, &record.result) {
            (crate::JobState::Completed, Some(result)) => {
                let mut result = result.clone();
                result["existing"] = serde_json::Value::Bool(true);
                Outcome::Success {
                    revision: s.revision(),
                    result,
                    summary: format!(
                        "Job {} already completed; nothing was pinned again",
                        record.id.as_str()
                    ),
                }
            }
            _ => super::data::existing(s, &record),
        };
        return Ok(Reply::Outcome(outcome));
    }
    let name = s.layer(&id)?.name;
    let outcome = match s.run_offline_preparation(&id, request, AcquisitionOptions::default())? {
        Started::New(outcome) => outcome,
        Started::Existing(record) => {
            return Ok(Reply::Outcome(super::data::existing(s, &record)));
        }
    };
    let bytes: u64 = outcome.pinned.iter().map(|p| p.bytes).sum();
    let mut summary = match outcome.pinned.len() {
        0 => format!("“{name}”: nothing new to pin"),
        n => format!("Prepared “{name}” offline: pinned {n} source file(s), {bytes} bytes"),
    };
    if outcome.already_pinned > 0 {
        summary.push_str(&format!("; {} already pinned", outcome.already_pinned));
    }
    if !outcome.gaps.is_empty() {
        summary.push_str(&format!("; {} not pinnable", outcome.gaps.len()));
    }
    Ok(Reply::Outcome(Outcome::Success {
        revision: s.revision(),
        result: result_json(&outcome)?,
        summary,
    }))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("catalog.offline.describe", describe),
    ("catalog.offline.run", run),
];

#[cfg(test)]
mod tests {
    use carto_catalog::{CredentialRef, FIXTURE_ASSET_PATH};
    use carto_testkit::catalog::server::{FaultServer, Resource};
    use serde_json::json;

    use crate::capabilities::conformance::{
        assert_inspect_matches, assert_reads_every_argument, invoke_approved,
    };
    use crate::capabilities::registry::result_json;
    use crate::capabilities::{Effect, Kind, Prerequisite, find};
    use crate::invoke::{InvokeRequest, Outcome};
    use crate::policy::{Rule, rule_for};
    use crate::{AcquisitionOptions, AreaKind, Bbox, JobRequest, PlanRequest, Session};

    const RUN: &str = "catalog.offline.run";

    /// A lon/lat document with a local layer and a fixture layer added from
    /// the catalog served on `server`; the two layer ids.
    fn session(server: &FaultServer) -> (Session, tempfile::TempDir, String, String) {
        server.set_resource(
            FIXTURE_ASSET_PATH,
            Resource::new(
                carto_testkit::catalog::fixtures::read("vector/places-v1.geojson"),
                "\"v1\"",
                "application/geo+json",
            ),
        );
        let dir = tempfile::tempdir().unwrap();
        let local = dir.path().join("square.geojson");
        std::fs::write(
            &local,
            r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},
            "geometry":{"type":"Polygon","coordinates":[[[9,49],[11,49],[11,51],[9,51],[9,49]]]}}]}"#,
        )
        .unwrap();
        let mut s = Session::new("Offline");
        s.set_crs("EPSG:4326").unwrap();
        let local = s.import_vector(&local, None).unwrap().id;
        s.set_catalog_fixture_base_url(Some(&server.base_url()))
            .unwrap();
        let plan = s
            .catalog_plan(PlanRequest {
                area_rule: Default::default(),
                dataset_id: "fixture.places".into(),
                area: AreaKind::CurrentView {
                    extent: Bbox::new(10.0, 50.0, 10.1, 50.08),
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
            .run_acquisition(
                plan,
                JobRequest::default(),
                AcquisitionOptions {
                    staging_dir: Some(dir.path().to_path_buf()),
                    ..AcquisitionOptions::default()
                },
            )
            .unwrap()
            .into_new()
            .unwrap()
            .layer
            .id;
        s.take_change_events();
        (s, dir, local, added)
    }

    #[test]
    fn catalog_offline_describe_matches_session() {
        let server = FaultServer::start();
        let (mut s, _dir, local, added) = session(&server);
        let requests = server.requests().len();
        let before = s.revision();
        let direct = s.offline_readiness(None).unwrap();
        assert_eq!(direct.layers.len(), 2);
        assert!(direct.ready);
        assert_inspect_matches(
            &mut s,
            "catalog.offline.describe",
            json!({}),
            result_json(&direct).unwrap(),
        );
        let one = s.offline_readiness(Some(&added)).unwrap();
        assert_inspect_matches(
            &mut s,
            "catalog.offline.describe",
            json!({"layer_id": added}),
            result_json(&one).unwrap(),
        );
        assert_reads_every_argument(
            &mut s,
            "catalog.offline.describe",
            json!({"layer_id": local}),
        );
        let Outcome::Success {
            result, summary, ..
        } = s.invoke(InvokeRequest::new(
            "catalog.offline.describe",
            json!({"layer_id": added}),
        ))
        else {
            panic!("describe")
        };
        assert_eq!(result["layers"][0]["state"]["state"], "offline");
        assert_eq!(result["layers"][0]["source_pinning"]["state"], "not_pinned");
        assert_eq!(result["layers"][0]["source_pinning"]["pinnable"], 1);
        assert_eq!(
            summary,
            "1 of 1 layer(s) offline; 0 with every source file pinned"
        );
        let row = find("catalog.offline.describe").unwrap();
        assert_eq!(rule_for(row), Rule::Allow);
        assert!(!row.prerequisites.contains(&Prerequisite::Network));
        assert_eq!(s.revision(), before);
        assert_eq!(server.requests().len(), requests, "nothing was sent");
        // An unknown layer is a missing target.
        let outcome = s.invoke(InvokeRequest::new(
            "catalog.offline.describe",
            json!({"layer_id": "00000000-0000-0000-0000-000000000000"}),
        ));
        let Outcome::ValidationError { errors } = &outcome else {
            panic!("{}", outcome.to_json())
        };
        assert_eq!(
            (errors[0].path.as_str(), errors[0].code.as_str()),
            ("/layer_id", "missing_target")
        );
    }

    #[test]
    fn catalog_offline_run_matches_session() {
        let server = FaultServer::start();
        let (mut direct, _d, _, direct_layer) = session(&server);
        let (mut s, _e, local, added) = session(&server);
        let expected = direct
            .run_offline_preparation(
                &direct_layer,
                JobRequest::default(),
                AcquisitionOptions::default(),
            )
            .unwrap()
            .into_new()
            .unwrap();
        assert_eq!(expected.pinned.len(), 1);
        let before = s.revision();
        let args = json!({"layer_id": added});
        let outcome = invoke_approved(
            &mut s,
            InvokeRequest::new(RUN, args.clone()).with_idempotency_key(Some("pin-1".into())),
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
        assert_eq!(result["pinned"], json!(expected.pinned));
        assert_eq!(result["already_pinned"], 0);
        assert_eq!(result["gaps"], json!([]));
        assert_eq!(result["covered_area"], json!(expected.covered_area));
        assert!(
            summary.starts_with("Prepared “Fixture Places” offline: pinned 1 source file(s)"),
            "{summary}"
        );
        assert_eq!(s.undo_label(), Some("Prepare “Fixture Places” Offline"));
        let job = s.job_record(result["job_id"].as_str().unwrap()).unwrap();
        assert_eq!(job.state, crate::JobState::Completed);
        assert_eq!(job.label, "Preparing “Fixture Places” offline");
        assert_eq!(job.result.unwrap()["pinned"], result["pinned"]);
        // A replayed key returns the recorded job and sends nothing.
        let requests = server.requests().len();
        let replay = invoke_approved(
            &mut s,
            InvokeRequest::new(RUN, args.clone()).with_idempotency_key(Some("pin-1".into())),
        );
        let Outcome::Success { result: again, .. } = replay else {
            panic!("{}", replay.to_json())
        };
        assert_eq!(again["job_id"], result["job_id"]);
        assert_eq!(again["existing"], true);
        assert_eq!(server.requests().len(), requests);
        // Again without a key: nothing new to pin, no request, no commit.
        let revision = s.revision();
        let outcome = invoke_approved(&mut s, InvokeRequest::new(RUN, args));
        let Outcome::Success {
            result, summary, ..
        } = outcome
        else {
            panic!("{}", outcome.to_json())
        };
        assert_eq!(result["pinned"], json!([]));
        assert_eq!(result["already_pinned"], 1);
        assert_eq!(
            summary,
            "“Fixture Places”: nothing new to pin; 1 already pinned"
        );
        assert_eq!(s.revision(), revision);
        assert_eq!(server.requests().len(), requests);
        // A layer without a catalog source is refused, with its readiness.
        let outcome = invoke_approved(&mut s, InvokeRequest::new(RUN, json!({"layer_id": local})));
        let Outcome::ValidationError { errors } = &outcome else {
            panic!("{}", outcome.to_json())
        };
        assert_eq!(
            (errors[0].path.as_str(), errors[0].code.as_str()),
            ("/layer_id", "unsupported")
        );
        assert!(
            errors[0].message.contains("already in the project"),
            "{}",
            errors[0].message
        );
        assert_reads_every_argument(&mut s, RUN, json!({"layer_id": local}));
    }

    #[test]
    fn catalog_offline_run_is_a_download_job_the_policy_gates() {
        let row = find(RUN).unwrap();
        assert_eq!(row.kind, Kind::Job);
        assert_eq!(row.effect, Effect::Download);
        assert!(row.cancellable && row.undoable);
        assert!(row.prerequisites.contains(&Prerequisite::Network));
        assert_eq!(
            rule_for(row),
            Rule::Approve {
                reason_code: "policy.download"
            }
        );
        // Without approval: staged, nothing sent, nothing pinned.
        let server = FaultServer::start();
        let (mut s, _d, _, added) = session(&server);
        let requests = server.requests().len();
        let before = s.revision();
        let outcome = s.invoke(InvokeRequest::new(RUN, json!({"layer_id": added})));
        assert!(
            matches!(outcome, Outcome::NeedsApproval { .. }),
            "{}",
            outcome.to_json()
        );
        assert_eq!(server.requests().len(), requests);
        assert_eq!(s.revision(), before);
        assert!(
            !s.job_list()
                .iter()
                .any(|j| j.operation_id.as_deref() == Some(RUN))
        );
        // Remote terrain is #318's terrain.offline.run, a download job too.
        let terrain = find("terrain.offline.run").unwrap();
        assert_eq!(
            terrain.availability,
            crate::capabilities::Availability::Implemented
        );
        assert_eq!(terrain.effect, Effect::Download);
        // Retouch stays unavailable until #317.
        assert!(matches!(
            find("terrain.retouch.apply").unwrap().availability,
            crate::capabilities::Availability::Unavailable { .. }
        ));
    }
}
