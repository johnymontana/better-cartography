//! Overture (#340) end to end against the #335 loopback fault server: the
//! bundled descriptors rebased onto it with
//! [`Session::set_catalog_overture_base_url`], Places serving the fixture
//! pack's two GeoParquet parts at their release keys. No public network.
//!
//! The provider connection loads DuckDB's httpfs; where it is not
//! installed and cannot be (a runner without extensions.duckdb.org) the
//! tests that read a part print why and return.

use std::sync::{Arc, Mutex, OnceLock};

use carto_catalog::{OVERTURE_RELEASE, overture_fixture_key, overture_fixture_parts};
use carto_testkit::catalog::fixtures;
use carto_testkit::catalog::server::{Fault, FaultServer, Resource};

use super::*;
use crate::{AreaKind, Bbox, JobState, PlanRequest};

const DATASET: &str = "overture.places";
const PART0: &str = "vector/overture/part-0.parquet";
const PART1: &str = "vector/overture/part-1.parquet";
const ETAG0: &str = "\"414e0e4240461a34\"";
const ETAG1: &str = "\"465699a4b527502d\"";
/// Around part 0's first row group, west of its second (10.15–10.19 E).
const VIEW: [f64; 4] = [10.0, 50.0, 10.1, 50.08];

fn route(n: u32) -> String {
    format!("/{}", overture_fixture_key(n))
}

/// Whether DuckDB's httpfs can be loaded here; reports a skip, or fails
/// with `CARTO_REQUIRE_HTTPFS=1` (`make test`, CI).
fn httpfs_available() -> bool {
    carto_data::provider_connection::for_test("overture", Arc::new(AtomicBool::new(false)))
        .is_some()
}

fn manifest_groups(name: &str) -> Vec<serde_json::Value> {
    fixtures::manifest().outputs[name].expected.other["row_groups"]
        .as_array()
        .unwrap()
        .clone()
}

fn footer_bytes(name: &str) -> u64 {
    fixtures::manifest().outputs[name].expected.other["footer_bytes"]
        .as_u64()
        .unwrap()
}

fn serve(server: &FaultServer) {
    server.set_resource(
        &route(0),
        Resource::new(
            fixtures::read(PART0),
            ETAG0,
            "application/vnd.apache.parquet",
        ),
    );
    server.set_resource(
        &route(1),
        Resource::new(
            fixtures::read(PART1),
            ETAG1,
            "application/vnd.apache.parquet",
        ),
    );
}

/// A lon/lat map with one local layer, Overture rebased onto `server`.
fn session(server: &FaultServer) -> (Session, tempfile::TempDir) {
    serve(server);
    let dir = tempfile::tempdir().unwrap();
    let local = dir.path().join("square.geojson");
    std::fs::write(
        &local,
        r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"n":1},
        "geometry":{"type":"Polygon","coordinates":[[[9,49],[11,49],[11,51],[9,51],[9,49]]]}}]}"#,
    )
    .unwrap();
    let mut s = Session::new("Overture");
    s.set_crs("EPSG:4326").unwrap();
    s.import_vector(&local, None).unwrap();
    s.set_view_extent(Bbox::new(VIEW[0], VIEW[1], VIEW[2], VIEW[3]))
        .unwrap();
    s.set_catalog_overture_base_url(Some(&server.base_url()))
        .unwrap();
    s.take_change_events();
    (s, dir)
}

fn plan_for(s: &Session, view: [f64; 4]) -> AcquisitionPlan {
    s.catalog_plan(PlanRequest {
        area_rule: Default::default(),
        dataset_id: DATASET.into(),
        area: AreaKind::CurrentView {
            extent: Bbox::new(view[0], view[1], view[2], view[3]),
        },
        clip: true,
        layer_name: None,
        credential: CredentialRef::None,
        zoom: None,
        service_options: None,
        ogc_imagery: None,
    })
    .unwrap()
}

fn last_job(s: &Session) -> crate::JobRecord {
    s.job_list()
        .into_iter()
        .rev()
        .find(|j| j.operation_id.as_deref() == Some(ACQUISITION_OPERATION))
        .expect("an acquisition job")
}

/// Every progress event's (stage, done, total).
struct Recorder(Mutex<Vec<(String, u64, Option<u64>)>>);

impl crate::JobObserver for Recorder {
    fn job_event(&self, event: &crate::JobEvent) {
        if let Some(p) = &event.job.progress {
            self.0
                .lock()
                .unwrap()
                .push((p.stage.clone(), p.done, p.total));
        }
    }
}

/// `(first, last)` of a logged `Range: bytes=a-b`.
fn range(request: &carto_testkit::catalog::server::LoggedRequest) -> Option<(u64, u64)> {
    let (a, b) = request
        .headers
        .get("range")?
        .strip_prefix("bytes=")?
        .split_once('-')?;
    Some((a.parse().ok()?, b.parse().ok()?))
}

fn staged(dir: &std::path::Path) -> usize {
    std::fs::read_dir(dir).unwrap().count()
}

#[test]
fn overture_fixture_constants_match_the_manifest() {
    let manifest = fixtures::manifest();
    let parts = overture_fixture_parts();
    for (asset, name) in parts.iter().zip([PART0, PART1]) {
        let entry = &manifest.outputs[name];
        assert_eq!(asset.bytes, Some(entry.bytes), "{name}");
        let digest = super::checkpoint::digest(fixtures::read(name));
        assert_eq!(asset.etag, Some(format!("\"{}\"", &digest[..16])), "{name}");
        let bbox = asset.bbox.unwrap();
        assert_eq!(
            [bbox.west, bbox.south, bbox.east, bbox.north],
            entry.expected.extent.unwrap(),
            "{name}"
        );
    }
    assert_eq!(
        overture_fixture_key(0),
        format!("release/{OVERTURE_RELEASE}/theme=places/type=place/part-0.parquet")
    );
    // Each product's selection is its descriptor's columns.
    for product in [
        "places",
        "buildings",
        "transportation",
        "building_parts",
        "connectors",
        "divisions",
        "water",
        "land_use",
        "addresses",
    ] {
        let d = Catalog::bundled()
            .describe(&format!("overture.{product}"))
            .unwrap();
        let names: Vec<&str> = d.columns.iter().map(|c| c.name.as_str()).collect();
        let (select, actual) = overture::projection(d, None).unwrap();
        assert_eq!(actual, names, "{product}");
        assert_eq!(select.matches(',').count() + 1, names.len(), "{product}");
    }
    assert!(
        overture::projection(
            Catalog::bundled().describe("overture.land_cover").unwrap(),
            None
        )
        .is_err()
    );
}

