//! WFS 2.0.0 and OGC API Features end to end (#349) against the #335
//! loopback fault server and the committed `ogc/` and `pages/` fixtures.
//! No public network; the live smoke tests at the end are `#[ignore]` and
//! need `CARTO_LIVE_PROVIDERS=1`.

use std::sync::{Arc, Mutex, OnceLock};

use carto_catalog::{GeographicBounds, ServiceAxisOrder, Stage};
use carto_testkit::catalog::conformance::{
    self, AoiFacts, Case, CaseControl, CommitFacts, ConformanceSubject, InstalledRoutes, PlanFacts,
    Refusal, RunFacts,
};
use carto_testkit::catalog::fixtures::{page_with_next, read, service_document};
use carto_testkit::catalog::server::{Fault, FaultServer, Resource};

use super::ogc_features::{
    Page, Paging, Traversal, first_request, traverse, usable_next, wfs_bbox, wfs_next,
};
use super::*;
use crate::catalog_service::tests::{route, serve_ogc, serve_wfs};
use crate::catalog_service::{query_value, wfs_url};
use crate::{AreaKind, Bbox, JobState, PlanRequest, ServiceDescription, ServiceLicence};

/// The places' box: every fixture feature lies inside.
const AREA: [f64; 4] = [10.0, 50.0, 10.1, 50.08];

fn json(bytes: Vec<u8>) -> Resource {
    Resource::new(bytes, "\"page\"", "application/geo+json")
}

/// A lon/lat map with one local layer (so it has a database), viewing
/// [`AREA`].
fn session() -> (Session, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let local = dir.path().join("square.geojson");
    std::fs::write(
        &local,
        r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"n":1},
        "geometry":{"type":"Polygon","coordinates":[[[9,49],[11,49],[11,51],[9,51],[9,49]]]}}]}"#,
    )
    .unwrap();
    let mut s = Session::new("Service");
    s.set_crs("EPSG:4326").unwrap();
    s.import_vector(&local, None).unwrap();
    s.set_view_extent(Bbox::new(AREA[0], AREA[1], AREA[2], AREA[3]))
        .unwrap();
    s.take_change_events();
    (s, dir)
}

/// Describe `base`, record a licence for its first dataset, and plan it
/// for the map extent.
fn describe_and_plan(s: &mut Session, base: &str) -> AcquisitionPlan {
    let d = s.catalog_describe_service(base).unwrap();
    licence_and_plan(s, &d.datasets[0].id)
}

fn licence_and_plan(s: &mut Session, id: &str) -> AcquisitionPlan {
    // Blocked until the user enters the licence they checked.
    let blocked = plan(s, id);
    assert!(!blocked.acquirable);
    assert!(matches!(
        blocked.blockers[..],
        [Blocker::LicenceToCheck { .. }]
    ));
    review_and_plan(s, id)
}

fn review_and_plan(s: &mut Session, id: &str) -> AcquisitionPlan {
    s.set_service_licence(
        id,
        ServiceLicence {
            publication: None,
            name: "CC0-1.0".into(),
            attribution: "Fixture service".into(),
            url: None,
            note: None,
            permits_storage: false,
        },
    )
    .unwrap();
    let plan = plan(s, id);
    assert!(plan.acquirable, "{:?}", plan.blockers);
    plan
}

fn plan(s: &Session, id: &str) -> AcquisitionPlan {
    s.catalog_plan(PlanRequest {
        area_rule: Default::default(),
        dataset_id: id.into(),
        area: AreaKind::MapExtent,
        clip: true,
        layer_name: None,
        credential: CredentialRef::None,
        zoom: None,
        service_options: None,
        ogc_imagery: None,
    })
    .unwrap()
}

/// The OGC items route of the first page, as the job sends it.
fn ogc_first_route(plan: &AcquisitionPlan, s: &Session) -> String {
    let d = s.catalog().describe(&plan.dataset_id).unwrap();
    route(&first_request(
        d.service.as_ref().unwrap(),
        &plan.area.bounds,
    ))
}

/// Serve the three `pages/` fixtures as the OGC collection's items: the
/// first at the job's first request, then `/ogc/next/2` and `/ogc/next/3`.
fn serve_items(server: &FaultServer, first: &str) {
    server.set_resource(
        first,
        json(page_with_next(1, Some(&server.url("/ogc/next/2")))),
    );
    server.set_resource(
        "/ogc/next/2",
        json(page_with_next(2, Some(&server.url("/ogc/next/3")))),
    );
    server.set_resource("/ogc/next/3", json(page_with_next(3, None)));
}

fn last_job(s: &Session) -> crate::JobRecord {
    s.job_list()
        .into_iter()
        .rev()
        .find(|j| j.operation_id.as_deref() == Some(ACQUISITION_OPERATION))
        .expect("an acquisition job")
}

fn run(s: &mut Session, plan: AcquisitionPlan) -> Result<AcquisitionOutcome, SessionError> {
    s.run_acquisition(plan, JobRequest::default(), AcquisitionOptions::default())
        .map(|started| started.into_new().unwrap())
}

/// Asserts a failure that published nothing, with `needle` in the job's
/// diagnostic; returns the diagnostic.
fn refused_and_nothing_added(s: &mut Session, plan: AcquisitionPlan, needle: &str) -> String {
    let before = s.project_json().unwrap();
    let undo = s.undo_label().map(str::to_owned);
    let error = run(s, plan).expect_err("the acquisition fails");
    let record = last_job(s);
    assert_eq!(record.state, JobState::Failed, "{error}");
    let diagnostic = record.diagnostic.unwrap_or_default();
    assert!(
        diagnostic.contains(needle),
        "{needle:?} not in {diagnostic:?}"
    );
    assert_eq!(s.project_json().unwrap(), before);
    assert_eq!(s.undo_label().map(str::to_owned), undo);
    diagnostic
}

/// #349's slice on loopback: an OGC API collection paged through its next
/// links is one undoable layer whose snapshot names the service, the
/// request and the retrieval date.
#[test]
fn ogc_paged_items_follow_next_links_as_one_undo_step() {
    let server = FaultServer::start();
    let base = serve_ogc(&server);
    let (mut s, _dir) = session();
    let plan = describe_and_plan(&mut s, &base);
    let first = ogc_first_route(&plan, &s);
    assert_eq!(
        first,
        "/ogc/collections/places/items?bbox=10,50,10.1,50.08&limit=1000"
    );
    serve_items(&server, &first);
    let names: Vec<String> = s.list_layers().into_iter().map(|l| l.name).collect();
    let outcome = run(&mut s, plan.clone()).unwrap();
    let snapshot = &outcome.snapshot;
    assert_eq!(snapshot.provider_id, "ogc-features");
    assert_eq!(snapshot.delivered_count, Some(7));
    assert_eq!(snapshot.completeness, Completeness::Complete);
    assert_eq!(snapshot.delivered_detail, None);
    assert_eq!(snapshot.requested_detail, None);
    assert_eq!(snapshot.retrieved_on, utc_today());
    assert_eq!(snapshot.licence.name.as_deref(), Some("CC0-1.0"));
    // The capabilities document, then one asset per page, without queries.
    let locations: Vec<&str> = snapshot
        .resolved_assets
        .iter()
        .map(|a| a.location.as_str())
        .collect();
    assert_eq!(
        locations,
        [
            base.as_str(),
            &server.url("/ogc/collections/places/items"),
            &server.url("/ogc/next/2"),
            &server.url("/ogc/next/3"),
        ]
    );
    assert!(
        snapshot
            .resolved_assets
            .iter()
            .all(|a| a.sha256.is_some() && a.bytes.is_some())
    );
    assert_eq!(
        snapshot.transformations[0],
        format!(
            "requested items of places bbox=10,50,10.1,50.08 limit=1000 (OGC API Features 1.0) \
             on {}",
            utc_today()
        )
    );
    assert_eq!(
        snapshot.transformations.last().map(String::as_str),
        Some(carto_catalog::KEPT_INTERSECTING_AREA)
    );
    assert_eq!(snapshot.feature_key.as_ref().unwrap().column, "feature_id");
    assert!(outcome.duplicate_ids.is_empty());
    // The service's ids are kept as feature_id.
    let layer_id: carto_core::LayerId = outcome.layer.id.parse().unwrap();
    let table = match &s.project().layer(layer_id).unwrap().kind {
        carto_core::LayerKind::Vector {
            source: carto_core::VectorSource::Table { table, .. },
            ..
        } => table.clone(),
        other => panic!("{other:?}"),
    };
    let ids = s
        .database()
        .unwrap()
        .query_json(&format!(
            "SELECT feature_id, name FROM \"{table}\" ORDER BY feature_id"
        ))
        .unwrap();
    assert_eq!(ids.len(), 7);
    assert!(
        ids[0].contains("\"P1\"") && ids[0].contains("Page place P1"),
        "{ids:?}"
    );
    // One Undo step.
    assert_eq!(s.undo_label(), Some("Add “Fixture service places”"));
    s.undo().unwrap();
    let after: Vec<String> = s.list_layers().into_iter().map(|l| l.name).collect();
    assert_eq!(after, names);
    s.redo().unwrap();
    // The job's result is the shared shape.
    let result = last_job(&s).result.unwrap();
    assert_eq!(result["snapshot"]["provider_id"], "ogc-features");
    assert!(result.get("layer_id").is_some() && result.get("duplicate_ids").is_some());
    // Offline: its data is in the project; the service's answers are not
    // files to pin, and nothing is requested for them.
    let readiness = s.offline_readiness(Some(&outcome.layer.id)).unwrap();
    let layer = &readiness.layers[0];
    assert_eq!(layer.state, crate::OfflineState::Offline);
    let gaps = serde_json::to_value(&layer.source_pinning).unwrap();
    assert!(gaps.to_string().contains("\"live_service\""), "{gaps}");
}

#[test]
fn ogc_malformed_or_other_host_next_link_is_partial_and_adds_nothing() {
    for (next, why) in [
        ("not a url", "not usable"),
        ("http://203.0.113.9/ogc/next/2", "not the service's"),
        ("ftp://127.0.0.1/ogc/next/2", "not http(s)"),
    ] {
        let server = FaultServer::start();
        let base = serve_ogc(&server);
        let (mut s, _dir) = session();
        let plan = describe_and_plan(&mut s, &base);
        let first = ogc_first_route(&plan, &s);
        server.set_resource(&first, json(page_with_next(1, Some(next))));
        let diagnostic = refused_and_nothing_added(
            &mut s,
            plan,
            "incomplete: the service's next link is not usable",
        );
        assert!(diagnostic.contains(why), "{next}: {diagnostic}");
        // The other host was never contacted (it is not the fault server).
        assert!(server.requests_for("/ogc/next/2").is_empty());
    }
    // An https service's next link to plain http on the same host would
    // send the area's bbox in plaintext: refused, as describe refuses a
    // plain-http service off this Mac. (The fault server is loopback http,
    // so the rule is checked on the link itself.)
    let downgrade =
        usable_next("http://example.org/ogc/next/2?bbox=1,2,3,4", "example.org").unwrap_err();
    assert!(downgrade.contains("plain http"), "{downgrade}");
    assert!(!downgrade.contains("bbox"), "{downgrade}");
    assert_eq!(
        usable_next("https://example.org/ogc/next/2", "example.org").as_deref(),
        Ok("https://example.org/ogc/next/2")
    );
    // Plain http stays allowed on this Mac (the loopback fixtures).
    assert!(usable_next("http://127.0.0.1:9/ogc/next/2", "127.0.0.1:9").is_ok());
    assert!(usable_next("http://localhost:9/ogc/next/2", "localhost:9").is_ok());
}

