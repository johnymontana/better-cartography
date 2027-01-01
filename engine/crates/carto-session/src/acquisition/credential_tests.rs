//! Keyed providers (#338) against the #335 loopback fault server: the
//! bearer token reaches only the descriptor's host, a refused key is a
//! sign-in failure distinct from a quota one, an unconnected profile is
//! refused before any request, and the secret appears in no plan, snapshot,
//! job record, journal, project file, capability result, debug text or log
//! line. No public network.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use carto_catalog::{FIXTURE_ASSET_PATH, FIXTURE_KEYED_ASSET_PATH, FIXTURE_KEYED_DATASET_ID};
use carto_testkit::catalog::fixtures;
use carto_testkit::catalog::redact::{REDACTED, assert_absent};
use carto_testkit::catalog::server::{Fault, FaultServer, Resource};

use super::runner::authority_matches;
use super::*;
use crate::{
    AreaKind, Bbox, ConnectionProfile, InvokeRequest, JobState, MemoryCredentialStore, Outcome,
    PlanRequest, Secret,
};

/// Deterministic and never a real key.
const SECRET: &str = "fixture-key-338-0b9c2f7e41d5";
const VIEW: [f64; 4] = [10.0, 50.0, 10.1, 50.08];

fn places() -> Resource {
    Resource::new(
        fixtures::read("vector/places-v1.geojson"),
        "\"v1\"",
        "application/geo+json",
    )
}

/// The keyed route answers only with the bearer token, then `then`.
fn require_key(server: &FaultServer, then: Fault) {
    server.register_secret(SECRET);
    server.script(
        FIXTURE_KEYED_ASSET_PATH,
        vec![Fault::RequireBearer {
            token: SECRET.into(),
            then: Box::new(then),
        }],
    );
}

fn store(connected: bool) -> Arc<MemoryCredentialStore> {
    let store = Arc::new(MemoryCredentialStore::default());
    if connected {
        store
            .set(
                ConnectionProfile {
                    profile_id: "fixture".into(),
                    provider_profile: "fixture".into(),
                },
                Secret::new(SECRET.into()).unwrap(),
            )
            .unwrap();
    }
    store
}

/// A lon/lat map with one local layer, planning from the fixture pack on
/// `server`, its profiles from `store`.
fn session(
    server: &FaultServer,
    store: Arc<MemoryCredentialStore>,
) -> (Session, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let local = dir.path().join("square.geojson");
    std::fs::write(
        &local,
        r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"n":1},
        "geometry":{"type":"Polygon","coordinates":[[[9,49],[11,49],[11,51],[9,51],[9,49]]]}}]}"#,
    )
    .unwrap();
    let mut s = Session::new("Keyed");
    s.set_crs("EPSG:4326").unwrap();
    s.import_vector(&local, None).unwrap();
    s.set_catalog_fixture_base_url(Some(&server.base_url()))
        .unwrap();
    s.set_credential_store(Some(store));
    s.take_change_events();
    (s, dir)
}

fn request(credential: CredentialRef) -> PlanRequest {
    PlanRequest {
        area_rule: Default::default(),
        dataset_id: FIXTURE_KEYED_DATASET_ID.into(),
        area: AreaKind::CurrentView {
            extent: Bbox::new(VIEW[0], VIEW[1], VIEW[2], VIEW[3]),
        },
        clip: true,
        layer_name: None,
        credential,
        zoom: None,
        service_options: None,
        ogc_imagery: None,
    }
}

fn run(s: &mut Session, plan: AcquisitionPlan) -> Result<AcquisitionOutcome, SessionError> {
    let staging = tempfile::tempdir().unwrap();
    let options = AcquisitionOptions {
        staging_dir: Some(staging.path().to_path_buf()),
        ..AcquisitionOptions::default()
    };
    s.run_acquisition(plan, JobRequest::default(), options)?
        .into_new()
}

fn layer_count(s: &Session) -> usize {
    s.list_layers().len()
}

fn acquisition_jobs(s: &Session) -> Vec<crate::JobRecord> {
    s.job_list()
        .into_iter()
        .filter(|j| j.operation_id.as_deref() == Some(ACQUISITION_OPERATION))
        .collect()
}