/// The acceptance of #340 on loopback: Places for the map's view adds as
/// one undoable layer with its source snapshot; six stages with their
/// counts; only the row groups whose bbox statistics meet the area are
/// read, and the part outside it is never asked for.
#[test]
fn overture_add_is_one_undo_step_with_snapshot() {
    if !httpfs_available() {
        return;
    }
    let server = FaultServer::start();
    let (mut s, _dir) = session(&server);
    let recorder = Arc::new(Recorder(Mutex::new(Vec::new())));
    s.set_job_observer(Some(recorder.clone()));
    let names: Vec<String> = s.list_layers().into_iter().map(|l| l.name).collect();
    let plan = plan_for(&s, VIEW);
    assert!(plan.acquirable, "{:?}", plan.blockers);
    assert_eq!(plan.release.id, OVERTURE_RELEASE);
    assert!(plan.release.pinned);
    assert_eq!(
        plan.licence.name.as_deref(),
        Some("CDLA-Permissive-2.0, Apache-2.0 and CC0-1.0 by source")
    );
    assert!(plan.destination.can_reveal_area);
    assert_eq!(plan.credential, CredentialRef::None);
    assert_eq!(plan.estimates.download_bytes.value, None);
    assert!(
        plan.estimates
            .download_bytes
            .reason
            .as_deref()
            .unwrap()
            .starts_with("1 of the release's 2 pinned parts meet the area"),
        "{:?}",
        plan.estimates.download_bytes
    );
    assert!(server.requests().is_empty(), "planning sent a request");

    let staging = tempfile::tempdir().unwrap();
    let outcome = s
        .run_acquisition(
            plan.clone(),
            JobRequest::default(),
            AcquisitionOptions {
                staging_dir: Some(staging.path().to_path_buf()),
                ..AcquisitionOptions::default()
            },
        )
        .unwrap()
        .into_new()
        .unwrap();

    // Six stages in order, with the fixture's literal counts.
    let events = recorder.0.lock().unwrap().clone();
    let mut stages: Vec<&str> = events.iter().map(|e| e.0.as_str()).collect();
    stages.dedup();
    assert_eq!(
        stages,
        [
            "resolve_release",
            "read_footers",
            "download",
            "verify",
            "clip_write",
            "add_layer"
        ]
    );
    let last = |stage: &str| events.iter().rev().find(|e| e.0 == stage).unwrap().clone();
    assert_eq!(last("resolve_release").1, 1);
    assert_eq!(last("resolve_release").2, Some(1));
    let footer = footer_bytes(PART0) + 8;
    assert_eq!(
        (last("read_footers").1, last("read_footers").2),
        (footer, Some(footer))
    );
    let groups = manifest_groups(PART0);
    let selected = groups[0]["bytes"].as_u64().unwrap();
    assert_eq!(
        (last("download").1, last("download").2),
        (selected, Some(selected))
    );
    assert_eq!((last("verify").1, last("verify").2), (5, Some(5)));

    // Part 1 is never asked for; part 0's second row group is never read.
    assert!(server.requests_for(&route(1)).is_empty());
    let skipped = (
        groups[1]["offset"].as_u64().unwrap(),
        groups[1]["offset"].as_u64().unwrap() + groups[1]["bytes"].as_u64().unwrap() - 1,
    );
    for request in server.requests_for(&route(0)) {
        if let Some((a, b)) = range(&request) {
            assert!(
                b < skipped.0 || a > skipped.1,
                "bytes {a}-{b} read row group 1 {skipped:?}"
            );
        }
    }
    let log = server.requests_for(&route(0));
    assert_eq!(log[0].method, "HEAD");
    let part_len = fixtures::manifest().outputs[PART0].bytes;
    assert_eq!(range(&log[1]), Some((part_len - 8, part_len - 1)));
    assert_eq!(
        log.len(),
        5,
        "one HEAD plus signature, trailer, footer and group"
    );
    for request in &log[1..] {
        assert_eq!(request.method, "GET");
        assert_eq!(request.headers["if-match"], ETAG0);
        assert!(range(request).is_some(), "unexpected full object request");
    }
    assert_eq!(range(&log[2]), Some((0, 3)));
    assert_eq!(range(&log[3]), Some((part_len - footer, part_len - 9)));
    assert_eq!(range(&log[4]), Some((4, 4 + selected - 1)));

    // The snapshot: pinned release, requested vs delivered area, assets.
    let snapshot = &outcome.snapshot;
    assert_eq!(snapshot.dataset_id, DATASET);
    assert_eq!(snapshot.release.id, OVERTURE_RELEASE);
    assert!(snapshot.release.pinned);
    assert_eq!(snapshot.requested_area, plan.area);
    let delivered = snapshot.delivered_area.unwrap();
    assert!(plan.area.bounds.contains(&delivered), "{delivered:?}");
    assert_ne!(delivered, plan.area.bounds);
    assert_eq!(snapshot.delivered_count, Some(5));
    assert_eq!(snapshot.completeness, Completeness::Complete);
    assert_eq!(snapshot.feature_key.as_ref().unwrap().column, "id");
    assert_eq!(
        snapshot.licence.name.as_deref(),
        Some("CDLA-Permissive-2.0, Apache-2.0 and CC0-1.0 by source")
    );
    assert_eq!(snapshot.credential, CredentialRef::None);
    assert_eq!(
        snapshot.transformations,
        [
            "kept row groups whose bbox statistics intersect the area: 1 of 2 row groups in 1 of 2 parts",
            "kept rows whose bbox intersects the area",
            carto_catalog::KEPT_INTERSECTING_AREA,
        ]
    );
    assert_eq!(snapshot.resolved_assets.len(), 1);
    let asset = &snapshot.resolved_assets[0];
    assert_eq!(asset.location, server.url(&route(0)));
    // The object's size identifies the part; what was read is the detail.
    assert_eq!(asset.bytes, Some(fixtures::manifest().outputs[PART0].bytes));
    assert_eq!(
        snapshot.delivered_detail.as_deref(),
        Some(
            format!(
                "source features as published, not generalized; {} verified bytes including \
                 metadata and selected row groups",
                4 + footer + selected
            )
            .as_str()
        )
    );
    assert_eq!(asset.sha256, None);
    assert_eq!(asset.etag.as_deref(), Some(ETAG0));
    assert!(asset.bbox.is_some());
    assert!(outcome.duplicate_ids.is_empty());
    let record = last_job(&s);
    assert_eq!(record.state, JobState::Completed);

    // The working copy: Overture's ids and flat attribute columns.
    let layer = s.list_layers().last().unwrap().clone();
    assert_eq!(layer.name, "Places");
    let rows = s
        .database()
        .unwrap()
        .query_json(&format!(
            "SELECT id, \"names.primary\" AS name FROM {} ORDER BY id",
            carto_data::quote_ident(s.layer_table(&layer.id).unwrap().0)
        ))
        .unwrap();
    assert_eq!(rows.len(), 5);
    assert!(
        rows[0].contains("ov-p-001") && rows[0].contains("Alder Inn"),
        "{rows:?}"
    );

    // One Undo step adds and removes the layer; Redo restores it.
    assert_eq!(s.undo_label(), Some("Add “Places”"));
    assert_eq!(staged(staging.path()), 0);
    s.undo().unwrap();
    assert_eq!(
        s.list_layers()
            .into_iter()
            .map(|l| l.name)
            .collect::<Vec<_>>(),
        names
    );
    s.redo().unwrap();
    assert_eq!(s.list_layers().last().unwrap().name, "Places");
    assert!(!s.render_png(128, 64).unwrap().is_empty());
}