#[test]
fn ogc_an_invalid_page_cannot_end_an_uncounted_traversal_as_complete() {
    let server = FaultServer::start();
    let base = serve_ogc(&server);
    let (mut s, _dir) = session();
    let plan = describe_and_plan(&mut s, &base);
    let first = ogc_first_route(&plan, &s);
    let mut page: serde_json::Value = serde_json::from_slice(&page_with_next(1, None)).unwrap();
    page.as_object_mut().unwrap().remove("numberMatched");
    page["links"] = serde_json::json!({"rel": "next", "href": "/ogc/next/2"});
    server.set_resource(&first, json(serde_json::to_vec(&page).unwrap()));
    refused_and_nothing_added(&mut s, plan.clone(), "incomplete: invalid page links");
    page["links"] = serde_json::json!([{"rel": "next"}]);
    server.set_resource(&first, json(serde_json::to_vec(&page).unwrap()));
    refused_and_nothing_added(&mut s, plan.clone(), "the next link lacks a URL");
    page["links"] = serde_json::json!([]);
    page["features"][1] = "not a feature".into();
    server.set_resource(&first, json(serde_json::to_vec(&page).unwrap()));
    refused_and_nothing_added(&mut s, plan, "a GeoJSON feature is not an object");
}

#[test]
fn ogc_invalid_counts_cannot_hide_missing_features() {
    let server = FaultServer::start();
    let base = serve_ogc(&server);
    let (mut s, _dir) = session();
    let plan = describe_and_plan(&mut s, &base);
    let first = ogc_first_route(&plan, &s);
    for (matched, returned, reason) in [
        ("7", "3", "received 3 of the 7 features"),
        ("invalid", "3", "invalid numberMatched"),
        ("3", "-1", "invalid numberReturned"),
        ("3", "4", "feature count differs from numberReturned"),
    ] {
        let mut page: serde_json::Value = serde_json::from_slice(&page_with_next(1, None)).unwrap();
        page["numberMatched"] = matched.into();
        page["numberReturned"] = returned.into();
        server.set_resource(&first, json(serde_json::to_vec(&page).unwrap()));
        refused_and_nothing_added(&mut s, plan.clone(), reason);
    }
}

/// numberMatched 10 with 7 delivered: never complete; the reason is the
/// job's diagnostic.
#[test]
fn ogc_capped_number_matched_is_partial_and_adds_nothing() {
    let server = FaultServer::start();
    let base = serve_ogc(&server);
    let (mut s, _dir) = session();
    let plan = describe_and_plan(&mut s, &base);
    let first = ogc_first_route(&plan, &s);
    serve_items(&server, &first);
    let capped = |n: usize, next: Option<String>| {
        let mut page: serde_json::Value =
            serde_json::from_slice(&page_with_next(n, next.as_deref())).unwrap();
        page["numberMatched"] = 10.into();
        json(serde_json::to_vec(&page).unwrap())
    };
    server.set_resource(&first, capped(1, Some(server.url("/ogc/next/2"))));
    server.set_resource("/ogc/next/2", capped(2, Some(server.url("/ogc/next/3"))));
    server.set_resource("/ogc/next/3", capped(3, None));
    let diagnostic =
        refused_and_nothing_added(&mut s, plan, "incomplete: received 7 of the 10 features");
    assert!(
        diagnostic.starts_with("verification failed: incomplete:"),
        "{diagnostic}"
    );
}

#[test]
fn ogc_next_link_cycle_is_partial() {
    let server = FaultServer::start();
    let base = serve_ogc(&server);
    let (mut s, _dir) = session();
    let plan = describe_and_plan(&mut s, &base);
    let first = ogc_first_route(&plan, &s);
    serve_items(&server, &first);
    server.set_resource(
        "/ogc/next/2",
        json(page_with_next(2, Some(&server.url(&first)))),
    );
    refused_and_nothing_added(
        &mut s,
        plan,
        "incomplete: the service's next link leads back to page 1",
    );
}

#[test]
fn map_service_surplus_features_are_incomplete_even_when_zero_matched() {
    let server = FaultServer::start();
    let base = serve_ogc(&server);
    let (mut s, _dir) = session();
    for matched in [0, 1] {
        let plan = describe_and_plan(&mut s, &base);
        let first = ogc_first_route(&plan, &s);
        let mut page: serde_json::Value = serde_json::from_slice(&page_with_next(1, None)).unwrap();
        page["numberMatched"] = matched.into();
        server.set_resource(&first, json(serde_json::to_vec(&page).unwrap()));
        refused_and_nothing_added(
            &mut s,
            plan,
            &format!("more than the {matched} the service matched"),
        );
    }
}

#[test]
fn ogc_mismatched_number_returned_cannot_publish_a_complete_snapshot() {
    let server = FaultServer::start();
    let base = serve_ogc(&server);
    let (mut s, _dir) = session();
    let plan = describe_and_plan(&mut s, &base);
    serve_items(&server, &ogc_first_route(&plan, &s));
    let mut page: serde_json::Value = serde_json::from_slice(&page_with_next(3, None)).unwrap();
    page["numberReturned"] = 2.into();
    server.set_resource("/ogc/next/3", json(serde_json::to_vec(&page).unwrap()));
    refused_and_nothing_added(
        &mut s,
        plan,
        "incomplete: the feature count differs from numberReturned",
    );
}

/// Duplicate feature IDs, including edits during a traversal, never
/// publish two rows under one key or claim completeness.
#[test]
fn ogc_duplicate_ids_are_reported_but_repeats_are_unstable_paging() {
    let server = FaultServer::start();
    let base = serve_ogc(&server);
    let (mut s, _dir) = session();
    let plan = describe_and_plan(&mut s, &base);
    let first = ogc_first_route(&plan, &s);
    // Unknown total. Refuse both ID reuse and an exact replay independently
    // of the service count. IDs are untrusted and must stay out of diagnostics.
    let unknown = |n, next: Option<String>| {
        let mut page: serde_json::Value =
            serde_json::from_slice(&page_with_next(n, next.as_deref())).unwrap();
        page.as_object_mut().unwrap().remove("numberMatched");
        page
    };
    let mut p1 = unknown(1, Some(server.url("/ogc/next/2")));
    p1["features"][0]["id"] = "https://service.test/query?key=private".into();
    let p2 = unknown(2, Some(server.url("/ogc/next/3")));
    server.set_resource(&first, json(serde_json::to_vec(&p1).unwrap()));
    server.set_resource("/ogc/next/2", json(serde_json::to_vec(&p2).unwrap()));
    let with_feature = |feature: serde_json::Value| {
        let mut page = unknown(3, None);
        page["features"][0] = feature;
        json(serde_json::to_vec(&page).unwrap())
    };
    let mut changed = p1["features"][0].clone();
    changed["properties"]["name"] = "Another P1".into();
    server.set_resource("/ogc/next/3", with_feature(changed));
    refused_and_nothing_added(&mut s, plan, "incomplete: 1 repeated feature IDs");

    // The same P1, byte for byte, again on page 3.
    let plan = describe_and_plan(&mut s, &base);
    let identical = p1["features"][0].clone();
    server.set_resource("/ogc/next/3", with_feature(identical));
    let detail = refused_and_nothing_added(
        &mut s,
        plan,
        "incomplete: unstable paging: the same feature on pages 1 and 3",
    );
    assert!(!detail.contains("private"));
}

/// Review of #820: an edit while paging shifts P1 onto page 3 (other
/// content) and P7 is skipped. Seven features arrive, as many as the
/// service matched, but only six distinct ones: never Complete.
#[test]
fn ogc_duplicate_ids_never_make_up_for_a_missing_feature() {
    let server = FaultServer::start();
    let base = serve_ogc(&server);
    let (mut s, _dir) = session();
    let plan = describe_and_plan(&mut s, &base);
    let first = ogc_first_route(&plan, &s);
    serve_items(&server, &first);
    let mut p1: serde_json::Value =
        serde_json::from_slice(&page_with_next(1, Some(&server.url("/ogc/next/2")))).unwrap();
    p1["features"][0]["id"] = "https://service.test/query?key=private".into();
    server.set_resource(&first, json(serde_json::to_vec(&p1).unwrap()));
    let mut changed = p1["features"][0].clone();
    changed["properties"]["name"] = "Edited P1".into();
    let mut p3: serde_json::Value = serde_json::from_slice(&page_with_next(3, None)).unwrap();
    p3["features"] = serde_json::Value::Array(vec![changed]);
    server.set_resource("/ogc/next/3", json(serde_json::to_vec(&p3).unwrap()));
    let detail = refused_and_nothing_added(
        &mut s,
        plan,
        "incomplete: received 6 distinct features of the 7 the service matched (1 with a \
         repeated id)",
    );
    assert!(!detail.contains("private"));
}

/// Review of #820: a page redirected to another host is refused before
/// anything (the area's bbox included) reaches that host.
#[test]
fn ogc_redirect_to_another_host_is_refused() {
    let server = FaultServer::start();
    let elsewhere = FaultServer::start();
    let base = serve_ogc(&server);
    let (mut s, dir) = session();
    s.set_job_journal_directory(Some(dir.path().join("jobs")));
    let plan = describe_and_plan(&mut s, &base);
    let first = ogc_first_route(&plan, &s);
    serve_items(&server, &first);
    elsewhere.set_resource("/items", json(page_with_next(3, None)));
    server.script(
        &first,
        vec![Fault::Status {
            code: 307,
            body: b"redirect body".to_vec(),
            headers: vec![("Location".into(), "/ogc/moved".into())],
        }],
    );
    server.script(
        "/ogc/moved",
        vec![Fault::Redirect {
            code: 302,
            location: elsewhere.url("/items?bbox=10,50,10.1,50.08"),
        }],
    );
    let before = server.requests().len();
    refused_and_nothing_added(&mut s, plan.clone(), "another host");
    assert!(elsewhere.requests().is_empty());
    let status = s.catalog_transfer_status(&plan.plan_id).unwrap();
    let usage = status.attempt.unwrap().usage;
    let sent = &server.requests()[before..];
    assert_eq!(sent.len(), 6, "four service documents and two hops");
    assert_eq!(usage.requests, sent.len() as u64);
    assert_eq!(
        usage.observed_body_bytes,
        sent.iter().map(|r| r.sent_body_bytes as u64).sum::<u64>()
    );
    assert_eq!(usage.checkpoint_bytes, 0);
    assert_eq!(usage.staged_bytes, 0);
}

#[test]
fn ogc_missing_ids_fail_with_a_key_and_pass_without_one() {
    let server = FaultServer::start();
    let base = serve_ogc(&server);
    let (mut s, _dir) = session();
    let plan = describe_and_plan(&mut s, &base);
    let first = ogc_first_route(&plan, &s);
    serve_items(&server, &first);
    let mut page: serde_json::Value =
        serde_json::from_slice(&page_with_next(2, Some(&server.url("/ogc/next/3")))).unwrap();
    page["features"][1].as_object_mut().unwrap().remove("id");
    server.set_resource("/ogc/next/2", json(serde_json::to_vec(&page).unwrap()));
    refused_and_nothing_added(&mut s, plan, "feature 2 on page 2 has no id");

    // A collection whose sample had no id declares no key: nothing is refused.
    let mut sample: serde_json::Value = serde_json::from_slice(&page_with_next(1, None)).unwrap();
    for f in sample["features"].as_array_mut().unwrap() {
        f.as_object_mut().unwrap().remove("id");
    }
    server.set_resource(
        "/ogc/collections/places/items?limit=1",
        json(serde_json::to_vec(&sample).unwrap()),
    );
    let plan = describe_and_plan(&mut s, &base);
    assert!(
        s.catalog()
            .describe(&plan.dataset_id)
            .unwrap()
            .feature_key
            .is_none()
    );
    let outcome = run(&mut s, plan).unwrap();
    assert_eq!(outcome.snapshot.feature_key, None);
    assert_eq!(outcome.snapshot.delivered_count, Some(7));
}