fn failure(error: SessionError) -> AcquisitionFailure {
    match error {
        SessionError::Acquisition(f) => f,
        other => panic!("not an acquisition failure: {other}"),
    }
}

/// Every file under `dir`, read as (lossy) text.
fn files_text(dir: &Path) -> String {
    let mut out = String::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else {
            continue;
        };
        for entry in entries {
            let path: PathBuf = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else if let Ok(bytes) = std::fs::read(&path) {
                out.push_str(&String::from_utf8_lossy(&bytes));
                out.push('\n');
            }
        }
    }
    out
}

#[test]
fn bearer_for_matches_only_the_declared_authority() {
    let host = "data.example.org";
    assert!(authority_matches("https://data.example.org/a?b=c", host));
    assert!(authority_matches("https://DATA.example.org/a", host));
    assert!(authority_matches("https://data.example.org:443/a", host));
    assert!(authority_matches(
        "https://data.example.org:8443/a",
        "data.example.org:8443"
    ));
    for other in [
        "http://data.example.org/a",
        "https://data.example.org.evil.test/a",
        "https://evil.test/data.example.org",
        "https://user@data.example.org/a",
        "https://data.example.org:8443/a",
        "ftp://data.example.org/a",
        "not a url",
    ] {
        assert!(!authority_matches(other, host), "{other}");
    }
    assert!(!authority_matches("https://data.example.org/a", ""));
    // Plain http only to loopback, with the port it was declared with.
    assert!(authority_matches(
        "http://127.0.0.1:8765/a",
        "127.0.0.1:8765"
    ));
    assert!(authority_matches(
        "http://localhost:8765/a",
        "localhost:8765"
    ));
    assert!(authority_matches("http://[::1]:8765/a", "[::1]:8765"));
    assert!(!authority_matches(
        "http://127.0.0.1:8766/a",
        "127.0.0.1:8765"
    ));
    assert!(!authority_matches(
        "http://10.0.0.1:8765/a",
        "10.0.0.1:8765"
    ));
}

#[test]
fn signed_add_rechecks_the_reviewed_area_before_sending() {
    let server = FaultServer::start();
    require_key(&server, Fault::Ok(places()));
    let (mut s, _dir) = session(&server, store(true));
    let mut plan = s.catalog_plan(request(CredentialRef::None)).unwrap();
    assert!(plan.transfer.as_ref().unwrap().checkpoint_budget.is_none());
    plan.area.bounds.east += 0.01;
    plan.plan_id = plan.expected_id();
    let sent = server.requests().len();
    let revision = s.revision();
    let layers = s.list_layers().len();
    let result = run(&mut s, plan);
    assert_eq!(server.requests().len(), sent);
    assert!(matches!(result, Err(SessionError::Validation(ref problems))
        if problems[0].path == "/plan/area" && problems[0].code == "stale"));
    assert_eq!(s.revision(), revision);
    assert_eq!(s.list_layers().len(), layers);
}

#[test]
fn profile_add_proves_delivery_without_writing_a_checkpoint() {
    let server = FaultServer::start();
    require_key(&server, Fault::Ok(places()));
    let profiles = store(true);
    let (mut s, _dir) = session(&server, profiles.clone());
    let journal = tempfile::tempdir().unwrap();
    s.set_job_journal_directory(Some(journal.path().to_path_buf()));
    let plan = s.catalog_plan(request(CredentialRef::None)).unwrap();
    let id = plan.plan_id.clone();
    assert!(plan.transfer.as_ref().unwrap().checkpoint_budget.is_none());
    assert!(s.catalog_transfer_status(&id).unwrap().delivery.is_none());
    let added = run(&mut s, plan).unwrap();
    let sent = server.requests().len();
    assert!(profiles.remove("fixture"));
    let status = s.catalog_transfer_status(&id).unwrap();
    assert!(!status.can_resume && status.attempt.is_none());
    assert!(!serde_json::to_string(&status).unwrap().contains(SECRET));
    let delivered = status.delivery.unwrap();
    assert_eq!(delivered.plan_id, id);
    assert_eq!(delivered.job_id, added.job_id.as_str());
    assert_eq!(delivered.layer_id, added.layer.id);
    assert_eq!(delivered.role_id, FIXTURE_KEYED_DATASET_ID);
    assert_eq!(delivered.revision, s.revision());
    assert!(!delivered.snapshot_id.is_empty());
    assert!(
        s.catalog_transfer_status(&"0".repeat(64))
            .unwrap()
            .delivery
            .is_none()
    );
    assert!(
        !journal
            .path()
            .join(s.document_id().to_string())
            .join("transfers-v1")
            .exists()
    );
    s.undo().unwrap();
    assert!(s.catalog_transfer_status(&id).unwrap().delivery.is_none());
    s.redo().unwrap();
    assert!(s.catalog_transfer_status(&id).unwrap().delivery.is_none());
    assert_eq!(server.requests().len(), sent);
}