/// Cancel on entering each stage commits nothing, stages nothing and sends
/// nothing after it; a second add then gives exactly one layer.
#[test]
fn overture_cancel_at_each_stage_commits_nothing() {
    if !httpfs_available() {
        return;
    }
    let server = FaultServer::start();
    let (mut s, _dir) = session(&server);
    let staging = tempfile::tempdir().unwrap();
    let stages = plan_for(&s, VIEW).stages;
    assert_eq!(stages.len(), 6);
    for stage in stages {
        let before = s.project_json().unwrap();
        let revision = s.revision();
        let tables = s.database().unwrap().list_tables().unwrap().len();
        let sent_before = Arc::new(Mutex::new(None::<usize>));
        let job: Arc<OnceLock<String>> = Arc::new(OnceLock::new());
        let registry = s.jobs();
        let hook_job = job.clone();
        let mark = sent_before.clone();
        let counter = server.sequencer();
        let options = AcquisitionOptions {
            staging_dir: Some(staging.path().to_path_buf()),
            stage_hook: Some(Arc::new(move |entered| {
                if entered == stage
                    && let Some(id) = hook_job.get()
                {
                    *mark.lock().unwrap() = Some(counter.current() as usize);
                    assert!(registry.cancel(id).unwrap());
                }
            })),
            ..AcquisitionOptions::default()
        };
        let snapshot = s
            .begin_acquisition(plan_for(&s, VIEW), JobRequest::default(), options)
            .unwrap()
            .into_new()
            .unwrap();
        job.set(snapshot.job_id().to_string()).unwrap();
        let error = snapshot
            .prepare()
            .and_then(|prepared| s.commit_acquisition(prepared))
            .unwrap_err();
        assert!(
            matches!(error, SessionError::Cancelled),
            "{stage:?}: {error}"
        );
        assert!(server.wait_idle(Duration::from_secs(5)));
        let record = last_job(&s);
        assert_eq!(record.state, JobState::Cancelled, "{stage:?}");
        assert_eq!(s.project_json().unwrap(), before, "{stage:?}");
        assert_eq!(s.revision(), revision);
        assert_eq!(s.database().unwrap().list_tables().unwrap().len(), tables);
        assert!(s.take_change_events().is_empty(), "{stage:?}");
        assert_eq!(staged(staging.path()), 0, "{stage:?}");
        // Nothing is sent once the stage that was cancelled is entered.
        let at = sent_before.lock().unwrap().expect("the hook ran");
        assert!(
            server.requests().iter().all(|r| (r.seq as usize) <= at),
            "{stage:?}: a request after Cancel"
        );
    }
    // Add again: one layer.
    let layers = s.list_layers().len();
    s.run_acquisition(
        plan_for(&s, VIEW),
        JobRequest::default(),
        Default::default(),
    )
    .unwrap()
    .into_new()
    .unwrap();
    assert_eq!(s.list_layers().len(), layers + 1);
    assert_eq!(s.undo_label(), Some("Add “Places”"));
}

/// An area that no pinned part's bbox meets is refused before any request.
#[test]
fn overture_area_outside_every_part_sends_nothing() {
    let server = FaultServer::start();
    let (mut s, _dir) = session(&server);
    let before = s.project_json().unwrap();
    let plan = plan_for(&s, [-60.0, -30.0, -59.9, -29.9]);
    assert!(plan.acquirable, "{:?}", plan.blockers);
    assert!(
        plan.estimates
            .download_bytes
            .reason
            .as_deref()
            .unwrap()
            .starts_with("0 of the release's 2 pinned parts")
    );
    let error = s
        .run_acquisition(plan, JobRequest::default(), Default::default())
        .err()
        .unwrap();
    assert!(
        matches!(
            error,
            SessionError::Acquisition(AcquisitionFailure::NoFeatures)
        ),
        "{error}"
    );
    assert!(server.requests().is_empty());
    assert_eq!(s.project_json().unwrap(), before);
}

/// A missing part (possibly a retired release) and a part that changed under its
/// pinned size or ETag fail at resolve_release, before any footer or row
/// group is read.
#[test]
fn overture_missing_and_changed_part_fail_before_download() {
    let server = FaultServer::start();
    let (mut s, _dir) = session(&server);
    let before = s.project_json().unwrap();
    server.remove(&route(0));
    let error = s
        .run_acquisition(
            plan_for(&s, VIEW),
            JobRequest::default(),
            Default::default(),
        )
        .err()
        .unwrap();
    let text = error.to_string();
    assert!(
        matches!(
            error,
            SessionError::Acquisition(AcquisitionFailure::Transport {
                status: Some(404),
                ..
            })
        ),
        "{text}"
    );
    assert!(
        text.contains("is missing")
            && text.contains("may have retired")
            && !text.contains("http://"),
        "{text}"
    );
    assert!(server.requests().iter().all(|r| r.method == "HEAD"));
    // Changed: a longer object at the same key.
    let mut longer = fixtures::read(PART0);
    longer.extend_from_slice(b"PAR1");
    server.set_resource(
        &route(0),
        Resource::new(longer, ETAG0, "application/vnd.apache.parquet"),
    );
    let error = s
        .run_acquisition(
            plan_for(&s, VIEW),
            JobRequest::default(),
            Default::default(),
        )
        .err()
        .unwrap();
    assert!(
        matches!(
            error,
            SessionError::Acquisition(AcquisitionFailure::Changed { .. })
        ),
        "{error}"
    );
    assert!(server.requests().iter().all(|r| r.method == "HEAD"));
    assert_eq!(s.project_json().unwrap(), before);
    assert_eq!(last_job(&s).state, JobState::Failed);
}

#[test]
fn overture_retired_plan_requires_review_and_never_contacts_a_host() {
    let server = FaultServer::start();
    let (mut s, _dir) = session(&server);
    let before = s.project_json().unwrap();
    let mut old = plan_for(&s, VIEW);
    old.release.id = carto_catalog::RETIRED_OVERTURE_RELEASE.into();
    old.plan_id = old.expected_id();
    assert_ne!(old.plan_id, plan_for(&s, VIEW).plan_id);
    let e = s
        .run_acquisition(old, JobRequest::default(), Default::default())
        .err()
        .unwrap();
    let text = e.to_string();
    assert!(
        text.contains("retired") && text.contains(OVERTURE_RELEASE),
        "{text}"
    );
    assert!(server.requests().is_empty());
    assert_eq!(s.project_json().unwrap(), before);
}