/// WFS GeoJSON pages by STARTINDEX: the literal requests and the
/// recorded request.
#[test]
fn ogc_wfs_json_pages_by_startindex_with_a_lat_lon_bbox() {
    let server = FaultServer::start();
    let base = serve_wfs(&server, "ogc/wfs-capabilities.xml");
    let (mut s, _dir) = session();
    let plan = describe_and_plan(&mut s, &base);
    let page = |start: u32| {
        route(&wfs_url(
            &base,
            "GetFeature",
            &[
                ("TYPENAMES", query_value("fx:places")),
                ("COUNT", "2".into()),
                ("STARTINDEX", start.to_string()),
                ("BBOX", "50,10,50.08,10.1,urn:ogc:def:crs:EPSG::4326".into()),
                ("SRSNAME", query_value("urn:ogc:def:crs:EPSG::4326")),
                ("OUTPUTFORMAT", query_value("application/json")),
            ],
        ))
    };
    server.set_resource(&page(0), json(read("ogc/wfs-page-1.json")));
    // A decimal string count still terminates at the last known match.
    server.set_resource(&page(2), wfs_json_page("ogc/wfs-page-2.json", Some("4")));
    let outcome = run(&mut s, plan).unwrap();
    assert_eq!(outcome.snapshot.provider_id, "wfs");
    assert_eq!(outcome.snapshot.delivered_count, Some(4));
    // The literal lat/lon BBOX went on the wire.
    let sent = server.requests_for(&page(0));
    assert_eq!(sent.len(), 1);
    assert!(
        sent[0]
            .route
            .contains("BBOX=50,10,50.08,10.1,urn:ogc:def:crs:EPSG::4326")
    );
    assert_eq!(server.requests_for(&page(2)).len(), 1);
    assert!(server.requests_for(&page(4)).is_empty());
    assert_eq!(
        outcome.snapshot.transformations[0],
        format!(
            "requested GetFeature TYPENAMES=fx:places BBOX=50,10,50.08,10.1,\
             urn:ogc:def:crs:EPSG::4326 COUNT=2 STARTINDEX=0 SRSNAME=urn:ogc:def:crs:EPSG::4326 \
             OUTPUTFORMAT=application/json (WFS 2.0.0) on {}",
            utc_today()
        )
    );
    // The fixture pages are lon/lat GeoJSON: nothing was turned round.
    assert!(
        !outcome
            .snapshot
            .transformations
            .iter()
            .any(|t| t.contains("turned"))
    );
    let area = outcome.snapshot.delivered_area.unwrap();
    assert!(
        (area.west - 10.012).abs() < 1e-9 && (area.south - 50.012).abs() < 1e-9,
        "{area:?}"
    );
    // The capabilities document is the first asset, then the two pages.
    assert_eq!(outcome.snapshot.resolved_assets.len(), 3);
    assert_eq!(outcome.snapshot.resolved_assets[1].location, base);
}

/// The request estimate is a lower bound, and the requests the job makes
/// are at least that many: OGC API reads the landing page, conformance,
/// the collection and queryables before its three pages.
#[test]
fn ogc_request_estimate_is_a_lower_bound_of_what_the_job_sends() {
    let server = FaultServer::start();
    let base = serve_ogc(&server);
    let (mut s, _dir) = session();
    let plan = describe_and_plan(&mut s, &base);
    let estimate = plan.estimates.requests.clone();
    let reason = estimate.reason.clone().unwrap_or_default();
    assert!(reason.starts_with("at least"), "{reason}");
    assert!(reason.contains("queryables"), "{reason}");
    // The collection's 7 features fit one page of 1000: 4 + 1.
    assert_eq!(estimate.value, Some(5));
    let first = ogc_first_route(&plan, &s);
    serve_items(&server, &first);
    let before = server.requests().len();
    run(&mut s, plan).unwrap();
    let sent = server.requests().len() - before;
    // The service capped its pages at 3: 4 documents, then 3 pages.
    assert_eq!(sent, 7);
    assert!(estimate.value.unwrap() <= sent as u64);
}

/// The WFS fixtures' pages, served at their STARTINDEX routes.
fn wfs_page_route(base: &str, page_size: u32, start: u64, json: bool) -> String {
    let format = if json {
        "application/json"
    } else {
        "application/gml+xml; version=3.2"
    };
    route(&wfs_url(
        base,
        "GetFeature",
        &[
            ("TYPENAMES", query_value("fx:places")),
            ("COUNT", page_size.to_string()),
            ("STARTINDEX", start.to_string()),
            ("BBOX", "50,10,50.08,10.1,urn:ogc:def:crs:EPSG::4326".into()),
            ("SRSNAME", query_value("urn:ogc:def:crs:EPSG::4326")),
            ("OUTPUTFORMAT", query_value(format)),
        ],
    ))
}

/// An unchanged capabilities digest and page ETag do not pin a live
/// collection. After a lost connection, only a reviewed restart may send
/// anything. Both paging protocols must read a new first page.
#[test]
fn service_pages_restart_from_the_first_request_after_reopen() {
    for wfs in [false, true] {
        let server = FaultServer::start();
        let base = if wfs {
            serve_wfs(&server, "ogc/wfs-capabilities.xml")
        } else {
            serve_ogc(&server)
        };
        let (mut s, dir) = session();
        let package = dir.path().join("map.bcarto");
        let journal = dir.path().join("jobs");
        s.save_package(&package).unwrap();
        s.set_job_journal_directory(Some(journal.clone()));
        let plan = describe_and_plan(&mut s, &base);
        let first = ogc_first_route(&plan, &s);
        let (second, old_page) = if wfs {
            (
                wfs_page_route(&base, 2, 2, true),
                read("ogc/wfs-page-1.json"),
            )
        } else {
            let old = "/ogc/next/old?cursor=private";
            (old.to_owned(), page_with_next(1, Some(&server.url(old))))
        };
        server.set_resource(&first, json(old_page.clone()));
        server.script(&second, vec![Fault::Reset]);
        let requests = server.requests().len();
        let before = s.project_json().unwrap();
        assert!(run(&mut s, plan.clone()).is_err());
        assert_eq!(s.project_json().unwrap(), before);
        let paused = s.catalog_transfer_status(&plan.plan_id).unwrap();
        assert!(!paused.can_resume && paused.delivery.is_none());
        let status = serde_json::to_string(&paused).unwrap();
        assert!(!status.contains("private") && !status.contains(&base));
        let prior = paused.attempt.unwrap();
        assert_eq!(prior.state, carto_catalog::TransferState::Paused);
        assert_eq!(
            prior.usage.requests,
            (server.requests().len() - requests) as u64
        );
        assert_eq!(prior.usage.staged_bytes, old_page.len() as u64);
        assert_eq!(prior.usage.checkpoint_bytes, 0);
        assert_eq!(prior.usage.reused_bytes, 0);
        assert!(prior.usage.reserved_body_bytes > prior.usage.observed_body_bytes);
        drop(s);

        let requests = server.requests().len();
        let mut reopened = Session::open_package(&package).unwrap();
        reopened.set_job_journal_directory(Some(journal));
        assert_eq!(
            reopened
                .catalog_transfer_status(&plan.plan_id)
                .unwrap()
                .attempt
                .unwrap(),
            prior
        );
        assert_eq!(server.requests().len(), requests, "reopening is offline");
        // Descriptors and licence review are session-local. Reconnect explicitly.
        let reviewed = describe_and_plan(&mut reopened, &base);
        assert_eq!(reviewed.plan_id, plan.plan_id);
        let requests = server.requests().len();
        assert!(run(&mut reopened, reviewed.clone()).is_err());
        assert!(
            reopened
                .resume_acquisition(reviewed.clone(), &prior.job_id, Default::default())
                .is_err()
        );
        assert!(
            reopened
                .restart_acquisition(reviewed.clone(), "another-job", Default::default())
                .is_err()
        );
        assert_eq!(server.requests().len(), requests);

        // Change the first page (same ETag) and rotate the OGC cursor.
        let mut fresh: serde_json::Value = serde_json::from_slice(&old_page).unwrap();
        fresh["features"][0]["properties"]["name"] = "Changed before restart".into();
        if wfs {
            // GetCapabilities may include a new generation timestamp on
            // every read, even though the terms and feature type agree.
            let caps = String::from_utf8(service_document("ogc/wfs-capabilities.xml", &base))
                .unwrap()
                .replace(
                    "<wfs:WFS_Capabilities ",
                    "<wfs:WFS_Capabilities timeStamp=\"2026-10-20T00:00:00Z\" ",
                );
            server.set_resource(
                &route(&crate::catalog_service::wfs_capabilities_url(&base)),
                Resource::new(caps.into_bytes(), "\"new\"", "application/xml"),
            );
            server.set_resource(&second, json(read("ogc/wfs-page-2.json")));
        } else {
            fresh["links"][0]["href"] = server.url("/ogc/next/2").into();
            serve_items(&server, &first);
        }
        let bytes = serde_json::to_vec(&fresh).unwrap();
        let digest = crate::catalog_service::sha256_hex(&bytes);
        server.set_resource(&first, json(bytes));
        let added = reopened
            .restart_acquisition(reviewed, &prior.job_id, Default::default())
            .unwrap();
        assert_eq!(server.requests_for(&first).len(), 2);
        if !wfs {
            assert_eq!(server.requests_for(&second).len(), 1, "old cursor replayed");
        }
        assert_eq!(
            added.snapshot.resolved_assets[1].sha256.as_ref(),
            Some(&digest)
        );
        assert_eq!(
            added.snapshot.delivered_count,
            Some(if wfs { 4 } else { 7 })
        );
        let done = reopened.catalog_transfer_status(&plan.plan_id).unwrap();
        assert_eq!(done.delivery.unwrap().layer_id, added.layer.id);
        let attempt = done.attempt.unwrap();
        assert_ne!(attempt.job_id, prior.job_id);
        let usage = attempt.usage;
        assert_eq!(usage.requests, (server.requests().len() - requests) as u64);
        assert_eq!(usage.checkpoint_bytes, 0);
        assert_eq!(usage.reused_bytes, 0);
        let page_bytes: u64 = added
            .snapshot
            .resolved_assets
            .iter()
            .skip(1)
            .map(|asset| asset.bytes.unwrap())
            .sum();
        assert!(
            usage.observed_body_bytes > page_bytes,
            "include service documents"
        );
        assert!(usage.metadata_bytes > usage.observed_body_bytes - page_bytes);
        assert!(usage.observed_wire_bytes > usage.observed_body_bytes);
        assert!(usage.staged_bytes > page_bytes, "include merged output");
        assert!(usage.staged_bytes <= done.budget.scratch_bytes);
        assert!(usage.peak_buffer_bytes <= done.budget.buffer_bytes);
    }
}

#[test]
fn service_restart_rechecks_the_terms_before_requesting_any_page() {
    for licence in [
        None,
        Some("https://example.org/terms?private=abc"),
        Some("/terms?private=abc"),
    ] {
        let wfs = licence.is_none();
        let server = FaultServer::start();
        let base = if wfs {
            serve_wfs(&server, "ogc/wfs-capabilities.xml")
        } else {
            serve_ogc(&server)
        };
        let (mut s, dir) = session();
        s.set_job_journal_directory(Some(dir.path().join("jobs")));
        let reviewed = describe_and_plan(&mut s, &base);
        let first = ogc_first_route(&reviewed, &s);
        server.script(&first, vec![Fault::Reset]);
        let before = s.project_json().unwrap();
        assert!(run(&mut s, reviewed.clone()).is_err());
        let prior = s
            .catalog_transfer_status(&reviewed.plan_id)
            .unwrap()
            .attempt
            .unwrap();
        if let Some(href) = licence {
            let changed =
                serde_json::json!({"id":"places","links":[{"rel":"license","href":href}]});
            server.set_resource(
                "/ogc/collections/places",
                json(serde_json::to_vec(&changed).unwrap()),
            );
        } else {
            let caps = String::from_utf8(service_document("ogc/wfs-capabilities.xml", &base))
                .unwrap()
                .replace("<ows:Fees>none", "<ows:Fees>New terms per download");
            server.set_resource(
                &route(&crate::catalog_service::wfs_capabilities_url(&base)),
                Resource::new(caps.into_bytes(), "\"fixture\"", "application/xml"),
            );
        }
        let count = server.requests().len();
        let error = s
            .restart_acquisition(reviewed, &prior.job_id, Default::default())
            .unwrap_err();
        assert!(
            error.to_string().contains("the advertised terms changed"),
            "{error}"
        );
        assert!(!error.to_string().contains("private"));
        assert_eq!(server.requests_for(&first).len(), 1);
        assert_eq!(server.requests().len() - count, if wfs { 1 } else { 3 });
        assert_eq!(s.project_json().unwrap(), before);
    }
}