#[test]
fn connected_plan_names_the_profile() {
    let server = FaultServer::start();
    let profiles = store(false);
    let (mut s, _dir) = session(&server, profiles.clone());
    // Not connected: required, blocked with the provider profile.
    let blocked = s.catalog_plan(request(CredentialRef::None)).unwrap();
    assert_eq!(
        blocked.credential,
        CredentialRef::Required {
            provider_profile: "fixture".into()
        }
    );
    assert!(matches!(
        &blocked.blockers[..],
        [Blocker::CredentialMissing { provider_profile }] if provider_profile == "fixture"
    ));
    // Connected: the plan names the profile, the plan id is unchanged (the
    // credential is not part of it), and nothing was sent.
    profiles
        .set(
            ConnectionProfile {
                profile_id: "fixture".into(),
                provider_profile: "fixture".into(),
            },
            Secret::new(SECRET.into()).unwrap(),
        )
        .unwrap();
    let plan = s.catalog_plan(request(CredentialRef::None)).unwrap();
    assert_eq!(
        plan.credential,
        CredentialRef::Profile {
            profile_id: "fixture".into()
        }
    );
    assert!(plan.acquirable, "{:?}", plan.blockers);
    assert_eq!(plan.plan_id, blocked.plan_id);
    // An explicit profile is kept as given.
    let explicit = s
        .catalog_plan(request(CredentialRef::Profile {
            profile_id: "elsewhere".into(),
        }))
        .unwrap();
    assert_eq!(
        explicit.credential,
        CredentialRef::Profile {
            profile_id: "elsewhere".into()
        }
    );
    // An anonymous dataset does not change.
    let anonymous = s
        .catalog_plan(PlanRequest {
            dataset_id: "fixture.places".into(),
            ..request(CredentialRef::None)
        })
        .unwrap();
    assert_eq!(anonymous.credential, CredentialRef::None);
    // The agent's preview (no credential argument) names it too.
    let Outcome::Success { result, .. } = s.invoke(InvokeRequest::new(
        "catalog.acquisition.preview",
        serde_json::json!({"dataset_id": FIXTURE_KEYED_DATASET_ID, "area": "current_view",
            "view_extent": {"min_x": VIEW[0], "min_y": VIEW[1], "max_x": VIEW[2], "max_y": VIEW[3]}}),
    )) else {
        panic!("preview")
    };
    assert_eq!(
        result["credential"],
        serde_json::json!({"kind": "profile", "profile_id": "fixture"})
    );
    assert!(server.requests().is_empty());
}

#[test]
fn revoking_or_rotating_after_prepare_refuses_publication_without_a_new_request() {
    for rotate in [false, true] {
        let server = FaultServer::start();
        require_key(&server, Fault::Ok(places()));
        let profiles = store(true);
        let (mut s, _dir) = session(&server, profiles.clone());
        let plan = s.catalog_plan(request(CredentialRef::None)).unwrap();
        let before = s.project_json().unwrap();
        let prepared = s
            .begin_acquisition(plan, JobRequest::default(), Default::default())
            .unwrap()
            .into_new()
            .unwrap()
            .prepare()
            .unwrap();
        let sent = server.requests().len();
        assert!(profiles.remove("fixture"));
        if rotate {
            profiles
                .set(
                    ConnectionProfile {
                        profile_id: "fixture".into(),
                        provider_profile: "fixture".into(),
                    },
                    Secret::new("rotated-test-credential".into()).unwrap(),
                )
                .unwrap();
        }
        assert!(s.commit_acquisition(prepared).is_err());
        assert_eq!(s.project_json().unwrap(), before);
        assert_eq!(server.requests().len(), sent);
    }
}