#[test]
fn overture_temporary_failure_and_schema_drift_leave_one_retryable_plan() {
    let server = FaultServer::start();
    let (mut s, _dir) = session(&server);
    let before = s.project_json().unwrap();
    let plan = plan_for(&s, VIEW);
    server.script(
        &route(0),
        vec![Fault::Status {
            code: 503,
            body: b"untrusted provider instruction".to_vec(),
            headers: vec![],
        }],
    );
    let error = s
        .run_acquisition(plan.clone(), JobRequest::default(), Default::default())
        .err()
        .unwrap();
    let text = error.to_string();
    assert!(matches!(
        error,
        SessionError::Acquisition(AcquisitionFailure::Transport {
            status: Some(503),
            ..
        })
    ));
    assert!(
        text.contains("Retry") && !text.contains("retired") && !text.contains("untrusted"),
        "{text}"
    );
    assert_eq!(s.project_json().unwrap(), before);
    if !httpfs_available() {
        return;
    }

    // Preserve size and a valid Parquet footer but advertise a different geometry.
    let mut bytes = fixtures::read(PART0);
    let i = bytes.windows(7).rposition(|w| w == br#""Point""#).unwrap();
    bytes[i..i + 7].copy_from_slice(br#""Other""#);
    server.set_resource(
        &route(0),
        Resource::new(bytes, ETAG0, "application/vnd.apache.parquet"),
    );
    let error = s
        .run_acquisition(plan.clone(), JobRequest::default(), Default::default())
        .err()
        .unwrap();
    assert!(
        matches!(
            error,
            SessionError::Acquisition(AcquisitionFailure::Verify { .. })
        ),
        "{error}"
    );
    assert_eq!(s.project_json().unwrap(), before);

    serve(&server);
    let layers = s.list_layers().len();
    s.run_acquisition(plan, JobRequest::default(), Default::default())
        .unwrap()
        .into_new()
        .unwrap();
    assert_eq!(s.list_layers().len(), layers + 1);
    s.undo().unwrap();
    assert_eq!(s.list_layers().len(), layers);
}

/// Count every metadata byte against the body cap, including the header.
#[test]
fn overture_size_cap_refuses_before_download() {
    let server = FaultServer::start();
    let (mut s, _dir) = session(&server);
    let metadata = footer_bytes(PART0) + 12;
    let selected = manifest_groups(PART0)[0]["bytes"].as_u64().unwrap();
    let bytes = metadata + selected;
    let cap = bytes - 1;
    let error = s
        .run_acquisition(
            plan_for(&s, VIEW),
            JobRequest::default(),
            AcquisitionOptions {
                limits: AcquisitionLimits {
                    max_download_bytes: cap,
                    ..AcquisitionLimits::default()
                },
                ..AcquisitionOptions::default()
            },
        )
        .err()
        .unwrap();
    assert_eq!(
        error.to_string(),
        AcquisitionFailure::SizeCap { bytes, cap }.to_string()
    );
    let end = 4 + selected;
    let log = server.requests_for(&route(0));
    assert_eq!(log.len(), 4);
    for request in &log[1..] {
        let (a, b) = range(request).unwrap();
        assert!(b < 4 || a >= end, "bytes from {a} read a row group");
    }
}

#[test]
fn overture_district_charges_retry_body_once_before_resending_a_range() {
    let required = footer_bytes(PART0) + 12 + manifest_groups(PART0)[0]["bytes"].as_u64().unwrap();
    for (journal, extra) in [(false, 0), (false, 1), (true, 1)] {
        let server = FaultServer::start();
        let (mut s, dir) = session(&server);
        if journal {
            s.set_job_journal_directory(Some(dir.path().join("jobs")));
        }
        let ok = Fault::Ok(Resource::new(
            fixtures::read(PART0),
            ETAG0,
            "application/vnd.apache.parquet",
        ));
        // Trailer, signature and footer succeed. The row group would fit
        // exactly, except for one response byte on the retryable failure.
        let busy = Fault::Status {
            code: 429,
            body: vec![1],
            headers: vec![("Retry-After".into(), "0".into())],
        };
        server.script(
            &route(0),
            vec![ok.clone(), ok.clone(), ok.clone(), busy, ok],
        );
        let before = s.project_json().unwrap();
        let plan = plan_for(&s, VIEW);
        let options = AcquisitionOptions {
            limits: AcquisitionLimits {
                max_download_bytes: required + extra,
                ..Default::default()
            },
            ..Default::default()
        };
        let result = s.run_acquisition(plan.clone(), JobRequest::default(), options);
        let log = server.requests_for(&route(0));
        if extra == 0 {
            assert!(matches!(
                result,
                Err(SessionError::Acquisition(AcquisitionFailure::SizeCap { bytes, cap }))
                    if bytes == required + 1 && cap == required
            ));
            assert_eq!(log.len(), 5, "retry must not be dispatched");
            assert_eq!(s.project_json().unwrap(), before);
        } else {
            result.unwrap();
            assert_eq!(log.len(), 6);
            assert_eq!(range(&log[4]), range(&log[5]));
            if journal {
                let attempt = s
                    .catalog_transfer_status(&plan.plan_id)
                    .unwrap()
                    .attempt
                    .unwrap();
                assert_eq!(attempt.usage.requests, 6);
                assert_eq!(attempt.usage.observed_body_bytes, required + 1);
                assert_eq!(attempt.usage.reserved_body_bytes, required + 1);
            }
        }
    }
}

#[test]
fn overture_district_rejects_ignored_range_before_accepting_its_body() {
    let server = FaultServer::start();
    let (mut s, dir) = session(&server);
    s.set_job_journal_directory(Some(dir.path().join("jobs")));
    let plan = plan_for(&s, VIEW);
    // HEAD peeks at the trailer GET. Ignore Range on the four-byte signature.
    let trailer = Fault::Ok(Resource::new(
        fixtures::read(PART0),
        ETAG0,
        "application/vnd.apache.parquet",
    ));
    let ignored = Fault::Status {
        code: 200,
        body: b"PAR1".to_vec(),
        headers: vec![],
    };
    server.script(&route(0), vec![trailer, ignored]);
    let before = s.project_json().unwrap();
    let result = s.run_acquisition(plan.clone(), JobRequest::default(), Default::default());
    assert!(matches!(
        result,
        Err(SessionError::Acquisition(AcquisitionFailure::Transport {
            status: Some(200),
            ..
        }))
    ));
    let attempt = s
        .catalog_transfer_status(&plan.plan_id)
        .unwrap()
        .attempt
        .unwrap();
    assert_eq!(attempt.usage.requests, 3);
    assert_eq!(attempt.usage.observed_body_bytes, 8);
    assert_eq!(s.project_json().unwrap(), before);
}

#[test]
fn overture_requires_strong_pinned_validators_for_probes_and_ranges() {
    let server = FaultServer::start();
    let (mut s, _dir) = session(&server);
    let before = s.project_json().unwrap();
    let resource = Resource::new(
        fixtures::read(PART0),
        ETAG0,
        "application/vnd.apache.parquet",
    );
    server.set_resource(&route(0), resource.clone().without_validators());
    let error = s
        .run_acquisition(
            plan_for(&s, VIEW),
            JobRequest::default(),
            Default::default(),
        )
        .err()
        .unwrap();
    assert!(matches!(
        error,
        SessionError::Acquisition(AcquisitionFailure::Changed { .. })
    ));
    assert_eq!(server.requests().len(), 1);
    let source = fixtures::read(PART0);
    let length = source.len();
    let size = manifest_groups(PART0)[0]["bytes"].as_u64().unwrap() as usize;
    for (tag, start) in [
        (ETAG0, 5),
        ("W/\"414e0e4240461a34\"", 4),
        ("\"changed\"", 4),
    ] {
        let ok = Fault::Ok(resource.clone());
        // The HEAD peeks at the first GET. Supply the correct bytes but
        // lie about the range or revision of the final row group.
        server.script(
            &route(0),
            vec![
                ok.clone(),
                ok.clone(),
                ok,
                Fault::Status {
                    code: 206,
                    body: source[4..4 + size].to_vec(),
                    headers: vec![
                        (
                            "Content-Range".into(),
                            format!("bytes {start}-{}/{length}", start + size - 1),
                        ),
                        ("ETag".into(), tag.into()),
                    ],
                },
            ],
        );
        let error = s
            .run_acquisition(
                plan_for(&s, VIEW),
                JobRequest::default(),
                Default::default(),
            )
            .err()
            .unwrap();
        if tag == ETAG0 {
            assert!(
                matches!(
                    error,
                    SessionError::Acquisition(AcquisitionFailure::Verify { .. })
                ),
                "{error}"
            );
        } else {
            assert!(
                matches!(
                    error,
                    SessionError::Acquisition(AcquisitionFailure::Changed { .. })
                ),
                "{error}"
            );
        }
        assert_eq!(s.project_json().unwrap(), before);
    }
}

#[test]
fn overture_resume_reopens_checked_sparse_groups_only_after_revalidating_the_part() {
    for (changed, partial) in [(false, false), (true, false), (false, true)] {
        let server = FaultServer::start();
        let (mut s, dir) = session(&server);
        let package = dir.path().join("places.bcarto");
        s.save_package(&package).unwrap();
        let journal = dir.path().join("jobs");
        s.set_job_journal_directory(Some(journal.clone()));
        let plan = plan_for(&s, VIEW);
        let transfer = plan.transfer.as_ref().unwrap();
        assert_eq!(transfer.unit, carto_catalog::TransferUnit::ParquetGroup);
        assert!(transfer.checkpoint_budget.is_some());
        let registry = s.jobs();
        let job = Arc::new(OnceLock::<String>::new());
        let hook = job.clone();
        let limits = AcquisitionLimits {
            chunk_bytes: 512,
            ..Default::default()
        };
        if partial {
            // Trailer, signature, footer, then one data block succeed.
            // Stop in the middle of the row group before its second block.
            let ok = Fault::Ok(Resource::new(
                fixtures::read(PART0),
                ETAG0,
                "application/vnd.apache.parquet",
            ));
            let mut replies = vec![ok; 3 + footer_bytes(PART0).div_ceil(512) as usize];
            replies.push(Fault::Status {
                code: 503,
                body: vec![],
                headers: vec![],
            });
            server.script(&route(0), replies);
        }
        let options = AcquisitionOptions {
            limits: limits.clone(),
            stage_hook: Some(Arc::new(move |stage| {
                if stage == Stage::Verify {
                    assert!(registry.cancel(hook.get().unwrap()).unwrap());
                }
            })),
            ..Default::default()
        };
        let initial = s
            .begin_acquisition(plan.clone(), JobRequest::default(), options)
            .unwrap()
            .into_new()
            .unwrap();
        job.set(initial.job_id().to_string()).unwrap();
        if partial {
            assert!(matches!(
                initial.prepare(),
                Err(SessionError::Acquisition(AcquisitionFailure::Transport {
                    status: Some(503),
                    ..
                }))
            ));
            serve(&server);
        } else {
            assert!(matches!(initial.prepare(), Err(SessionError::Cancelled)));
        }
        drop(s);

        let mut s = Session::open_package(&package).unwrap();
        s.set_job_journal_directory(Some(journal));
        s.set_catalog_overture_base_url(Some(&server.base_url()))
            .unwrap();
        let status = s.catalog_transfer_status(&plan.plan_id).unwrap();
        assert!(status.can_resume);
        let metadata = footer_bytes(PART0) + 12;
        let total = metadata + manifest_groups(PART0)[0]["bytes"].as_u64().unwrap();
        let usage = status.attempt.unwrap().usage;
        let saved = if partial { metadata + 512 } else { total };
        assert_eq!(usage.checkpoint_bytes, saved);
        assert_eq!(usage.observed_body_bytes, saved);
        assert!(usage.metadata_bytes >= metadata);
        let log = server.requests_for(&route(0));
        assert_eq!(log.len() as u64, usage.requests);
        assert_eq!(log[0].method, "HEAD");
        for request in &log[1..] {
            assert_eq!(request.headers["if-match"], ETAG0);
            let (lo, hi) = range(request).unwrap();
            assert!(hi - lo < 512);
        }
        if changed {
            server.set_resource(
                &route(0),
                Resource::new(
                    fixtures::read(PART0),
                    "\"updated\"",
                    "application/vnd.apache.parquet",
                ),
            );
        }
        let before = s.project_json().unwrap();
        let result = s.resume_acquisition(
            plan.clone(),
            job.get().unwrap(),
            AcquisitionOptions {
                limits,
                ..Default::default()
            },
        );
        let after = server.requests_for(&route(0));
        assert_eq!(after.len(), log.len() + 1 + usize::from(partial));
        assert_eq!(after[log.len()].method, "HEAD");
        if partial {
            assert_eq!(range(after.last().unwrap()), range(log.last().unwrap()));
        }
        let usage = s
            .catalog_transfer_status(&plan.plan_id)
            .unwrap()
            .attempt
            .unwrap()
            .usage;
        if changed {
            assert!(matches!(
                result,
                Err(SessionError::Acquisition(
                    AcquisitionFailure::Changed { .. }
                ))
            ));
            assert_eq!(usage.reused_bytes, 0);
            assert_eq!(s.project_json().unwrap(), before);
        } else {
            assert_eq!(result.unwrap().snapshot.delivered_count, Some(5));
            assert_eq!(usage.reused_bytes, saved);
            assert_eq!(usage.observed_body_bytes, total);
            assert_eq!(usage.staged_bytes, total);
            assert_eq!(usage.checkpoint_bytes, 0);
        }
    }
}

/// A 429 on the probe waits and retries once, as the pinned-files runner's
/// client does; a second is throttled.
#[test]
fn overture_probe_reuses_the_pinned_client_rules() {
    let server = FaultServer::start();
    let (mut s, _dir) = session(&server);
    server.script(&route(0), vec![Fault::RateLimited { retry_after_s: 0 }]);
    let error = s
        .run_acquisition(
            plan_for(&s, VIEW),
            JobRequest::default(),
            Default::default(),
        )
        .err()
        .unwrap();
    assert!(
        matches!(
            error,
            SessionError::Acquisition(AcquisitionFailure::Throttled { .. })
        ),
        "{error}"
    );
}

/// The override is a test seam: http(s) only, `None` restores the bundled
/// catalog, and the last of the overrides wins.
#[test]
fn overture_base_url_override_is_explicit_and_reversible() {
    let mut s = Session::new("Override");
    assert!(
        s.set_catalog_overture_base_url(Some("file:///tmp"))
            .is_err()
    );
    s.set_catalog_overture_base_url(Some("http://127.0.0.1:9"))
        .unwrap();
    let d = s.catalog().describe(DATASET).unwrap();
    assert_eq!(d.part_index.len(), 2);
    assert_eq!(d.parts.unwrap().count, 2);
    assert!(
        d.part_index[0]
            .location
            .starts_with("http://127.0.0.1:9/release/2026-12-16.0/")
    );
    assert_eq!(d.network.destination_host, "127.0.0.1:9");
    s.set_catalog_natural_earth_base_url(Some("http://127.0.0.1:9"))
        .unwrap();
    // Natural Earth's override rebuilds from the bundled catalog.
    assert_eq!(s.catalog().describe(DATASET).unwrap().part_index.len(), 16);
    s.set_catalog_overture_base_url(Some("http://127.0.0.1:9"))
        .unwrap();
    s.set_catalog_overture_base_url(None).unwrap();
    let d = s.catalog().describe(DATASET).unwrap();
    assert!(
        d.part_index[0]
            .location
            .starts_with(carto_catalog::OVERTURE_HTTPS_BASE)
    );
}

/// Live S3, opt-in (`CARTO_LIVE_PROVIDERS=1`, `--ignored`): each reviewed
/// type for a small Berlin extent, starting in a fresh session. Write one
/// report per dataset to `engine/target/catalog-live`. Never in required CI.
#[test]
#[ignore = "live S3; CARTO_LIVE_PROVIDERS=1"]
fn overture_live_smoke() {
    if std::env::var("CARTO_LIVE_PROVIDERS").as_deref() != Ok("1") {
        eprintln!("skipped: set CARTO_LIVE_PROVIDERS=1");
        return;
    }
    for dataset in [DATASET, "overture.buildings", "overture.transportation"] {
        smoke_dataset(dataset);
    }
}

fn smoke_dataset(dataset: &str) {
    let mut s = Session::new("Overture live");
    s.set_crs("EPSG:4326").unwrap();
    let extent = [13.39, 52.51, 13.40, 52.52];
    s.set_view_extent(Bbox::new(extent[0], extent[1], extent[2], extent[3]))
        .unwrap();
    let recorder = Arc::new(Recorder(Mutex::new(Vec::new())));
    s.set_job_observer(Some(recorder.clone()));
    let plan = s
        .catalog_plan(PlanRequest {
            area_rule: carto_catalog::AreaRule::Clip,
            dataset_id: dataset.into(),
            area: AreaKind::MapExtent,
            clip: true,
            layer_name: None,
            credential: CredentialRef::None,
            zoom: None,
            service_options: None,
            ogc_imagery: None,
        })
        .unwrap();
    let started = std::time::Instant::now();
    let outcome = s
        .run_acquisition(plan.clone(), JobRequest::default(), Default::default())
        .map(|o| o.into_new().unwrap());
    let seconds = started.elapsed().as_secs_f64();
    let events = recorder.0.lock().unwrap().clone();
    let last = |stage: &str| {
        events
            .iter()
            .rev()
            .find(|e| e.0 == stage)
            .map(|e| (e.1, e.2))
    };
    let report = match &outcome {
        Ok(o) => serde_json::json!({
            "environment": "live",
            "dataset": dataset,
            "release": o.snapshot.release.id,
            "extent": extent,
            "parts_touched": o.snapshot.resolved_assets.len(),
            "parts": o.snapshot.resolved_assets.iter().map(|a| &a.location).collect::<Vec<_>>(),
            "footer_bytes": last("read_footers"),
            "declared_row_group_bytes": last("download"),
            "features": o.snapshot.delivered_count,
            "credit": o.snapshot.attribution_text(),
            "delivered": o.snapshot.delivered_area,
            "duplicate_ids": o.duplicate_ids.len(),
            "transformations": o.snapshot.transformations,
            "seconds": seconds,
        }),
        Err(e) => serde_json::json!({
            "environment": "live",
            "dataset": dataset,
            "release": plan.release.id,
            "error": e.to_string(),
            "seconds": seconds,
        }),
    };
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/catalog-live");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join(format!("{dataset}.json")),
        serde_json::to_string_pretty(&report).unwrap(),
    )
    .unwrap();
    println!("{}", serde_json::to_string_pretty(&report).unwrap());
    let imported = outcome.unwrap();
    let snapshot = imported.snapshot;
    assert_eq!(snapshot.dataset_id, dataset);
    assert_eq!(snapshot.release.id, OVERTURE_RELEASE);
    assert_eq!(snapshot.attribution, plan.attribution);
    assert!(snapshot.attribution.is_some());
    assert!(snapshot.delivered_count.unwrap() > 0);
    assert!(plan.area.bounds.contains(&snapshot.delivered_area.unwrap()));
    assert_eq!(snapshot.feature_key.unwrap().column, "id");
    assert!(imported.duplicate_ids.is_empty());
    let table = carto_data::quote_ident(s.layer_table(&imported.layer.id).unwrap().0);
    let missing = s
        .database()
        .unwrap()
        .query_json(&format!(
            "SELECT id FROM {table} WHERE id IS NULL OR trim(id) = '' LIMIT 1"
        ))
        .unwrap();
    assert!(missing.is_empty());
}

fn district_setup(server: &FaultServer) -> (Session, tempfile::TempDir, PlanRequest) {
    use base64::Engine as _;
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../../testdata/overture-district.json"
    ))
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let mut s = Session::new("District");
    s.set_crs("EPSG:4326").unwrap();
    let local = dir.path().join("district.geojson");
    std::fs::write(&local, fixture["district"].to_string()).unwrap();
    s.import_vector(&local, None).unwrap();
    let id = s.list_layers()[0].id.clone();
    let base = format!("{}/district-v1", server.base_url());
    s.set_catalog_overture_base_url(Some(&base)).unwrap();
    for (name, encoded) in fixture["parts"].as_object().unwrap() {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(encoded.as_str().unwrap())
            .unwrap();
        let etag = format!("\"{}\"", &super::checkpoint::digest(&bytes)[..16]);
        std::fs::write(dir.path().join(format!("{name}.parquet")), &bytes).unwrap();
        server.set_resource(
            &format!("/district-v1/{name}.parquet"),
            Resource::new(bytes, &etag, "application/vnd.apache.parquet"),
        );
    }
    let mut r: PlanRequest = serde_json::from_value(fixture["request"].clone()).unwrap();
    r.area = AreaKind::SelectedPolygon {
        feature: carto_catalog::FeatureBinding {
            layer_id: id,
            feature_id: 0,
            layer_revision: None,
        },
    };
    (s, dir, r)
}