#[test]
fn collection_terms_bind_the_edition_even_when_the_landing_page_is_unchanged() {
    let server = FaultServer::start();
    let base = serve_ogc(&server);
    let (mut s, _dir) = session();
    let original = s
        .catalog_describe_service(&base)
        .unwrap()
        .datasets
        .remove(0);
    let mut list: serde_json::Value =
        serde_json::from_slice(&read("ogc/collections.json")).unwrap();
    list["collections"][0]["links"] = serde_json::json!([
        {"rel":"license", "href":"https://example.org/use"},
        {"rel":"license", "href":"/credit/v1"}
    ]);
    server.set_resource("/ogc/collections", json(serde_json::to_vec(&list).unwrap()));
    let updated = s
        .catalog_describe_service(&base)
        .unwrap()
        .datasets
        .remove(0);
    assert_eq!(updated.id, original.id);
    assert_ne!(updated.release.id, original.release.id);
    let plan = review_and_plan(&mut s, &updated.id);
    let first = ogc_first_route(&plan, &s);
    // The collection detail route still advertises no terms.
    refused_and_nothing_added(&mut s, plan.clone(), "the advertised terms changed");
    assert!(server.requests_for(&first).is_empty());
    let collection = &mut list["collections"][0];
    let mut changed = collection.clone();
    changed["links"][1]["href"] = serde_json::json!("/credit/v2");
    server.set_resource(
        "/ogc/collections/places",
        json(serde_json::to_vec(&changed).unwrap()),
    );
    refused_and_nothing_added(&mut s, plan.clone(), "the advertised terms changed");
    assert!(server.requests_for(&first).is_empty());
    collection["links"].as_array_mut().unwrap().reverse();
    server.set_resource(
        "/ogc/collections/places",
        json(serde_json::to_vec(collection).unwrap()),
    );
    serve_items(&server, &first);
    let outcome = run(&mut s, plan).unwrap();
    assert_eq!(outcome.snapshot.release.id, updated.release.id);
}

#[test]
fn a_live_service_cannot_publish_a_partial_page_or_mix_match_counts() {
    let server = FaultServer::start();
    let base = serve_ogc(&server);
    let (mut s, dir) = session();
    s.set_job_journal_directory(Some(dir.path().join("jobs")));
    let reviewed = describe_and_plan(&mut s, &base);
    let first = ogc_first_route(&reviewed, &s);
    let page = page_with_next(1, Some(&server.url("/ogc/next/2")));
    server.script(
        &first,
        vec![Fault::Status {
            code: 206,
            body: page.clone(),
            headers: vec![],
        }],
    );
    refused_and_nothing_added(&mut s, reviewed.clone(), "partial response");
    assert!(server.requests_for("/ogc/next/2").is_empty());
    let prior = s
        .catalog_transfer_status(&reviewed.plan_id)
        .unwrap()
        .attempt
        .unwrap();
    assert_eq!(prior.usage.staged_bytes, 0);
    server.set_resource(&first, json(page));
    let mut changed: serde_json::Value =
        serde_json::from_slice(&page_with_next(2, Some(&server.url("/ogc/next/3")))).unwrap();
    changed["numberMatched"] = 6.into();
    server.set_resource("/ogc/next/2", json(serde_json::to_vec(&changed).unwrap()));
    let before = s.project_json().unwrap();
    let error = s
        .restart_acquisition(reviewed, &prior.job_id, Default::default())
        .unwrap_err();
    assert!(
        error.to_string().contains("numberMatched changed"),
        "{error}"
    );
    assert!(server.requests_for("/ogc/next/3").is_empty());
    assert_eq!(s.project_json().unwrap(), before);
}

#[test]
fn service_page_limit_is_charged_before_an_oversized_response() {
    let server = FaultServer::start();
    let base = serve_ogc(&server);
    let (mut s, dir) = session();
    s.set_job_journal_directory(Some(dir.path().join("jobs")));
    let reviewed = describe_and_plan(&mut s, &base);
    let first = ogc_first_route(&reviewed, &s);
    let allowance = reviewed
        .transfer
        .as_ref()
        .unwrap()
        .checkpoint_budget
        .as_ref()
        .unwrap()
        .buffer_bytes;
    assert_eq!(allowance, 4 * 1024 * 1024);
    let mut oversized = page_with_next(1, Some(&server.url("/ogc/next/2")));
    oversized.resize(allowance as usize + 1, b' ');
    server.set_resource(&first, json(oversized));
    let before = s.project_json().unwrap();
    assert!(run(&mut s, reviewed.clone()).is_err());
    assert_eq!(s.project_json().unwrap(), before);
    assert!(server.requests_for("/ogc/next/2").is_empty());
    let status = s.catalog_transfer_status(&reviewed.plan_id).unwrap();
    assert!(!status.can_resume && status.delivery.is_none());
    let usage = status.attempt.unwrap().usage;
    assert_eq!(
        usage.reserved_body_bytes - usage.observed_body_bytes,
        allowance
    );
    assert_eq!(usage.staged_bytes, 0);
    assert_eq!(usage.checkpoint_bytes, 0);
}

/// A WFS page with `numberMatched` rewritten (`None` drops it).
fn wfs_json_page(name: &str, matched: Option<&str>) -> Resource {
    let mut page: serde_json::Value = serde_json::from_slice(&read(name)).unwrap();
    match matched {
        Some(m) => page["numberMatched"] = m.into(),
        None => {
            page.as_object_mut().unwrap().remove("numberMatched");
        }
    }
    json(serde_json::to_vec(&page).unwrap())
}

/// A WFS that caps its pages below COUNT and does not count its matches
/// (`numberMatched="unknown"`, or none): a short page is not taken as the
/// last. The job asks for the next STARTINDEX after each non-empty page and
/// stops only at an empty one, so all four features arrive.
#[test]
fn ogc_wfs_capped_short_pages_without_a_count_are_paged_to_the_end() {
    for matched in [Some("unknown"), None] {
        let server = FaultServer::start();
        let base = serve_wfs(&server, "ogc/wfs-capabilities.xml");
        let (mut s, _dir) = session();
        // Ask for 3 a page; the server returns 2.
        let plan = {
            let mut d = s.catalog_describe_service(&base).unwrap();
            d.datasets[0].service.as_mut().unwrap().page_size = 3;
            s.catalog_add_service(d).unwrap();
            describe_plan_without_describe(&mut s)
        };
        server.set_resource(
            &wfs_page_route(&base, 3, 0, true),
            wfs_json_page("ogc/wfs-page-1.json", matched),
        );
        server.set_resource(
            &wfs_page_route(&base, 3, 2, true),
            wfs_json_page("ogc/wfs-page-2.json", matched),
        );
        let mut empty: serde_json::Value =
            serde_json::from_slice(&read("ogc/wfs-page-2.json")).unwrap();
        empty["features"] = serde_json::Value::Array(Vec::new());
        empty["numberReturned"] = 0.into();
        if let Some(m) = matched {
            empty["numberMatched"] = m.into();
        } else {
            empty.as_object_mut().unwrap().remove("numberMatched");
        }
        server.set_resource(
            &wfs_page_route(&base, 3, 4, true),
            json(serde_json::to_vec(&empty).unwrap()),
        );
        let outcome = run(&mut s, plan).unwrap();
        assert_eq!(outcome.snapshot.delivered_count, Some(4), "{matched:?}");
        assert_eq!(outcome.snapshot.completeness, Completeness::Complete);
        assert_eq!(
            server
                .requests_for(&wfs_page_route(&base, 3, 4, true))
                .len(),
            1,
            "{matched:?}: the empty page ends it"
        );
    }
}

/// Review of #820: a WFS that advertises paging but ignores STARTINDEX,
/// without counting its matches, answers the same page again. The
/// traversal stops at the repeat (two requests, not MAX_PAGES), Partial.
#[test]
fn ogc_wfs_ignored_startindex_stops_at_the_first_repeat() {
    let server = FaultServer::start();
    let base = serve_wfs(&server, "ogc/wfs-capabilities.xml");
    let (mut s, _dir) = session();
    let plan = {
        let mut d = s.catalog_describe_service(&base).unwrap();
        d.datasets[0].service.as_mut().unwrap().page_size = 3;
        s.catalog_add_service(d).unwrap();
        describe_plan_without_describe(&mut s)
    };
    for start in [0, 2, 4] {
        server.set_resource(
            &wfs_page_route(&base, 3, start, true),
            wfs_json_page("ogc/wfs-page-1.json", None),
        );
    }
    refused_and_nothing_added(
        &mut s,
        plan,
        "incomplete: page 2 is the same as page 1 byte for byte",
    );
    assert_eq!(
        server
            .requests_for(&wfs_page_route(&base, 3, 4, true))
            .len(),
        0
    );
}

/// The same capped server with paging off cannot be read in full: one
/// short page the service did not count is refused, never Complete.
#[test]
fn ogc_wfs_short_uncounted_page_without_paging_is_partial() {
    let server = FaultServer::start();
    let base = serve_wfs(&server, "ogc/wfs-capabilities.xml");
    let (mut s, _dir) = session();
    let plan = {
        let mut d = s.catalog_describe_service(&base).unwrap();
        let endpoint = d.datasets[0].service.as_mut().unwrap();
        endpoint.page_size = 3;
        endpoint.paging = false;
        // Describe could not count the collection either.
        endpoint.number_matched = None;
        s.catalog_add_service(d).unwrap();
        describe_plan_without_describe(&mut s)
    };
    let page = route(&wfs_url(
        &base,
        "GetFeature",
        &[
            ("TYPENAMES", query_value("fx:places")),
            ("COUNT", "3".into()),
            ("BBOX", "50,10,50.08,10.1,urn:ogc:def:crs:EPSG::4326".into()),
            ("SRSNAME", query_value("urn:ogc:def:crs:EPSG::4326")),
            ("OUTPUTFORMAT", query_value("application/json")),
        ],
    ));
    server.set_resource(&page, wfs_json_page("ogc/wfs-page-1.json", Some("unknown")));
    refused_and_nothing_added(
        &mut s,
        plan,
        "incomplete: the service does not page (ImplementsResultPaging is false) and did not \
         count the features",
    );
}