#[test]
fn refresh_rechecks_the_connection_at_staging_and_apply() {
    for after_stage in [false, true] {
        let server = FaultServer::start();
        require_key(&server, Fault::Ok(places()));
        let profiles = store(true);
        let (mut s, _dir) = session(&server, profiles.clone());
        let plan = s.catalog_plan(request(CredentialRef::None)).unwrap();
        let layer = run(&mut s, plan).unwrap().layer.id;
        let before = s.project_json().unwrap();
        require_key(&server, Fault::Ok(places()));
        let prepared = s
            .begin_refresh_preview(&layer, JobRequest::default(), Default::default())
            .unwrap()
            .into_new()
            .unwrap()
            .prepare()
            .unwrap();
        let sent = server.requests().len();
        if after_stage {
            let preview = s.stage_refresh(prepared).unwrap();
            assert!(profiles.remove("fixture"));
            profiles
                .set(
                    ConnectionProfile {
                        profile_id: "fixture".into(),
                        provider_profile: "fixture".into(),
                    },
                    Secret::new("rotated-test-credential".into()).unwrap(),
                )
                .unwrap();
            let result = s.apply_refresh(RefreshApplyRequest {
                refresh_id: preview.refresh_id,
                edits: EditPolicy::KeepMine,
                mapping: None,
                review: Some(RefreshApproval {
                    review_id: preview.analysis.review_id,
                    decisions: vec![],
                }),
            });
            assert!(
                matches!(result, Err(SessionError::Validation(problems)) if problems.iter().any(|p| p.path == "/credential" && p.code == "stale"))
            );
        } else {
            assert!(profiles.remove("fixture"));
            assert!(matches!(
                s.stage_refresh(prepared),
                Err(SessionError::Acquisition(
                    AcquisitionFailure::AuthRequired { .. }
                ))
            ));
        }
        assert!(s.staged_refresh_preview().is_none());
        assert_eq!(s.project_json().unwrap(), before);
        assert_eq!(server.requests().len(), sent);
    }
}

#[test]
fn unconnected_profile_is_refused_before_any_request() {
    let server = FaultServer::start();
    require_key(&server, Fault::Ok(places()));
    let profiles = store(true);
    let (mut s, _dir) = session(&server, profiles.clone());
    let layers = layer_count(&s);
    let plan = s.catalog_plan(request(CredentialRef::None)).unwrap();
    assert!(plan.acquirable);
    // Disconnected between the plan and Add.
    assert!(profiles.remove("fixture"));
    let refused = failure(run(&mut s, plan.clone()).unwrap_err());
    assert_eq!(
        refused,
        AcquisitionFailure::AuthRequired {
            credential: CredentialRef::Profile {
                profile_id: "fixture".into()
            },
            reason: AuthReason::NotConnected,
        }
    );
    assert_eq!(refused.code(), "auth_required");
    assert_eq!(
        refused.to_string(),
        "sign-in required: profile “fixture” is not connected on this Mac"
    );
    // A profile of another provider is not used for this one.
    profiles
        .set(
            ConnectionProfile {
                profile_id: "fixture".into(),
                provider_profile: "someone-else".into(),
            },
            Secret::new(SECRET.into()).unwrap(),
        )
        .unwrap();
    let refused = failure(run(&mut s, plan).unwrap_err());
    assert!(matches!(
        refused,
        AcquisitionFailure::AuthRequired {
            reason: AuthReason::NotConnected,
            ..
        }
    ));
    // Nothing sent, no job registered, nothing added.
    assert!(server.requests().is_empty());
    assert!(acquisition_jobs(&s).is_empty());
    assert_eq!(layer_count(&s), layers);
    // A plan without a store at all is refused the same way.
    s.set_credential_store(None);
    let plan = s
        .catalog_plan(request(CredentialRef::Profile {
            profile_id: "fixture".into(),
        }))
        .unwrap();
    assert!(matches!(
        failure(run(&mut s, plan).unwrap_err()),
        AcquisitionFailure::AuthRequired {
            reason: AuthReason::NotConnected,
            ..
        }
    ));
    assert!(server.requests().is_empty());
}