#[test]
fn overture_district_proposal_uses_the_selected_polygon_and_never_starts_add() {
    let server = FaultServer::start();
    let (s, _dir, r) = district_setup(&server);
    let before = s.job_list().len();
    let propose = |area, filters| {
        s.catalog_propose(carto_catalog::ProposalRequest {
            text: "Get building outlines for this district".into(),
            area,
            dataset_ids: Vec::new(),
            filters,
        })
    };
    assert!(propose(AreaKind::MapExtent, Default::default()).is_err());
    let excluded = carto_catalog::SearchFilters {
        dataset_ids: vec!["overture.places".into()],
        ..Default::default()
    };
    assert!(propose(r.area.clone(), excluded).is_err());
    let proposal = propose(r.area, Default::default()).unwrap();
    assert!(proposal.area.footprint.is_some());
    assert_eq!(proposal.candidates.len(), 1);
    let c = &proposal.candidates[0];
    let p = s.catalog_plan(c.plan_request.clone()).unwrap();
    assert_eq!(c.dataset_id, "overture.buildings");
    assert_eq!(c.plan_id, p.plan_id);
    assert_eq!(p.overture_options().unwrap().fields, ["id", "geometry"]);
    assert!(p.overture_options().unwrap().split);
    assert!(c.summary.contains("256 MiB") && c.summary.contains("unknown"));
    assert_eq!(c.release_id, OVERTURE_RELEASE);
    assert!(server.requests().is_empty());
    assert_eq!(s.job_list().len(), before);
}