/// The paging rule on its own: a GML `next` attribute asks for the next
/// page; a counted short page asks for it while fewer have arrived.
#[test]
fn ogc_wfs_next_page_rule() {
    let server = FaultServer::start();
    let base = serve_wfs(&server, "ogc/wfs-capabilities.xml");
    let (mut s, _dir) = session();
    let d = s.catalog_describe_service(&base).unwrap().datasets[0].clone();
    let endpoint = d.service.clone().unwrap();
    let area = GeographicBounds {
        west: 10.0,
        south: 50.0,
        east: 10.1,
        north: 50.08,
    };
    let next = |start, returned, matched, said_next| {
        wfs_next(&endpoint, &area, start, returned, matched, said_next)
            .unwrap()
            .map(|u| u.contains(&format!("STARTINDEX={}", start + returned)))
    };
    // Counted: more while fewer than matched have arrived, short or not.
    assert_eq!(next(0, 2, Some(4), false), Some(true));
    assert_eq!(next(0, 1, Some(4), false), Some(true));
    assert_eq!(next(2, 2, Some(4), false), None);
    // Not counted: every non-empty page asks for the next; empty ends.
    assert_eq!(next(0, 1, None, false), Some(true));
    assert_eq!(next(1, 0, None, false), None);
    // The service's own next attribute.
    assert_eq!(next(2, 2, Some(4), true), Some(true));
    let mut single = endpoint.clone();
    single.paging = false;
    assert_eq!(
        wfs_next(&single, &area, 0, 1, Some(1), false).unwrap(),
        None
    );
    assert!(wfs_next(&single, &area, 0, 1, Some(1), true).is_err());
    single.number_matched = Some(0);
    assert!(wfs_next(&single, &area, 0, 1, None, false).is_err());
    // The GML next attribute is read.
    let gml = String::from_utf8(read("ogc/wfs-page-1.gml"))
        .unwrap()
        .replacen(
            "numberMatched=\"4\"",
            "numberMatched=\"unknown\" next=\"https://example.org/wfs?STARTINDEX=2\"",
            1,
        );
    let counts = crate::catalog_service::wfs_page_counts(gml.as_bytes()).unwrap();
    assert_eq!(counts.matched, None);
    assert_eq!(counts.members, 2);
    assert!(counts.next.is_some());
}

#[test]
fn ogc_wfs_gml_requires_consistent_member_counts() {
    let page = String::from_utf8(read("ogc/wfs-page-1.gml")).unwrap();
    for (before, after, expected) in [
        (
            "numberMatched=\"4\"",
            "numberMatched=\"-1\"",
            "invalid numberMatched",
        ),
        (
            "numberReturned=\"2\"",
            "numberReturned=\"unknown\"",
            "invalid numberReturned",
        ),
        (
            "numberReturned=\"2\"",
            "numberReturned=\"3\"",
            "feature count differs from numberReturned",
        ),
    ] {
        let malformed = page.replace(before, after);
        let reason = crate::catalog_service::wfs_counts(malformed.as_bytes()).unwrap_err();
        assert!(reason.contains(expected), "{reason}");
    }
}

/// The plan of the first service dataset, its licence entered.
fn describe_plan_without_describe(s: &mut Session) -> AcquisitionPlan {
    let id = s
        .catalog()
        .descriptors()
        .find(|d| d.provider_id == "wfs")
        .unwrap()
        .id
        .clone();
    licence_and_plan(s, &id)
}

/// The axis rule: a lat/lon urn sends `south,west,north,east,<urn>`, CRS84
/// and OGC API's bbox send `west,south,east,north`.
#[test]
fn ogc_axis_order_variants_send_the_literal_bbox() {
    let server = FaultServer::start();
    let base = serve_wfs(&server, "ogc/wfs-capabilities.xml");
    let (mut s, _dir) = session();
    let d = s.catalog_describe_service(&base).unwrap().datasets[0].clone();
    let area = GeographicBounds {
        west: 10.0,
        south: 50.0,
        east: 10.1,
        north: 50.08,
    };
    let mut endpoint = d.service.clone().unwrap();
    assert_eq!(endpoint.bbox_axis_order, ServiceAxisOrder::LatLon);
    assert_eq!(
        wfs_bbox(&endpoint, &area),
        "50,10,50.08,10.1,urn:ogc:def:crs:EPSG::4326"
    );
    endpoint.bbox_crs = carto_catalog::CRS84.into();
    endpoint.bbox_axis_order = ServiceAxisOrder::LonLat;
    endpoint.srs_name = Some(carto_catalog::CRS84.into());
    assert_eq!(
        wfs_bbox(&endpoint, &area),
        "10,50,10.1,50.08,http://www.opengis.net/def/crs/OGC/1.3/CRS84"
    );
    let crs84_first = first_request(&endpoint, &area);
    assert!(
        crs84_first
            .contains("&BBOX=10,50,10.1,50.08,http://www.opengis.net/def/crs/OGC/1.3/CRS84&"),
        "{crs84_first}"
    );
    assert!(
        crs84_first
            .contains("&SRSNAME=http%3A%2F%2Fwww.opengis.net%2Fdef%2Fcrs%2FOGC%2F1.3%2FCRS84")
    );
    // A WFS that sent lat/lon GeoJSON is turned round to lon/lat.
    let plan = describe_and_plan(&mut s, &base);
    let start = |n: u32| {
        route(&wfs_url(
            &base,
            "GetFeature",
            &[
                ("TYPENAMES", query_value("fx:places")),
                ("COUNT", "2".into()),
                ("STARTINDEX", n.to_string()),
                ("BBOX", "50,10,50.08,10.1,urn:ogc:def:crs:EPSG::4326".into()),
                ("SRSNAME", query_value("urn:ogc:def:crs:EPSG::4326")),
                ("OUTPUTFORMAT", query_value("application/json")),
            ],
        ))
    };
    let lat_lon = |name: &str| {
        let mut page: serde_json::Value = serde_json::from_slice(&read(name)).unwrap();
        for f in page["features"].as_array_mut().unwrap() {
            let c = f["geometry"]["coordinates"].as_array_mut().unwrap();
            c.swap(0, 1);
        }
        json(serde_json::to_vec(&page).unwrap())
    };
    server.set_resource(&start(0), lat_lon("ogc/wfs-page-1.json"));
    server.set_resource(&start(2), lat_lon("ogc/wfs-page-2.json"));
    let outcome = run(&mut s, plan).unwrap();
    assert!(
        outcome
            .snapshot
            .transformations
            .iter()
            .any(|t| t.starts_with("turned the service's latitude/longitude"))
    );
    let area = outcome.snapshot.delivered_area.unwrap();
    assert!(
        (area.west - 10.012).abs() < 1e-9 && (area.north - 50.042).abs() < 1e-9,
        "{area:?}"
    );
}

/// GML 3.2 output: the urn's lat/lon `gml:pos` arrives as lon/lat through
/// DuckDB spatial's GML driver; skipped (and passing) in a build without
/// it, unless `CARTO_REQUIRE_GML=1`.
#[test]
fn ogc_wfs_gml_pages_are_read_through_duckdb_spatial() {
    let supported = carto_data::gml::gml_supported().unwrap_or(false);
    if !supported {
        assert!(
            std::env::var("CARTO_REQUIRE_GML").as_deref() != Ok("1"),
            "CARTO_REQUIRE_GML=1 but DuckDB spatial has no GML driver"
        );
        eprintln!("skipped: DuckDB spatial has no GML driver in this build");
        return;
    }
    let server = FaultServer::start();
    let base = server.url("/wfs");
    // A service that offers GML only.
    let caps = String::from_utf8(service_document("ogc/wfs-capabilities.xml", &base))
        .unwrap()
        .replace("<ows:Value>application/json</ows:Value>", "");
    server.set_resource(
        &route(&crate::catalog_service::wfs_capabilities_url(&base)),
        Resource::new(caps.into_bytes(), "\"gml\"", "application/xml"),
    );
    let name = query_value("fx:places");
    server.set_resource(
        &route(&wfs_url(
            &base,
            "DescribeFeatureType",
            &[("TYPENAMES", name.clone())],
        )),
        Resource::new(read("ogc/wfs-describe.xsd"), "\"x\"", "application/xml"),
    );
    server.set_resource(
        &route(&wfs_url(
            &base,
            "GetFeature",
            &[("TYPENAMES", name.clone()), ("RESULTTYPE", "hits".into())],
        )),
        Resource::new(read("ogc/wfs-hits.xml"), "\"x\"", "application/xml"),
    );
    let (mut s, _dir) = session();
    let plan = describe_and_plan(&mut s, &base);
    let endpoint = s
        .catalog()
        .describe(&plan.dataset_id)
        .unwrap()
        .service
        .clone()
        .unwrap();
    assert_eq!(endpoint.output_format, "application/gml+xml; version=3.2");
    let page = |start: u32| {
        route(&wfs_url(
            &base,
            "GetFeature",
            &[
                ("TYPENAMES", name.clone()),
                ("COUNT", "2".into()),
                ("STARTINDEX", start.to_string()),
                ("BBOX", "50,10,50.08,10.1,urn:ogc:def:crs:EPSG::4326".into()),
                ("SRSNAME", query_value("urn:ogc:def:crs:EPSG::4326")),
                (
                    "OUTPUTFORMAT",
                    query_value("application/gml+xml; version=3.2"),
                ),
            ],
        ))
    };
    server.set_resource(
        &page(0),
        Resource::new(read("ogc/wfs-page-1.gml"), "\"1\"", "application/gml+xml"),
    );
    server.set_resource(
        &page(2),
        Resource::new(read("ogc/wfs-page-2.gml"), "\"2\"", "application/gml+xml"),
    );
    let outcome = run(&mut s, plan).unwrap();
    assert_eq!(outcome.snapshot.delivered_count, Some(4));
    assert!(
        outcome
            .snapshot
            .transformations
            .iter()
            .any(|t| t == "converted GML 3.2 pages to GeoJSON")
    );
    let area = outcome.snapshot.delivered_area.unwrap();
    assert!(
        (area.west - 10.012).abs() < 1e-9 && (area.south - 50.012).abs() < 1e-9,
        "{area:?}"
    );
    assert!(
        (area.east - 10.042).abs() < 1e-9 && (area.north - 50.042).abs() < 1e-9,
        "{area:?}"
    );
}

/// An `ows:ExceptionReport` in a 200 during the job is a transport
/// failure naming its code and text, never data.
#[test]
fn ogc_service_exception_in_a_page_is_reported() {
    let server = FaultServer::start();
    let base = serve_wfs(&server, "ogc/wfs-capabilities.xml");
    let (mut s, _dir) = session();
    let plan = describe_and_plan(&mut s, &base);
    let first = route(&first_request(
        s.catalog()
            .describe(&plan.dataset_id)
            .unwrap()
            .service
            .as_ref()
            .unwrap(),
        &plan.area.bounds,
    ));
    server.set_resource(
        &first,
        Resource::new(read("ogc/wfs-exception.xml"), "\"e\"", "application/xml"),
    );
    let error = run(&mut s, plan).err().unwrap();
    match &error {
        SessionError::Acquisition(AcquisitionFailure::Transport { status, message }) => {
            assert_eq!(*status, Some(200));
            assert_eq!(
                message,
                &format!(
                    "{base}: service exception InvalidParameterValue: TYPENAMES fx:nope does not exist"
                )
            );
        }
        other => panic!("{other}"),
    }
}

#[test]
fn wfs_licence_cannot_authorize_new_fees_after_preview() {
    let server = FaultServer::start();
    let base = serve_wfs(&server, "ogc/wfs-capabilities.xml");
    let (mut s, _dir) = session();
    let plan = describe_and_plan(&mut s, &base);
    let before = server.requests().len();
    let caps = String::from_utf8(service_document("ogc/wfs-capabilities.xml", &base))
        .unwrap()
        .replace("<ows:Fees>none", "<ows:Fees>Per request");
    server.set_resource(
        &route(&crate::catalog_service::wfs_capabilities_url(&base)),
        Resource::new(caps.into_bytes(), "\"v2\"", "application/xml"),
    );
    refused_and_nothing_added(&mut s, plan, "cannot authorize charges");
    assert_eq!(server.requests().len() - before, 1, "capabilities only");
}