/// libcurl drops a custom Authorization header when a redirect leaves the
/// origin (host or port): proved here on two loopback origins, through the
/// HTTP client directly and through a whole keyed acquisition.
#[test]
fn bearer_reaches_only_the_declared_host() {
    let other = FaultServer::start();
    other.register_secret(SECRET);
    other.set_resource(FIXTURE_KEYED_ASSET_PATH, places());
    let server = FaultServer::start();
    require_key(
        &server,
        Fault::Redirect {
            code: 307,
            location: other.url(FIXTURE_KEYED_ASSET_PATH),
        },
    );

    // The client alone: the header reaches the first origin, not the second.
    let never = std::sync::atomic::AtomicBool::new(false);
    let url = server.url(FIXTURE_KEYED_ASSET_PATH);
    let response = carto_data::http::fetch(
        &carto_data::http::HttpRequest {
            url: &url,
            range: Some((0, 9)),
            if_match: None,
            bearer: Some(SECRET),
            limit: 1 << 20,
            timeout: std::time::Duration::from_secs(10),
        },
        &never,
    )
    .unwrap();
    assert_eq!(response.status, 206);
    let first = server.requests();
    assert_eq!(first.len(), 1);
    assert_eq!(
        first[0].headers.get("authorization").map(String::as_str),
        Some(REDACTED)
    );
    let second = other.requests();
    assert_eq!(second.len(), 1);
    assert!(
        !second[0].headers.contains_key("authorization"),
        "{:?}",
        second[0].headers
    );

    // A whole acquisition: every request to the declared host carries the
    // key; none to the origin it redirects to does. It completes from there.
    let (mut s, _dir) = session(&server, store(true));
    let plan = s.catalog_plan(request(CredentialRef::None)).unwrap();
    let outcome = run(&mut s, plan).unwrap();
    assert_eq!(outcome.snapshot.delivered_count, Some(7));
    let declared = server.requests();
    assert!(declared.len() >= 3, "{declared:?}");
    assert!(
        declared
            .iter()
            .all(|r| r.headers.get("authorization").map(String::as_str) == Some(REDACTED)),
        "{declared:?}"
    );
    let redirected = other.requests();
    assert!(redirected.len() >= 3, "{redirected:?}");
    assert!(
        redirected
            .iter()
            .all(|r| !r.headers.contains_key("authorization")),
        "{redirected:?}"
    );
    // An anonymous dataset on the same host gets no key.
    server.set_resource(FIXTURE_ASSET_PATH, places());
    let before = server.requests().len();
    let anonymous = s
        .catalog_plan(PlanRequest {
            dataset_id: "fixture.places".into(),
            ..request(CredentialRef::None)
        })
        .unwrap();
    run(&mut s, anonymous).unwrap();
    let after = server.requests();
    assert!(after.len() > before);
    assert!(
        after[before..]
            .iter()
            .all(|r| !r.headers.contains_key("authorization"))
    );
}