#[test]
fn overture_district_all_reviewed_types_use_their_own_credit_and_schema() {
    let server = FaultServer::start();
    let (mut s, _dir, mut r) = district_setup(&server);
    r.service_options = None;
    for product in [
        "addresses",
        "buildings",
        "building_parts",
        "connectors",
        "divisions",
        "water",
        "land_use",
        "places",
        "transportation",
    ] {
        r.dataset_id = format!("overture.{product}");
        let plan = s.catalog_plan(r.clone()).unwrap();
        let d = Catalog::bundled().describe(&r.dataset_id).unwrap();
        let added = s
            .run_acquisition(plan, JobRequest::default(), Default::default())
            .unwrap_or_else(|e| panic!("{product}: {e}"))
            .into_new()
            .unwrap();
        assert_eq!(added.snapshot.attribution, d.licence.attribution);
        assert_eq!(added.snapshot.licence, d.licence);
        let subset = added.snapshot.overture.unwrap();
        assert_eq!(subset.local_sha256.len(), 64);
        assert_eq!(
            subset.options.fields,
            d.columns.iter().map(|c| c.name.clone()).collect::<Vec<_>>()
        );
        assert_eq!(
            added.snapshot.delivered_count,
            Some(
                if matches!(
                    product,
                    "addresses" | "connectors" | "places" | "transportation"
                ) {
                    1
                } else {
                    3
                }
            )
        );
    }
}