#[test]
fn a_stale_service_asset_cannot_choose_a_new_destination() {
    let server = FaultServer::start();
    let other = FaultServer::start();
    let base = serve_ogc(&server);
    let (mut s, _dir) = session();
    let mut description = s.catalog_describe_service(&base).unwrap();
    let endpoint = description.datasets[0].service.as_mut().unwrap();
    endpoint.capabilities.location = other.url("/new");
    let datasets = s.catalog_add_service(description).unwrap();
    let plan = licence_and_plan(&mut s, &datasets[0].id);
    let before = server.requests().len();
    refused_and_nothing_added(&mut s, plan, "the service identity changed");
    assert_eq!(server.requests().len(), before);
    assert!(other.requests().is_empty());
}

#[test]
fn a_replaced_ogc_collection_with_the_same_schema_is_changed_before_download() {
    let server = FaultServer::start();
    let base = serve_ogc(&server);
    let (mut s, _dir) = session();
    let plan = describe_and_plan(&mut s, &base);
    let first = ogc_first_route(&plan, &s);
    server.set_resource(
        "/ogc/collections/places",
        json(br#"{"id":"other"}"#.to_vec()),
    );
    refused_and_nothing_added(&mut s, plan, "the collection ID changed");
    assert!(server.requests_for(&first).is_empty());
}

/// The service's feature type disappeared after describe: Changed, before
/// any page is requested.
#[test]
fn ogc_vanished_feature_type_is_changed() {
    let server = FaultServer::start();
    let base = serve_wfs(&server, "ogc/wfs-capabilities.xml");
    let (mut s, _dir) = session();
    let plan = describe_and_plan(&mut s, &base);
    let caps = String::from_utf8(service_document("ogc/wfs-capabilities.xml", &base))
        .unwrap()
        .replace("fx:places", "fx:other");
    server.set_resource(
        &route(&crate::catalog_service::wfs_capabilities_url(&base)),
        Resource::new(caps.into_bytes(), "\"v2\"", "application/xml"),
    );
    let diagnostic = refused_and_nothing_added(&mut s, plan, "describe the service again");
    assert!(diagnostic.contains("fx:places is gone"), "{diagnostic}");
}

/// A service that refuses the request (an expired or missing sign-in) is
/// `auth_required`, never throttled.
#[test]
fn ogc_expired_auth_is_auth_required() {
    let server = FaultServer::start();
    let base = serve_ogc(&server);
    let (mut s, _dir) = session();
    let plan = describe_and_plan(&mut s, &base);
    let first = ogc_first_route(&plan, &s);
    server.script(
        &first,
        vec![Fault::RequireBearer {
            token: "never".into(),
            then: Box::new(Fault::Ok(json(page_with_next(1, None)))),
        }],
    );
    server.expire_auth();
    let error = run(&mut s, plan).err().unwrap();
    assert!(
        matches!(
            error,
            SessionError::Acquisition(AcquisitionFailure::AuthRequired {
                reason: AuthReason::Refused,
                ..
            })
        ),
        "{error}"
    );
    assert_eq!(last_job(&s).state, JobState::Failed);
}

/// Cancel on entering each stage: nothing committed, nothing staged.
#[test]
fn ogc_cancel_at_each_stage_adds_nothing() {
    let server = FaultServer::start();
    let base = serve_ogc(&server);
    let (mut s, _dir) = session();
    let plan0 = describe_and_plan(&mut s, &base);
    serve_items(&server, &ogc_first_route(&plan0, &s));
    let staging = tempfile::tempdir().unwrap();
    for stage in plan0.stages.clone() {
        let before = s.project_json().unwrap();
        let revision = s.revision();
        let job: Arc<OnceLock<String>> = Arc::new(OnceLock::new());
        let registry = s.jobs();
        let hook_job = job.clone();
        let options = AcquisitionOptions {
            staging_dir: Some(staging.path().to_path_buf()),
            stage_hook: Some(Arc::new(move |entered| {
                if entered == stage
                    && let Some(id) = hook_job.get()
                {
                    assert!(registry.cancel(id).unwrap());
                }
            })),
            ..AcquisitionOptions::default()
        };
        let snapshot = s
            .begin_acquisition(plan0.clone(), JobRequest::default(), options)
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
        assert_eq!(last_job(&s).state, JobState::Cancelled, "{stage:?}");
        assert_eq!(s.project_json().unwrap(), before, "{stage:?}");
        assert_eq!(s.revision(), revision);
        assert_eq!(
            std::fs::read_dir(staging.path()).unwrap().count(),
            0,
            "{stage:?}"
        );
    }
}

/// A server that answers HTML unless asked `f=json` (it chooses by Accept)
/// is read as describe reads it, in the job too.
#[test]
fn ogc_html_preferring_server_is_asked_for_json() {
    let server = FaultServer::start();
    let base = serve_ogc(&server);
    let (mut s, _dir) = session();
    let plan = describe_and_plan(&mut s, &base);
    let first = ogc_first_route(&plan, &s);
    let html = || Resource::new(b"<html>items</html>".to_vec(), "\"h\"", "text/html");
    server.set_resource(&first, html());
    server.set_resource(
        &format!("{first}&f=json"),
        json(page_with_next(1, Some(&server.url("/ogc/next/2")))),
    );
    server.set_resource(
        "/ogc/next/2",
        json(page_with_next(2, Some(&server.url("/ogc/next/3")))),
    );
    server.set_resource("/ogc/next/3", json(page_with_next(3, None)));
    server.set_resource("/ogc/conformance", html());
    server.set_resource(
        "/ogc/conformance?f=json",
        json(service_document("ogc/conformance.json", &base)),
    );
    let outcome = run(&mut s, plan).unwrap();
    assert_eq!(outcome.snapshot.delivered_count, Some(7));
}

/// A whole-world area meets the features in either order; a coordinate
/// beyond ±90 decides which one is the longitude.
#[test]
fn ogc_lat_lon_json_is_detected_beyond_ninety_degrees() {
    let server = FaultServer::start();
    let base = serve_wfs(&server, "ogc/wfs-capabilities.xml");
    let (mut s, _dir) = session();
    s.set_view_extent(Bbox::new(-180.0, -90.0, 180.0, 90.0))
        .unwrap();
    let plan = describe_and_plan(&mut s, &base);
    let endpoint = s
        .catalog()
        .describe(&plan.dataset_id)
        .unwrap()
        .service
        .clone()
        .unwrap();
    let first = route(&first_request(&endpoint, &plan.area.bounds));
    // Points at 120 E, 30 N sent as [lat, lon]: 120 cannot be a latitude.
    let page = serde_json::json!({"type": "FeatureCollection", "numberMatched": 2, "features": [
        {"type": "Feature", "id": "a", "geometry": {"type": "Point", "coordinates": [30.0, 120.0]},
         "properties": {"name": "A", "population": 1}},
        {"type": "Feature", "id": "b", "geometry": {"type": "Point", "coordinates": [31.0, 121.0]},
         "properties": {"name": "B", "population": 2}}
    ]});
    server.set_resource(&first, json(serde_json::to_vec(&page).unwrap()));
    let outcome = run(&mut s, plan).unwrap();
    let area = outcome.snapshot.delivered_area.unwrap();
    assert!(
        (area.west - 120.0).abs() < 1e-9 && (area.south - 30.0).abs() < 1e-9,
        "{area:?}"
    );
    assert!(
        outcome
            .snapshot
            .transformations
            .iter()
            .any(|t| t.starts_with("turned"))
    );
}

// --- The pure traversal --------------------------------------------------

fn page(url: &str, returned: u64, matched: Option<u64>, next: Option<&str>) -> Page {
    Page {
        url: url.into(),
        path: std::path::PathBuf::from("/nonexistent"),
        bytes: 100,
        sha256: format!("sha-{url}"),
        etag: None,
        last_modified: None,
        returned,
        matched,
        next: next.map(str::to_owned),
        gml: false,
    }
}

fn paging(max_pages: usize, max_features: u64, max_bytes: u64) -> Paging {
    Paging {
        max_pages,
        max_features,
        max_bytes,
        authority: "127.0.0.1:9".into(),
    }
}

/// A service of `n` pages of 3 features each, linked by next links.
fn chain(n: usize) -> impl FnMut(&str) -> Result<Page, SessionError> {
    move |url: &str| {
        let i: usize = url.rsplit('/').next().unwrap().parse().unwrap();
        let next = (i < n).then(|| format!("http://127.0.0.1:9/p/{}", i + 1));
        Ok(page(url, 3, Some(3 * n as u64), next.as_deref()))
    }
}

fn missing(t: &Traversal) -> String {
    match &t.completeness {
        Completeness::Partial { missing } => missing.clone(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn ogc_traversal_caps_are_partial_never_complete() {
    let first = || "http://127.0.0.1:9/p/1".to_string();
    let all = traverse(chain(4), first(), paging(10, 100, 10_000));
    assert_eq!(
        (all.pages.len(), all.received, all.completeness.clone()),
        (4, 12, Completeness::Complete)
    );
    // MAX_PAGES reached.
    let t = traverse(chain(4), first(), paging(2, 100, 10_000));
    assert_eq!(t.pages.len(), 2);
    assert!(
        missing(&t).starts_with("stopped at 2 pages"),
        "{}",
        missing(&t)
    );
    // MAX_FEATURES reached.
    let t = traverse(chain(4), first(), paging(10, 5, 10_000));
    assert!(
        missing(&t).starts_with("stopped at 6 features"),
        "{}",
        missing(&t)
    );
    // A terminal page must also respect the feature cap.
    let t = traverse(chain(2), first(), paging(10, 5, 10_000));
    assert!(missing(&t).starts_with("stopped at 6 features"));
    let long = format!("http://127.0.0.1:9/p/2?cursor={}", "x".repeat(10_000));
    let t = traverse(
        |url| Ok(page(url, 1, None, Some(&long))),
        first(),
        paging(10, 100, 10_000),
    );
    assert!(missing(&t).contains("page URL limit"));
    assert_eq!(t.pages.len(), 1);
    // The byte cap is SizeCap.
    let t = traverse(chain(4), first(), paging(10, 100, 250));
    assert!(matches!(
        t.error,
        Some(SessionError::Acquisition(AcquisitionFailure::SizeCap {
            bytes: 300,
            cap: 250
        }))
    ));
    // A next link to another host stops as Partial.
    let t = traverse(
        |url| Ok(page(url, 3, Some(6), Some("https://elsewhere.example/p/2"))),
        first(),
        paging(10, 100, 10_000),
    );
    assert!(
        missing(&t).contains("not the service's 127.0.0.1:9"),
        "{}",
        missing(&t)
    );
    // An empty page with a continuation is ambiguous.
    let t = traverse(
        |url| Ok(page(url, 0, Some(0), Some("http://127.0.0.1:9/p/2"))),
        first(),
        paging(10, 100, 10_000),
    );
    assert_eq!(t.pages.len(), 1);
    assert!(missing(&t).contains("empty page"));
    // A page identical to the one before stops it as Partial.
    let t = traverse(
        |url| {
            let mut p = page(url, 3, None, None);
            p.sha256 = "same".into();
            p.next = Some(format!("{url}x"));
            Ok(p)
        },
        first(),
        paging(10, 100, 10_000),
    );
    assert_eq!(t.pages.len(), 2);
    assert!(
        missing(&t).contains("the same as page 1 byte for byte"),
        "{}",
        missing(&t)
    );
    // More than numberMatched is inconsistent too.
    let t = traverse(
        |url| Ok(page(url, 5, Some(3), None)),
        first(),
        paging(10, 100, 10_000),
    );
    assert!(missing(&t).contains("more than the 3"));
}

// --- Conformance --------------------------------------------------------

/// The #335 suite over a real `Session` and an OGC API Features service.
struct Subject {
    session: Session,
    plan: Option<AcquisitionPlan>,
    base: Option<String>,
    prepared: Option<PreparedAcquisition>,
    reached: Arc<Mutex<Vec<String>>>,
    _dir: tempfile::TempDir,
}

impl Subject {
    fn new() -> Self {
        let (session, dir) = session();
        Subject {
            session,
            plan: None,
            base: None,
            prepared: None,
            reached: Arc::new(Mutex::new(Vec::new())),
            _dir: dir,
        }
    }
}

impl ConformanceSubject for Subject {
    fn rejects_repeated_page_ids(&self) -> bool {
        true
    }

    /// A service's requests stay on its own origin: a redirect elsewhere is
    /// refused (review of #820).
    fn same_origin_redirects_only(&self) -> bool {
        true
    }

    fn stage_names(&self) -> Vec<String> {
        [
            "resolve_release",
            "download",
            "verify",
            "clip_write",
            "add_layer",
        ]
        .map(String::from)
        .to_vec()
    }

    fn install(&mut self, server: &FaultServer) -> InstalledRoutes {
        let base = serve_ogc(server);
        // The pages are the job's: its first request, then two next links.
        let aoi = conformance::fixture_aoi().bounds;
        let first = format!(
            "/ogc/collections/places/items?bbox={},{},{},{}&limit=1000",
            aoi[0], aoi[1], aoi[2], aoi[3]
        );
        serve_items(server, &first);
        self.base = Some(base);
        InstalledRoutes {
            pages: vec![first, "/ogc/next/2".into(), "/ogc/next/3".into()],
            assets: Vec::new(),
            metadata: vec![
                "/ogc".into(),
                "/ogc/conformance".into(),
                "/ogc/collections".into(),
                "/ogc/collections/places".into(),
                "/ogc/collections/places/queryables".into(),
            ],
        }
    }

    fn prepare(&mut self, case: &Case) -> Result<PlanFacts, Refusal> {
        // The descriptor is the one describe made; describing reads the
        // service, so it is replayed from the fixture documents here, not
        // through the server (prepare must send nothing).
        let base = self.base.clone().expect("installed");
        let mut description = describe_from_fixtures(&base);
        // As the fixture subject does: plan against a test descriptor with
        // the case's detail (a service descriptor has none of its own).
        description.datasets[0].detail = Some(case.requested_detail.clone());
        self.session
            .catalog_add_service(description.clone())
            .map_err(|e| Refusal {
                reason: e.to_string(),
            })?;
        let id = description.datasets[0].id.clone();
        match case.licence.as_str() {
            "known" => {
                self.session
                    .set_service_licence(
                        &id,
                        ServiceLicence {
                            publication: None,
                            name: "CC0-1.0".into(),
                            attribution: "Fixture service".into(),
                            url: None,
                            note: None,
                            permits_storage: false,
                        },
                    )
                    .map_err(|e| Refusal {
                        reason: e.to_string(),
                    })?;
            }
            // `check` is the describe default; `varies` is what advertised
            // terms give.
            "varies" => {
                let mut d = description;
                d.datasets[0].licence.status = carto_catalog::LicenceStatus::Varies;
                d.datasets[0].licence.note = Some("AccessConstraints: per item".into());
                self.session.catalog_add_service(d).map_err(|e| Refusal {
                    reason: e.to_string(),
                })?;
            }
            _ => {}
        }
        let [w, south, e, n] = case.aoi.bounds;
        let plan = self
            .session
            .catalog_plan(PlanRequest {
                area_rule: Default::default(),
                dataset_id: id,
                area: AreaKind::CurrentView {
                    extent: Bbox::new(w, south, e, n),
                },
                clip: true,
                layer_name: None,
                credential: CredentialRef::None,
                zoom: None,
                service_options: None,
                ogc_imagery: None,
            })
            .map_err(|e| Refusal {
                reason: e.to_string(),
            })?;
        let b = plan.area.bounds;
        let estimate = |e: &carto_catalog::Estimate<u64>| match e.value {
            Some(n) => conformance::Estimate::Known(n),
            None => conformance::Estimate::Unknown {
                reason: e.reason.clone().unwrap_or_default(),
            },
        };
        let facts = PlanFacts {
            provider: plan.provider_id.clone(),
            product: "places".into(),
            release: Some(plan.release.id.clone()),
            aoi: AoiFacts {
                crs: plan.area.crs.clone(),
                axis_order: plan.area.axis_order.clone(),
                bounds: [b.west, b.south, b.east, b.north],
                polygon_wkt: None,
            },
            requested_detail: plan.requested_detail.clone().unwrap_or_default(),
            destinations: vec![plan.destination.destination_host.clone()],
            sends: vec![plan.destination.sends.clone()],
            credential_ref: None,
            download: estimate(&plan.estimates.download_bytes),
            disk: estimate(&plan.estimates.disk_bytes),
            licence: plan.licence.status.as_str().into(),
            attribution: plan.attribution.clone(),
            stages: plan.stages.iter().map(|s| s.as_str().into()).collect(),
        };
        self.plan = Some(plan);
        Ok(facts)
    }

    fn fetch(&mut self, _facts: &PlanFacts, control: &CaseControl) -> RunFacts {
        let plan = self.plan.take().expect("prepared");
        let job: Arc<OnceLock<String>> = Arc::new(OnceLock::new());
        let registry = self.session.jobs();
        let (hook_job, hook_control, reached) =
            (job.clone(), control.clone(), self.reached.clone());
        let options = AcquisitionOptions {
            aws_payer: None,
            natural_earth_cache: None,
            limits: AcquisitionLimits {
                request_timeout: control.request_timeout,
                ..AcquisitionLimits::default()
            },
            staging_dir: Some(control.staging.clone()),
            sleeper: Some(Arc::new(super::tests::ClockSleeper(control.clock.clone()))),
            stage_hook: Some(Arc::new(move |stage: Stage| {
                hook_control.mark_stage(stage.as_str());
                reached.lock().unwrap().push(stage.as_str().into());
                if hook_control.cancelled()
                    && let Some(id) = hook_job.get()
                {
                    let _ = registry.cancel(id);
                }
            })),
        };
        let begun = self
            .session
            .begin_acquisition(plan, JobRequest::default(), options);
        let result = begun.and_then(|started| {
            let snapshot = started.into_new()?;
            job.set(snapshot.job_id().to_string()).unwrap();
            snapshot.prepare()
        });
        let mut run = RunFacts::ended(conformance::Completeness::Complete);
        run.stages_reached = self
            .reached
            .lock()
            .unwrap()
            .iter()
            .filter(|s| *s != "add_layer")
            .cloned()
            .collect();
        match result {
            Ok(prepared) => {
                let PreparedWorking::Vector(vector) = &prepared.working else {
                    panic!("a service writes a vector working copy");
                };
                let (table, _) = vector.table().unwrap();
                let ids = vector
                    .candidate()
                    .query_json(&format!(
                        "SELECT feature_id FROM {} WHERE feature_id IS NOT NULL ORDER BY rowid",
                        carto_data::quote_ident(table)
                    ))
                    .unwrap();
                run.feature_ids = ids
                    .iter()
                    .map(|row| {
                        serde_json::from_str::<serde_json::Value>(row).unwrap()["feature_id"]
                            .as_str()
                            .unwrap()
                            .to_string()
                    })
                    .collect();
                run.reported_duplicate_ids = prepared.duplicate_ids().to_vec();
                for asset in &prepared.snapshot().resolved_assets {
                    run.bytes += asset.bytes.unwrap_or(0);
                }
                run.delivered_detail = prepared.snapshot().delivered_detail.clone();
                self.prepared = Some(prepared);
            }
            Err(error) => {
                run.errors.push(error.to_string());
                run.status = match error {
                    SessionError::Cancelled => conformance::Completeness::Cancelled,
                    SessionError::Acquisition(AcquisitionFailure::Throttled { retry_after_s }) => {
                        conformance::Completeness::Throttled { retry_after_s }
                    }
                    SessionError::Acquisition(AcquisitionFailure::AuthRequired { .. }) => {
                        conformance::Completeness::AuthRequired {
                            credential_ref: None,
                        }
                    }
                    SessionError::Acquisition(AcquisitionFailure::NotAcquirable { .. }) => {
                        conformance::Completeness::Refused {
                            reason: error.to_string(),
                        }
                    }
                    other => conformance::Completeness::Failed {
                        reason: other.to_string(),
                    },
                };
            }
        }
        run
    }

    fn commit(&mut self, _run: &RunFacts, control: &CaseControl) -> CommitFacts {
        let Some(prepared) = self.prepared.take() else {
            return CommitFacts::refused();
        };
        let label = self.session.undo_label().map(str::to_owned);
        let begin = control.seq.mark(conformance::COMMIT_BEGIN);
        let result = self.session.commit_acquisition(prepared);
        let end = control.seq.mark(conformance::COMMIT_END);
        match result {
            Ok(outcome) => {
                let one_step = self.session.undo_label() == Some("Add “Fixture service places”");
                let mut probe = None;
                if one_step {
                    self.session.undo().unwrap();
                    probe = self.session.undo_label().map(str::to_owned);
                    self.session.redo().unwrap();
                }
                let provenance = serde_json::to_value(&outcome.snapshot).unwrap();
                CommitFacts {
                    committed: true,
                    undo_steps: u32::from(one_step && probe == label),
                    commit_begin_seq: Some(begin),
                    commit_end_seq: Some(end),
                    provenance: Some(provenance),
                }
            }
            Err(_) => CommitFacts {
                committed: false,
                undo_steps: 0,
                commit_begin_seq: Some(begin),
                commit_end_seq: Some(end),
                provenance: None,
            },
        }
    }
}

/// What describing the fixture service gives, without a request: the
/// conformance harness forbids requests during prepare.
fn describe_from_fixtures(base: &str) -> ServiceDescription {
    let documents: Vec<(String, Vec<u8>)> = vec![
        (base.to_string(), service_document("ogc/landing.json", base)),
        (
            format!("{base}/conformance"),
            service_document("ogc/conformance.json", base),
        ),
        (
            format!("{base}/collections"),
            service_document("ogc/collections.json", base),
        ),
        (
            format!("{base}/collections/places/queryables"),
            service_document("ogc/queryables.json", base),
        ),
        (
            format!("{base}/collections/places/items?limit=1"),
            page_with_next(1, None),
        ),
    ];
    let mut fetch =
        |url: &str, _limit: usize| -> Result<carto_data::http::HttpResponse, SessionError> {
            let bytes = documents
                .iter()
                .find(|(u, _)| u == url)
                .map(|(_, b)| b.clone())
                .ok_or_else(|| SessionError::Other(format!("no fixture for {url}")))?;
            let mut headers = std::collections::BTreeMap::new();
            headers.insert("etag".into(), vec!["\"fixture\"".into()]);
            Ok(carto_data::http::HttpResponse {
                request_bytes: 0,
                header_bytes: 0,
                status: 200,
                headers,
                bytes,
            })
        };
    crate::catalog_service::describe_with(base, None, &utc_today(), &mut fetch).unwrap()
}

#[test]
fn ogc_features_conform_to_the_harness() {
    let reports = conformance::run_suite(Subject::new);
    let names: Vec<&str> = reports.iter().map(|r| r.scenario.as_str()).collect();
    for expected in [
        "happy_path",
        "omitted_page[1]",
        "cancel_at_stage[resolve_release]",
        "cancel_at_stage[download]",
        "cancel_at_stage[verify]",
        "cancel_at_stage[add_layer]",
        "cancel_during_held_body",
        "rate_limited[30]",
        "auth_expired",
        "not_found",
        "truncated",
        "malformed",
        "timeout",
        "duplicate_ids",
        "licence_check",
        "licence_varies",
    ] {
        assert!(names.contains(&expected), "{expected} not run: {names:?}");
    }
    conformance::assert_conforms(&reports);
}

// --- Live smoke (opt-in) ----------------------------------------------------

fn live() -> bool {
    if std::env::var("CARTO_LIVE_PROVIDERS").as_deref() == Ok("1") {
        return true;
    }
    eprintln!("skipped: set CARTO_LIVE_PROVIDERS=1 to contact the live service");
    false
}

/// Describe and add one live collection for a small area; print what was
/// delivered for the PR's evidence. Not a fixture pass.
fn live_import(url: &str, collection: &str, area: [f64; 4]) {
    let (mut s, _dir) = session();
    s.set_view_extent(Bbox::new(area[0], area[1], area[2], area[3]))
        .unwrap();
    let d = s.catalog_describe_service(url).unwrap();
    let dataset = d
        .datasets
        .iter()
        .find(|x| {
            x.service
                .as_ref()
                .is_some_and(|e| e.collection == collection)
        })
        .unwrap_or_else(|| {
            panic!(
                "{collection} not in {:?}",
                d.datasets.iter().map(|x| &x.id).collect::<Vec<_>>()
            )
        });
    let id = dataset.id.clone();
    let matched = dataset.service.as_ref().unwrap().number_matched;
    s.set_service_licence(
        &id,
        ServiceLicence {
            publication: None,
            name: "unknown (live smoke test only)".into(),
            attribution: url.into(),
            url: None,
            note: Some("a demo service whose terms were not reviewed".into()),
            permits_storage: false,
        },
    )
    .unwrap();
    let planned = plan(&s, &id);
    let outcome = run(&mut s, planned).unwrap();
    eprintln!(
        "live {} {} {}: version {}, numberMatched {:?}, delivered {:?}, pages {}, \
         duplicates {:?}, retrieved {}",
        d.kind.title(),
        url,
        collection,
        d.version,
        matched,
        outcome.snapshot.delivered_count,
        outcome.snapshot.resolved_assets.len() - 1,
        outcome.duplicate_ids,
        outcome.snapshot.retrieved_on
    );
    assert_eq!(outcome.snapshot.completeness, Completeness::Complete);
}

#[test]
#[ignore = "live: needs CARTO_LIVE_PROVIDERS=1 and the network"]
fn live_ogc_api_features_import() {
    if live() {
        live_import(
            "https://demo.pygeoapi.io/master",
            "lakes",
            [-180.0, -90.0, 180.0, 90.0],
        );
    }
}

#[test]
#[ignore = "live: needs CARTO_LIVE_PROVIDERS=1 and the network"]
fn live_wfs_import() {
    if live() {
        live_import(
            "https://gs-stable.geo-solutions.it/geoserver/wfs?typeNames=topp:states",
            "topp:states",
            [-125.0, 24.0, -66.0, 50.0],
        );
    }
}

#[test]
fn map_service_sparse_pages_keep_late_attributes_and_nulls() {
    for wfs in [false, true] {
        let server = FaultServer::start();
        let base = if wfs {
            serve_wfs(&server, "ogc/wfs-capabilities.xml")
        } else {
            let base = serve_ogc(&server);
            let schema = serde_json::json!({"type":"object","properties":{
                "name":{"type":"string"}, "population":{"type":"integer"}
            }});
            server.set_resource(
                "/ogc/collections/places/queryables",
                json(serde_json::to_vec(&schema).unwrap()),
            );
            base
        };
        let (mut s, _dir) = session();
        let plan = describe_and_plan(&mut s, &base);
        let mut first: serde_json::Value =
            serde_json::from_slice(&read("ogc/wfs-page-1.json")).unwrap();
        for item in first["features"].as_array_mut().unwrap() {
            item["properties"]
                .as_object_mut()
                .unwrap()
                .remove("population");
        }
        let (one, two) = if wfs {
            (
                wfs_page_route(&base, 2, 0, true),
                wfs_page_route(&base, 2, 2, true),
            )
        } else {
            first["links"] = serde_json::json!([{"rel":"next","href":"/ogc/items?cursor=two"}]);
            (
                ogc_first_route(&plan, &s),
                "/ogc/items?cursor=two".to_string(),
            )
        };
        server.set_resource(&one, json(serde_json::to_vec(&first).unwrap()));
        server.set_resource(&two, json(read("ogc/wfs-page-2.json")));
        let result = run(&mut s, plan).unwrap();
        assert_eq!(result.snapshot.delivered_count, Some(4));
        assert!(result.duplicate_ids.is_empty());
        assert_eq!(result.snapshot.completeness, Completeness::Complete);
        assert!(
            !serde_json::to_string(&result.snapshot)
                .unwrap()
                .contains("cursor=two")
        );
        let table = carto_data::quote_ident(s.layer_table(&result.layer.id).unwrap().0);
        let sql = format!("SELECT population FROM {table} ORDER BY feature_id");
        let rows = s.database().unwrap().query_json(&sql).unwrap();
        assert_eq!(
            rows,
            [
                r#"{"population":null}"#,
                r#"{"population":null}"#,
                r#"{"population":45}"#,
                r#"{"population":300}"#
            ]
        );
    }
}

#[test]
fn map_service_refuses_unsafe_or_repeated_relative_cursor() {
    let server = FaultServer::start();
    let base = serve_ogc(&server);
    let (mut s, _dir) = session();
    let plan = describe_and_plan(&mut s, &base);
    let first = ogc_first_route(&plan, &s);
    let next = "/ogc/more?cursor=private-value";
    server.set_resource(&first, json(page_with_next(1, Some(next))));
    server.set_resource(next, json(page_with_next(2, Some("?cursor=private-value"))));
    let detail = refused_and_nothing_added(
        &mut s,
        plan,
        "incomplete: the service's next link leads back to page 2",
    );
    assert!(!detail.contains("private-value"));
    assert_eq!(server.requests_for(next).len(), 1);
    for unsafe_next in [
        "https://example.org/private?api_key=wrong",
        "https://example.org/token%3Dwrong",
        "https://example.org/items#private",
    ] {
        let why = usable_next(unsafe_next, "example.org").unwrap_err();
        assert!(!why.contains("wrong"));
    }
}

#[test]
fn map_service_get_editable_trails_excludes_raster_even_by_id() {
    let server = FaultServer::start();
    let base = serve_ogc(&server);
    let this = service_document("ogc/collections.json", &base);
    let trails = String::from_utf8(this)
        .unwrap()
        .replace("Fixture service places", "District trails");
    server.set_resource("/ogc/collections", json(trails.into_bytes()));
    let (mut s, _tmp) = session();
    let features = s.catalog_describe_service(&base).unwrap().datasets[0]
        .id
        .clone();
    let caps = crate::catalog_imagery::imagery_capabilities_url(
        &server.url("/routes"),
        carto_catalog::ServiceKind::Wms,
        Some("1.3.0"),
    );
    server.set_resource(
        &route(&caps),
        Resource::new(
            include_bytes!("../../../../../testdata/map-service-layers.xml").to_vec(),
            "\"caps\"",
            "application/xml",
        ),
    );
    let layer = crate::inspect_service(
        &caps,
        Some("route-200"),
        &AcquisitionLimits::default(),
        &std::sync::atomic::AtomicBool::new(false),
    )
    .unwrap();
    let image = s.catalog_add_service(layer.description).unwrap()[0]
        .id
        .clone();
    let count = server.requests().len();
    let mut request = crate::ProposalRequest {
        text: "Get editable trails".into(),
        area: AreaKind::MapExtent,
        dataset_ids: vec![],
        filters: Default::default(),
    };
    let proposal = s.catalog_propose(request.clone()).unwrap();
    assert_eq!(proposal.candidates.len(), 1);
    assert_eq!(proposal.candidates[0].dataset_id, features);
    assert!(
        proposal.candidates[0]
            .service_use
            .as_deref()
            .unwrap()
            .contains("completeness unknown")
    );
    assert!(proposal.unmatched.is_empty());
    request.dataset_ids.push(image);
    assert!(s.catalog_propose(request.clone()).is_err());
    request.text = "Get trails for the map named “editable”".into();
    let quoted = s.catalog_propose(request.clone()).unwrap();
    assert_eq!(quoted.candidates[0].dataset_id, request.dataset_ids[0]);
    request.text = "Get trails".into();
    let display = s.catalog_propose(request).unwrap();
    assert!(
        display.candidates[0]
            .service_use
            .as_deref()
            .unwrap()
            .contains("Display reference only")
    );
    assert_eq!(server.requests().len(), count);
}

#[test]
fn publication_evidence_is_edition_bound_and_separate_from_access() {
    let server = FaultServer::start();
    let base = serve_ogc(&server);
    let (mut s, dir) = session();
    let original = describe_and_plan(&mut s, &base);
    let id = original.dataset_id.clone();
    assert_eq!(original.rights.printing, crate::UseDecision::Unknown);
    assert_eq!(original.rights.caching, crate::UseDecision::Unknown);
    let evidence = |release: &str| ServiceLicence {
        publication: Some(crate::PublicationReview {
            release_id: release.to_owned(),
            printing: Some(false),
            embedding: Some(false),
            redistribution: None,
        }),
        name: "Fixture terms".into(),
        attribution: "Fixture service".into(),
        url: Some("https://example.org/terms".into()),
        note: None,
        permits_storage: false,
    };
    assert!(
        s.set_service_licence(&id, evidence("different-edition"))
            .is_err()
    );
    s.set_service_licence(&id, evidence(&original.release.id))
        .unwrap();
    let before = server.requests().len();
    assert!(
        run(&mut s, original).is_err(),
        "stale approval must not be replayed"
    );
    let reviewed = plan(&s, &id);
    assert_eq!(server.requests().len(), before);
    assert_eq!(reviewed.rights.printing, crate::UseDecision::Blocked);
    serve_items(&server, &ogc_first_route(&reviewed, &s));
    let outcome = run(&mut s, reviewed).unwrap();
    let source = s.layer_source(&outcome.layer.id).unwrap().unwrap();
    assert_eq!(source.rights.printing, crate::UseDecision::Blocked);
    assert_eq!(source.rights.viewing, crate::UseDecision::Allowed);
    assert_eq!(source.rights.redistribution, crate::UseDecision::Unknown);
    let export = s.prepare_svg_export(64, 64, &crate::SvgExportOptions::default());
    assert!(matches!(export, Err(SessionError::Validation(ref errors))
        if errors.iter().any(|e| e.message.contains("printing is blocked"))));
    assert!(
        s.snapshot_portable_package(&s.document_id().to_string(), s.revision())
            .is_err()
    );
    let path = dir.path().join("local.bcarto");
    s.save_package(&path).unwrap();
    let reopened = Session::open_package(&path).unwrap();
    let old = reopened.layer_source(&outcome.layer.id).unwrap().unwrap();
    assert_eq!(old.snapshot.licence, source.snapshot.licence);
    assert_eq!(old.rights.viewing, crate::UseDecision::Allowed);
    assert_ne!(old.rights.printing, crate::UseDecision::Allowed);
    assert!(!reopened.render_png(64, 64).unwrap().is_empty());
    let forbidden = dir.path().join("preview.png");
    assert!(
        reopened
            .prepare_render_png(64, 64)
            .unwrap()
            .run(&forbidden, &mut |_| true)
            .is_err()
    );
    assert!(!forbidden.exists());

    // Changing restrictions or distribution consent under the same release
    // cannot retroactively upgrade the layer's stored rights.
    let mut changed = evidence(&source.snapshot.release.id);
    changed.permits_storage = true;
    changed.publication.as_mut().unwrap().redistribution = Some(true);
    s.set_service_licence(&id, changed).unwrap();
    let stale = s.layer_source(&outcome.layer.id).unwrap().unwrap();
    assert_eq!(stale.rights.redistribution, crate::UseDecision::Unknown);
    assert_eq!(stale.rights.caching, crate::UseDecision::Unknown);
}

// Reuse the same session, reviewed licence, area and no-publication assertions.
#[path = "arcgis_tests.rs"]
mod arcgis_tests;