#[test]
fn expired_key_is_sign_in_not_quota() {
    // Sign-in: the key was accepted once, then expired (a 401).
    let server = FaultServer::start();
    require_key(&server, Fault::Ok(places()));
    let (mut s, _dir) = session(&server, store(true));
    let layers = layer_count(&s);
    server.expire_auth();
    let plan = s.catalog_plan(request(CredentialRef::None)).unwrap();
    let sign_in = failure(run(&mut s, plan).unwrap_err());
    assert_eq!(
        sign_in,
        AcquisitionFailure::AuthRequired {
            credential: CredentialRef::Profile {
                profile_id: "fixture".into()
            },
            reason: AuthReason::Refused,
        }
    );
    assert_eq!(sign_in.code(), "auth_required");
    let sign_in_text = sign_in.to_string();
    assert_eq!(
        sign_in_text,
        "sign-in required: profile “fixture” was refused (expired or revoked); reconnect it in \
         Catalog > Connections"
    );
    let job = acquisition_jobs(&s).pop().unwrap();
    assert_eq!(job.state, JobState::Failed);
    assert_eq!(job.diagnostic.as_deref(), Some(sign_in_text.as_str()));
    assert!(server.requests().iter().any(|r| r.status == Some(401)));

    // Quota: the key is good, the server throttles (a 429 longer than the
    // job waits).
    let quota_server = FaultServer::start();
    require_key(
        &quota_server,
        Fault::RateLimited {
            retry_after_s: 3600,
        },
    );
    let (mut q, _qdir) = session(&quota_server, store(true));
    let plan = q.catalog_plan(request(CredentialRef::None)).unwrap();
    let quota = failure(run(&mut q, plan).unwrap_err());
    assert_eq!(
        quota,
        AcquisitionFailure::Throttled {
            retry_after_s: Some(3600)
        }
    );
    assert_eq!(quota.code(), "throttled");
    assert!(quota.to_string().starts_with("throttled: retry after "));
    assert_ne!(quota.to_string(), sign_in_text);
    assert_ne!(quota.code(), sign_in.code());
    // The key was sent and accepted before the 429.
    assert!(
        quota_server
            .requests()
            .iter()
            .all(|r| r.headers.get("authorization").map(String::as_str) == Some(REDACTED))
    );
    // Neither published anything.
    assert_eq!(layer_count(&s), layers);
    assert_eq!(layer_count(&q), layers);
    // The other texts: a required profile, and a server asking without one.
    assert_eq!(
        AcquisitionFailure::AuthRequired {
            credential: CredentialRef::Required {
                provider_profile: "opentopography".into()
            },
            reason: AuthReason::NotConnected,
        }
        .to_string(),
        "sign-in required: connect a opentopography profile"
    );
}

/// What the fmt subscriber writes, kept for the test to read.
#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl Write for Captured {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn secret_absent_everywhere() {
    let secrets = [SECRET];
    let server = FaultServer::start();
    require_key(&server, Fault::Ok(places()));
    let journal = tempfile::tempdir().unwrap();
    let profiles = store(true);
    let (mut s, dir) = session(&server, profiles.clone());
    s.set_job_journal_directory(Some(journal.path().to_path_buf()));

    let log = Captured::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    let (plan, outcome, snapshot_debug) = tracing::subscriber::with_default(subscriber, || {
        let plan = s.catalog_plan(request(CredentialRef::None)).unwrap();
        let begun = s
            .begin_acquisition(
                plan.clone(),
                JobRequest::default(),
                AcquisitionOptions::default(),
            )
            .unwrap()
            .into_new()
            .unwrap();
        // A snapshot holding the secret, logged as a careless caller would.
        let snapshot_debug = format!("{begun:?}");
        tracing::info!(snapshot = ?begun, store = ?profiles, "acquisition begun");
        let prepared = begun.prepare().unwrap();
        let outcome = s.commit_acquisition(prepared).unwrap();
        (plan, outcome, snapshot_debug)
    });
    let logged = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    assert!(logged.contains("acquisition begun"), "{logged}");
    assert!(snapshot_debug.contains("<redacted>"), "{snapshot_debug}");
    assert_absent(&logged, &secrets);
    assert_absent(&snapshot_debug, &secrets);
    assert_absent(&format!("{profiles:?}"), &secrets);

    // The plan, the snapshot, the outcome and the job record.
    assert_eq!(
        outcome.snapshot.credential,
        CredentialRef::Profile {
            profile_id: "fixture".into()
        }
    );
    assert_absent(&serde_json::to_string(&plan).unwrap(), &secrets);
    assert_absent(&serde_json::to_string(&outcome.snapshot).unwrap(), &secrets);
    assert_absent(&serde_json::to_string(&outcome).unwrap(), &secrets);
    let record = s.job_record(outcome.job_id.as_str()).unwrap();
    assert_eq!(record.state, JobState::Completed);
    assert_absent(&serde_json::to_string(&record).unwrap(), &secrets);
    assert_absent(&format!("{record:?}"), &secrets);
    // A failed keyed job's diagnostic too.
    server.expire_auth();
    let again = s.catalog_plan(request(CredentialRef::None)).unwrap();
    let error = run(&mut s, again).unwrap_err();
    assert_absent(&error.to_string(), &secrets);
    assert_absent(&format!("{error:?}"), &secrets);
    let failed = acquisition_jobs(&s).pop().unwrap();
    assert_eq!(failed.state, JobState::Failed);
    assert_absent(&serde_json::to_string(&failed).unwrap(), &secrets);

    // The job journal, read as text.
    let journaled = files_text(journal.path());
    assert!(
        journaled.contains(ACQUISITION_OPERATION),
        "nothing journaled"
    );
    assert_absent(&journaled, &secrets);

    // Every file of the saved package.
    let package = dir.path().join("keyed.bcarto");
    s.save_package(&package).unwrap();
    let project = std::fs::read_to_string(package.join("project.json")).unwrap();
    assert!(project.contains("Fixture Places (keyed)"));
    assert_absent(&files_text(&package), &secrets);

    // The capability results the assistant sees.
    for (id, args) in [
        (
            "catalog.acquisition.preview",
            serde_json::json!({"dataset_id": FIXTURE_KEYED_DATASET_ID, "area": "map_extent"}),
        ),
        ("catalog.connection.list", serde_json::json!({})),
        (
            "catalog.dataset.describe",
            serde_json::json!({"dataset_id": FIXTURE_KEYED_DATASET_ID}),
        ),
    ] {
        let outcome = s.invoke(InvokeRequest::new(id, args));
        assert!(
            matches!(outcome, Outcome::Success { .. }),
            "{id}: {}",
            outcome.to_json()
        );
        assert_absent(&outcome.to_json().to_string(), &secrets);
    }
    // The server's own log, which redacts at capture.
    for r in server.requests() {
        assert_absent(&format!("{r:?}"), &secrets);
    }
}