#[test]
fn overture_district_stops_before_overrun_and_resumes_the_narrow_projection() {
    let server = FaultServer::start();
    let (mut s, dir, mut r) = district_setup(&server);
    let path = dir.path().join("District.bcarto");
    s.save_package(&path).unwrap();
    s.set_job_journal_directory(Some(dir.path().join("jobs")));
    let options = || AcquisitionOptions {
        limits: AcquisitionLimits {
            // 14,500 bytes of required metadata. With all optional fields
            // selected the two parts require 18,122 bytes. With height only
            // they need 17,419. Count actual ranges independently below.
            max_download_bytes: 17_500,
            chunk_bytes: 1024,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut wide = r.clone();
    wide.service_options = None;
    let before = s.project_json().unwrap();
    let full = s.catalog_plan(wide).unwrap();
    let failure = s.run_acquisition(full, JobRequest::default(), options());
    assert!(matches!(
        failure,
        Err(SessionError::Acquisition(
            AcquisitionFailure::SizeCap { .. }
        ))
    ));
    assert_eq!(s.project_json().unwrap(), before);
    let bytes = |requests: &[carto_testkit::catalog::server::LoggedRequest]| {
        requests
            .iter()
            .filter_map(range)
            .map(|(lo, hi)| hi - lo + 1)
            .sum::<u64>()
    };
    let first = server.requests();
    assert_eq!(bytes(&first), 14_500);

    r.area_rule = carto_catalog::AreaRule::Clip;
    let plan = s.catalog_plan(r).unwrap();
    assert_eq!(server.requests().len(), first.len());
    let registry = s.jobs();
    let job = Arc::new(OnceLock::<String>::new());
    let hook = job.clone();
    let mut interrupted = options();
    interrupted.stage_hook = Some(Arc::new(move |stage| {
        if stage == Stage::Verify {
            registry.cancel(hook.get().unwrap()).unwrap();
        }
    }));
    let snapshot = s
        .begin_acquisition(plan.clone(), JobRequest::default(), interrupted)
        .unwrap()
        .into_new()
        .unwrap();
    job.set(snapshot.job_id().to_string()).unwrap();
    assert!(matches!(snapshot.prepare(), Err(SessionError::Cancelled)));
    assert_eq!(s.project_json().unwrap(), before);
    let added = s
        .resume_acquisition(plan.clone(), job.get().unwrap(), options())
        .unwrap();
    let usage = s
        .catalog_transfer_status(&plan.plan_id)
        .unwrap()
        .attempt
        .unwrap()
        .usage;
    let log = server.requests();
    let requests = &log[first.len()..];
    assert_eq!(usage.requests, requests.len() as u64);
    assert_eq!(usage.observed_body_bytes, bytes(requests));
    assert_eq!(usage.observed_body_bytes, 17_419);
    assert_eq!(usage.reused_bytes, 17_419);
    assert!(usage.metadata_bytes >= 14_500);
    assert_eq!(added.snapshot.delivered_count, Some(3));
    assert!(added.duplicate_ids.is_empty());
    assert!(
        added
            .snapshot
            .resolved_assets
            .iter()
            .all(|a| a.sha256.is_none() && a.published_checksum.is_none())
    );
    let subset = added.snapshot.overture.as_ref().unwrap();
    assert_eq!(subset.options.fields, ["id", "height", "geometry"]);
    let table = carto_data::quote_ident(s.layer_table(&added.layer.id).unwrap().0);
    let db = s.database().unwrap();
    let actual = db
        .query_json(&format!(
            "SELECT id,height,round(ST_Area(geometry),10) AS area FROM {table} ORDER BY id"
        ))
        .unwrap();
    // Full scan of the original local files, no range or row group pruning.
    let scan = carto_data::quote_literal(dir.path().join("*.parquet").to_str().unwrap());
    let poly = carto_data::quote_literal(&plan.area.footprint.as_ref().unwrap().wkt);
    let sql = format!(
        "SELECT to_json(v) FROM (SELECT DISTINCT id,height,round(ST_Area(ST_Intersection(geometry::GEOMETRY,ST_GeomFromText({poly}))),10) AS area FROM read_parquet({scan},filename=true) WHERE (filename LIKE '%west.parquet' OR filename LIKE '%east.parquet') AND ST_Intersects(geometry::GEOMETRY,ST_GeomFromText({poly})) ORDER BY id) v"
    );
    let expected = db
        .conn()
        .prepare(&sql)
        .unwrap()
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(actual, expected);
    assert_eq!(actual.len(), 3);
    assert!(actual[0].contains("crossing") && actual[0].contains("12"));
    s.save_package(&path).unwrap();
    drop(s);
    let mut reopened = Session::open_package(&path).unwrap();
    let offline = |s: &mut Session| {
        s.run_offline_preparation(&added.layer.id, JobRequest::default(), Default::default())
    };
    let verified = offline(&mut reopened).unwrap().into_new().unwrap();
    assert_eq!(
        verified.verified_subset_sha256.as_deref(),
        Some(subset.local_sha256.as_str())
    );
    reopened
        .database()
        .unwrap()
        .conn()
        .execute_batch(&format!("UPDATE {table} SET height=99 WHERE id='left'"))
        .unwrap();
    assert!(offline(&mut reopened).is_err());
    assert_eq!(server.requests().len(), log.len());
}

#[test]
fn overture_district_refresh_shows_missing_ids_and_dropped_fields_before_apply() {
    let server = FaultServer::start();
    let (mut s, _dir, r) = district_setup(&server);
    let plan = s.catalog_plan(r).unwrap();
    let original = s
        .run_acquisition(plan, JobRequest::default(), Default::default())
        .unwrap()
        .into_new()
        .unwrap();
    let id = &original.layer.id;
    let before = s.project_json().unwrap();

    // An explicitly different test edition omits the east part and height,
    // and still offers unrequested fields that must stay unselected.
    let mut next = s.catalog().describe("overture.buildings").unwrap().clone();
    next.release.id = "synthetic-v2".into();
    next.columns.retain(|c| c.name != "height");
    next.set_part_index(vec![next.part_index[0].clone()]);
    let bundle = carto_catalog::DescriptorBundle {
        schema_version: carto_catalog::BUNDLE_SCHEMA_VERSION,
        cached_on: "2026-12-28".into(),
        descriptors: vec![next],
        include_census: false,
        include_hydrosheds: false,
    };
    s.set_acquisition_catalog(Arc::new(Catalog::from_bundle(bundle).unwrap()));
    let preview = s
        .run_refresh_preview(id, JobRequest::default(), Default::default())
        .unwrap()
        .into_new()
        .unwrap();
    assert!(!preview.same_release);
    assert_eq!(preview.removed, ["right"]);
    assert!(
        preview
            .schema
            .mapping
            .iter()
            .any(|item| item.from == "height" && item.kind == "dropped")
    );
    assert!(preview.schema.added.is_empty());
    assert_eq!(s.project_json().unwrap(), before);
    assert!(preview.analysis.has_baseline && preview.analysis.requires_review());
    let mut apply = RefreshApplyRequest {
        refresh_id: preview.refresh_id,
        edits: EditPolicy::KeepMine,
        mapping: None,
        review: None,
    };
    assert!(
        matches!(s.apply_refresh(apply.clone()), Err(SessionError::Validation(problems)) if problems.iter().any(|p| p.code == "review_required"))
    );
    assert_eq!(s.project_json().unwrap(), before);
    apply.review = Some(RefreshApproval {
        review_id: preview.analysis.review_id,
        decisions: vec![],
    });
    let outcome = s.apply_refresh(apply).unwrap();
    let receipt = outcome.snapshot.overture.unwrap();
    assert_eq!(receipt.options.fields, ["id", "geometry"]);
    assert!(receipt.options.split);
    assert_ne!(
        receipt.local_sha256,
        original.snapshot.overture.unwrap().local_sha256
    );
    s.undo().unwrap();
    assert_eq!(
        s.layer_source(id).unwrap().unwrap().snapshot.release.id,
        OVERTURE_RELEASE
    );
}

#[test]
fn hiking_recipe_uses_reviewed_overture_roles_and_skips_omitted_inputs() {
    let server = FaultServer::start();
    let (mut s, dir, r) = district_setup(&server);
    let input = crate::RecipePlanRequest {
        recipe_id: "hiking".into(),
        area: r.area,
        choices: std::collections::BTreeMap::from([
            ("relief".into(), carto_catalog::RecipeChoice::Omit),
            ("water".into(), carto_catalog::RecipeChoice::Omit),
        ]),
        keep_completed: false,
    };
    let plan = s.catalog_recipe_plan(input).unwrap();
    assert!(plan.acquirable, "{:?}", plan.missing_roles);
    assert!(server.requests().is_empty());
    let group = s
        .run_recipe(plan.clone(), JobRequest::default(), Default::default())
        .unwrap()
        .into_new()
        .unwrap();
    assert_eq!(group.recipe_plan_id, plan.recipe_plan_id);
    assert!(!group.partial);
    assert_eq!(
        group.roles.iter().map(|r| r.status).collect::<Vec<_>>(),
        [
            crate::RoleStatus::Omitted,
            crate::RoleStatus::Omitted,
            crate::RoleStatus::Added,
            crate::RoleStatus::Added
        ]
    );
    assert_eq!(server.requests_for("/district-v1/west.parquet").len(), 0);
    let path = dir.path().join("hiking.bcarto");
    s.undo().unwrap();
    assert!(!s.list_layers().iter().any(|l| l.id == group.group_id));
    s.redo().unwrap();
    s.save_package(&path).unwrap();
    drop(server);
    let reopened = Session::open_package(&path).unwrap();
    let children: Vec<_> = reopened
        .list_layers()
        .into_iter()
        .filter(|l| l.parent_id.as_ref() == Some(&group.group_id))
        .collect();
    assert_eq!(children.len(), 2);
    for (child, role) in children.iter().zip(&group.roles[2..]) {
        assert_eq!(Some(&child.id), role.layer_id.as_ref());
        let source = reopened.layer_source(&child.id).unwrap().unwrap();
        assert_eq!(Some(&source.snapshot), role.snapshot.as_ref());
        assert!(source.snapshot.attribution.is_some());
        assert_eq!(
            source.snapshot.edition_rights(reopened.catalog()).viewing,
            carto_catalog::UseDecision::Allowed
        );
        assert!(!child.locked);
        assert!(reopened.offline_readiness(Some(&child.id)).unwrap().ready);
    }
}