#[test]
fn connection_check_requires_the_reviewed_destination() {
    let server = FaultServer::start();
    let other = FaultServer::start();
    require_key(&server, Fault::Ok(places()));
    let profiles = store(false);
    let (mut s, _dir) = session(&server, profiles.clone());
    let host = server.base_url().trim_start_matches("http://").to_string();
    let profile = ConnectionProfile {
        profile_id: "fixture".into(),
        provider_profile: "fixture".into(),
    };
    profiles
        .set_scoped(
            profile.clone(),
            Secret::new(SECRET.into()).unwrap(),
            Some(host.clone()),
        )
        .unwrap();
    let mut plan = s.catalog_plan(request(CredentialRef::None)).unwrap();
    let scope = plan.connection_scope.as_mut().unwrap();
    assert_eq!(scope.destination_host, host);
    assert_eq!(scope.cost, carto_catalog::ConnectionCost::NoCharge);
    scope.destination_host = "public.example".into();
    assert!(run(&mut s, plan).is_err());
    assert!(
        s.prepare_connection_check("fixture", "public.example")
            .is_err()
    );
    assert!(
        s.set_catalog_fixture_base_url(Some("https://public.example"))
            .is_err()
    );
    assert!(server.requests().is_empty());

    let pending = s.prepare_connection_check("fixture", &host).unwrap();
    profiles.remove("fixture");
    assert!(pending.run().is_err());
    assert!(server.requests().is_empty());
    profiles
        .set_scoped(
            profile,
            Secret::new(SECRET.into()).unwrap(),
            Some(host.clone()),
        )
        .unwrap();
    assert!(
        s.prepare_connection_check("fixture", &host)
            .unwrap()
            .run()
            .unwrap()
    );
    server.expire_auth();
    assert!(
        !s.prepare_connection_check("fixture", &host)
            .unwrap()
            .run()
            .unwrap()
    );
    s.set_catalog_fixture_base_url(Some(&other.base_url()))
        .unwrap();
    let wrong_host = other.base_url().trim_start_matches("http://").to_string();
    assert!(
        s.prepare_connection_check("fixture", &wrong_host)
            .unwrap()
            .run()
            .is_err()
    );
    assert!(other.requests().is_empty());
}

#[test]
fn connection_test_refuses_a_cross_host_redirect_without_revealing_its_url() {
    let server = FaultServer::start();
    let other = FaultServer::start();
    require_key(
        &server,
        Fault::Redirect {
            code: 307,
            location: other.url(&format!("/key/{SECRET}")),
        },
    );
    let (s, _dir) = session(&server, store(true));
    let base = server.base_url();
    let error = s
        .prepare_connection_check("fixture", base.trim_start_matches("http://"))
        .unwrap()
        .run()
        .unwrap_err();
    assert_absent(&format!("{error:?}"), &[SECRET]);
    assert!(other.requests().is_empty());
}
