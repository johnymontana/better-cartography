//! The National Map products search (#354) against the #335 loopback fault
//! server and the committed `tnm/` fixtures. Routes are built with the
//! client's own [`tnm_products_url`], so a test serves exactly what the
//! client asks for. No public network.

use carto_catalog::{GeographicBounds, TNM_PRODUCTS_URL, three_dep_product};
use carto_testkit::catalog::fixtures::service_document;
use carto_testkit::catalog::server::{Fault, FaultServer, Resource};

use super::*;
use crate::{AreaKind, Bbox, PlanRequest};

/// Both 1° cells of the 1 arc-second pages (n41w100 and n41w101).
pub(crate) const WIDE: [f64; 4] = [-100.5, 40.2, -99.5, 40.8];
/// Inside the committed `raster/dem-4269-1as.tif` and inside n41w100 only:
/// east of n41w101's listed edge (-99.99833…).
pub(crate) const NARROW: [f64; 4] = [-99.998, 40.4965, -99.996, 40.4995];

pub(crate) fn bounds(b: [f64; 4]) -> GeographicBounds {
    GeographicBounds {
        west: b[0],
        south: b[1],
        east: b[2],
        north: b[3],
    }
}

/// The route the client asks `server` for: its path and query.
pub(crate) fn route(server: &FaultServer, product: &str, area: [f64; 4], offset: u64) -> String {
    let api = format!("{}/api/v1/products", server.base_url());
    let p = three_dep_product(product).unwrap();
    tnm_products_url(&api, p.tnm_dataset, &bounds(area), offset)
        .strip_prefix(&server.base_url())
        .unwrap()
        .to_string()
}

/// A `tnm/` fixture with `{{base}}` as the server's URL.
pub(crate) fn tnm_body(server: &FaultServer, name: &str) -> Vec<u8> {
    service_document(&format!("tnm/{name}"), &server.base_url())
}

/// A page fixture as the only page: its `total` is its item count.
pub(crate) fn alone(bytes: Vec<u8>) -> Vec<u8> {
    let mut page: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    page["total"] = page["items"].as_array().unwrap().len().into();
    serde_json::to_vec(&page).unwrap()
}

pub(crate) fn json(bytes: Vec<u8>) -> Resource {
    Resource::new(bytes, "\"tnm\"", "application/json").without_validators()
}

/// Serve `pages` (in order, at their running offsets) for `product` over
/// `area`.
pub(crate) fn serve_pages(server: &FaultServer, product: &str, area: [f64; 4], pages: &[Vec<u8>]) {
    let mut offset = 0;
    for page in pages {
        server.set_resource(&route(server, product, area, offset), json(page.clone()));
        let v: serde_json::Value = serde_json::from_slice(page).unwrap();
        offset += v["items"].as_array().unwrap().len() as u64;
    }
}

/// A lon/lat map viewing `area`, its USGS datasets and searches on
/// `server`.
pub(crate) fn session_at(server: &FaultServer, area: [f64; 4]) -> Session {
    let mut s = Session::new("3DEP");
    s.set_crs("EPSG:4326").unwrap();
    s.set_view_extent(Bbox::new(area[0], area[1], area[2], area[3]))
        .unwrap();
    s.set_catalog_usgs_base_url(Some(&server.base_url()))
        .unwrap();
    s.take_change_events();
    s
}

/// A server with the two 1 arc-second pages over [`WIDE`].
pub(crate) fn one_arc_second_server() -> FaultServer {
    let server = FaultServer::start();
    let pages = [
        tnm_body(&server, "products-1as-page-1.json"),
        tnm_body(&server, "products-1as-page-2.json"),
    ];
    serve_pages(&server, "3dep-1as", WIDE, &pages);
    // The missing-metadata answer, for the capability tests' accept.
    server
}

/// A session over [`WIDE`] on `server`, which answers the missing-metadata
/// fixture there (so `accept` has a conflict to clear).
pub(crate) fn session_over(server: &FaultServer) -> Session {
    serve_pages(
        server,
        "3dep-1as",
        WIDE,
        &[tnm_body(server, "products-missing.json")],
    );
    session_at(server, WIDE)
}

fn query(dataset: &str, accept: &[&str]) -> ElevationProductQuery {
    ElevationProductQuery {
        project_id: None,
        utm_zone: None,
        dataset_id: dataset.into(),
        area: AreaKind::MapExtent,
        accept: accept.iter().map(|a| a.to_string()).collect(),
    }
}

fn search(s: &mut Session, dataset: &str, accept: &[&str]) -> ElevationProductSearch {
    s.catalog_query_elevation_products(query(dataset, accept))
        .unwrap()
}

fn problem_of(error: SessionError) -> (String, String) {
    match error {
        SessionError::Validation(problems) => {
            (problems[0].code.clone(), problems[0].message.clone())
        }
        other => panic!("not a validation problem: {other}"),
    }
}

/// Two pages, offset stepped by what each returned until `total`; both
/// recorded with their digests; the request is the frozen lon/lat bbox.
#[test]
fn tnm_query_pages_until_total() {
    let server = one_arc_second_server();
    let mut s = session_at(&server, WIDE);
    let found = search(&mut s, "usgs.3dep-1as", &[]);
    assert_eq!(found.total, 3);
    assert_eq!(found.candidates.len(), 3);
    assert_eq!(found.pages.len(), 2);
    assert!(found.pages.iter().all(|p| p.sha256.is_some()));
    assert_eq!(found.area.crs, "EPSG:4326");
    assert_eq!(found.area.axis_order, "lon_lat");
    assert_eq!(
        found.request_url,
        server.url(&route(&server, "3dep-1as", WIDE, 0))
    );
    assert!(
        found
            .request_url
            .contains("bbox=-100.5,40.2,-99.5,40.8&prodFormats=GeoTIFF&max=50&offset=0"),
        "{}",
        found.request_url
    );
    assert!(
        found
            .request_url
            .contains("datasets=National+Elevation+Dataset+%28NED%29+1+arc-second")
    );
    let log = server.requests();
    assert_eq!(log.len(), 2);
    assert!(log[1].route.ends_with("&offset=2"), "{}", log[1].route);
    assert!(found.stored);
    // The real endpoint is the default.
    let fresh = Session::new("Default");
    let p = fresh
        .prepare_elevation_query(query("usgs.3dep-1as", &[]))
        .unwrap();
    assert_eq!(p.api_url, TNM_PRODUCTS_URL);
}

/// More than ten pages of fifty are refused before any item is used.
#[test]
fn tnm_query_page_cap_refuses() {
    let server = FaultServer::start();
    let mut page: serde_json::Value =
        serde_json::from_slice(&tnm_body(&server, "products-1as-page-1.json")).unwrap();
    page["total"] = 501.into();
    server.set_resource(
        &route(&server, "3dep-1as", WIDE, 0),
        json(serde_json::to_vec(&page).unwrap()),
    );
    let mut s = session_at(&server, WIDE);
    let error = s
        .catalog_query_elevation_products(query("usgs.3dep-1as", &[]))
        .unwrap_err();
    let (code, message) = problem_of(error);
    assert_eq!(code, "range");
    assert!(
        message.contains("too many products; choose a smaller area"),
        "{message}"
    );
    assert_eq!(server.requests().len(), 1);
    assert_eq!(
        s.catalog().describe("usgs.3dep-1as").unwrap().release.id,
        "unpinned"
    );
}

/// `total: 0` is no coverage, not a failure: nothing selected or stored,
/// and the plan stays blocked with the remedy.
#[test]
fn tnm_query_empty_coverage_is_valid_empty() {
    let server = FaultServer::start();
    serve_pages(
        &server,
        "3dep-1as",
        WIDE,
        &[tnm_body(&server, "products-empty.json")],
    );
    let mut s = session_at(&server, WIDE);
    let found = search(&mut s, "usgs.3dep-1as", &[]);
    assert_eq!(found.total, 0);
    assert!(found.candidates.is_empty());
    assert!(found.selection.is_none());
    assert!(!found.stored);
    let plan = s
        .catalog_plan(PlanRequest {
            area_rule: Default::default(),
            dataset_id: "usgs.3dep-1as".into(),
            area: AreaKind::MapExtent,
            clip: true,
            layer_name: None,
            credential: carto_catalog::CredentialRef::None,
            zoom: None,
            service_options: None,
            ogc_imagery: None,
        })
        .unwrap();
    assert!(!plan.acquirable);
    assert!(
        plan.blockers[0]
            .reason()
            .contains("search The National Map for this area first"),
        "{:?}",
        plan.blockers
    );
}

/// A 1/3 arc-second or 1 m product listed for a 1 arc-second search is
/// excluded with the reason, never taken as equivalent.
#[test]
fn tnm_query_mixed_resolution_is_excluded_with_reason() {
    let server = FaultServer::start();
    serve_pages(
        &server,
        "3dep-1as",
        WIDE,
        &[tnm_body(&server, "products-mixed.json")],
    );
    let mut s = session_at(&server, WIDE);
    let found = search(&mut s, "usgs.3dep-1as", &[]);
    let ids: Vec<&str> = found
        .candidates
        .iter()
        .map(|c| c.source_id.as_str())
        .collect();
    assert_eq!(ids, ["fx1as0000000000000000011"]);
    assert_eq!(found.candidates[0].native_resolution, "1 arc-second");
    assert_eq!(found.candidates[0].horizontal_crs, "EPSG:4269");
    let reason = |id: &str| {
        found
            .excluded
            .iter()
            .find(|x| x.source_id.as_deref() == Some(id))
            .map(|x| x.reason.clone())
    };
    assert!(
        reason("fx13as000000000000000012")
            .unwrap()
            .starts_with("a 1/3 arc-second product, not 1 arc-second"),
        "{:?}",
        found.excluded
    );
    assert!(
        reason("fx1m00000000000000000013")
            .unwrap()
            .starts_with("a 1 m product, not 1 arc-second")
    );
    // Products this build does not read are named.
    assert!(
        found
            .excluded
            .iter()
            .any(|x| x.source_id.is_none() && x.title.contains("1/9 arc-second"))
    );
    assert!(found.selection.is_some());
}

/// The newest publicationDate of each 1° cell is selected; older versions
/// stay listed, superseded; `lastUpdated` (a metadata edit) never ranks.
#[test]
fn tnm_query_newest_version_per_cell_selected() {
    let server = one_arc_second_server();
    let mut s = session_at(&server, WIDE);
    let found = search(&mut s, "usgs.3dep-1as", &[]);
    let by = |id: &str| {
        found
            .candidates
            .iter()
            .find(|c| c.source_id == id)
            .unwrap()
            .clone()
    };
    let newer = by("fx1as0000000000000000002");
    let older = by("fx1as0000000000000000001");
    assert!(newer.selected);
    assert_eq!(newer.cell.as_deref(), Some("n41w100"));
    // The older version was re-listed later (lastUpdated 2026) but is older.
    assert!(older.last_updated.as_deref().unwrap().starts_with("2026"));
    assert!(!older.selected);
    assert_eq!(
        older.superseded_by.as_deref(),
        Some("fx1as0000000000000000002")
    );
    assert!(by("fx1as0000000000000000003").selected);
    let selection = found.selection.unwrap();
    assert_eq!(selection.assets.len(), 2);
    assert!(selection.release.id.starts_with("tnm-"));
    assert_eq!(selection.release.id.len(), 16);
    assert_eq!(selection.release.date.as_deref(), Some("2024-01-02"));
    assert!(selection.release.pinned);
    assert_eq!(
        selection
            .release
            .note
            .as_deref()
            .unwrap()
            .split("; ")
            .next(),
        Some("selected the newest publication per 1° cell (1 older versions listed, not used)")
    );
    let item = selection.assets[0].item.as_ref().unwrap();
    assert!(
        item.metadata_url
            .as_deref()
            .unwrap()
            .contains("/catalog/item/")
    );
    // Stored: the plan now names those files.
    let d = s.catalog().describe("usgs.3dep-1as").unwrap();
    assert_eq!(d.release, selection.release);
    assert_eq!(d.pinned_assets, selection.assets);
}

/// A selected product without a publicationDate is a blocking conflict:
/// nothing is stored until it is accepted, and then the release has no
/// date. A missing size is a warning; a missing bbox excludes the item.
#[test]
fn tnm_query_missing_metadata_needs_accept() {
    let server = FaultServer::start();
    let mut s = session_over(&server);
    let found = search(&mut s, "usgs.3dep-1as", &[]);
    let codes: Vec<(&str, bool, bool)> = found
        .conflicts
        .iter()
        .map(|c| (c.code.as_str(), c.blocking, c.accepted))
        .collect();
    assert_eq!(
        codes,
        [
            ("metadata_missing", true, false),
            ("size_unknown", false, false)
        ]
    );
    assert!(
        found.conflicts[0]
            .reason
            .contains("fx1as0000000000000000022")
    );
    assert_eq!(
        found
            .excluded
            .iter()
            .find(|x| x.source_id.as_deref() == Some("fx1as0000000000000000023"))
            .unwrap()
            .reason,
        "no valid boundingBox"
    );
    assert!(found.selection.is_none());
    assert!(!found.stored);
    assert_eq!(
        s.catalog().describe("usgs.3dep-1as").unwrap().release.id,
        "unpinned"
    );
    // Accepted: stored, without a release date; the download is unknown
    // with the reason.
    let found = search(&mut s, "usgs.3dep-1as", &["metadata_missing"]);
    assert!(found.conflicts[0].accepted);
    assert!(found.stored);
    let selection = found.selection.unwrap();
    assert_eq!(selection.release.date, None);
    assert_eq!(selection.accepted, ["metadata_missing"]);
    let plan = s
        .catalog_plan(PlanRequest {
            area_rule: Default::default(),
            dataset_id: "usgs.3dep-1as".into(),
            area: AreaKind::MapExtent,
            clip: true,
            layer_name: None,
            credential: carto_catalog::CredentialRef::None,
            zoom: None,
            service_options: None,
            ogc_imagery: None,
        })
        .unwrap();
    assert!(plan.acquirable, "{:?}", plan.blockers);
    assert_eq!(plan.estimates.download_bytes.value, None);
    assert!(
        plan.estimates
            .download_bytes
            .reason
            .as_deref()
            .unwrap()
            .contains("listed no size")
    );
    // A code that cannot be accepted is refused before any request.
    let requests = server.requests().len();
    let error = s
        .catalog_query_elevation_products(query("usgs.3dep-1m", &["mixed_projects"]))
        .unwrap_err();
    assert_eq!(problem_of(error).0, "enum");
    assert_eq!(server.requests().len(), requests);
}

/// 1 m tiles are listed with their project's UTM zone; tiles of two
/// projects or zones are a blocking conflict, and adding 1 m is refused.
#[test]
fn tnm_query_1m_mixed_projects_listed_not_addable() {
    let area = [-102.2, 40.4, -99.9, 40.6];
    let server = FaultServer::start();
    serve_pages(
        &server,
        "3dep-1m",
        area,
        &[String::from_utf8(tnm_body(&server, "products-mixed.json"))
            .unwrap()
            .replace("fx1m", "fa10")
            .into_bytes()],
    );
    let mut s = session_at(&server, area);
    let found = search(&mut s, "usgs.3dep-1m", &[]);
    let listed: Vec<(&str, Option<&str>)> = found
        .candidates
        .iter()
        .map(|c| (c.horizontal_crs.as_str(), c.cell.as_deref()))
        .collect();
    assert_eq!(
        listed,
        [
            ("EPSG:26914", Some("14 x45y449")),
            ("EPSG:26913", Some("13 x76y449"))
        ]
    );
    let conflict = &found.conflicts[0];
    assert_eq!(
        (conflict.code.as_str(), conflict.blocking, conflict.accepted),
        ("mixed_projects", true, false)
    );
    assert!(conflict.reason.contains("FX_ProjectA_2020 (EPSG:26914)"));
    assert!(found.selection.is_none());
    assert!(!found.stored);
    let plan = s
        .catalog_plan(PlanRequest {
            area_rule: Default::default(),
            dataset_id: "usgs.3dep-1m".into(),
            area: AreaKind::MapExtent,
            clip: true,
            layer_name: None,
            credential: carto_catalog::CredentialRef::None,
            zoom: None,
            service_options: None,
            ogc_imagery: None,
        })
        .unwrap();
    assert!(!plan.acquirable);
    assert!(
        plan.blockers[0]
            .reason()
            .contains("Find surveys for this area and choose a project")
    );
}

/// A non-empty `errors` array, a body that is not JSON and one missing a
/// field are failures naming why; nothing is stored.
#[test]
fn tnm_query_error_array_and_malformed_fail() {
    let server = FaultServer::start();
    let at = route(&server, "3dep-1as", WIDE, 0);
    let mut s = session_at(&server, WIDE);
    server.set_resource(&at, json(tnm_body(&server, "products-error.json")));
    let (code, message) = problem_of(
        s.catalog_query_elevation_products(query("usgs.3dep-1as", &[]))
            .unwrap_err(),
    );
    assert_eq!(code, "service_exception");
    assert!(
        message.contains("must be numeric and have at least four numbers"),
        "{message}"
    );
    server.script(
        &at,
        vec![Fault::Malformed {
            mime: "application/json",
            body: b"<html>gateway</html>".to_vec(),
        }],
    );
    let (code, message) = problem_of(
        s.catalog_query_elevation_products(query("usgs.3dep-1as", &[]))
            .unwrap_err(),
    );
    assert_eq!(code, "malformed");
    assert!(message.contains("not JSON"), "{message}");
    server.set_resource(&at, json(br#"{"items":[],"errors":[]}"#.to_vec()));
    let (_, message) = problem_of(
        s.catalog_query_elevation_products(query("usgs.3dep-1as", &[]))
            .unwrap_err(),
    );
    assert!(message.contains("no `total` count"), "{message}");
    assert_eq!(
        s.catalog().describe("usgs.3dep-1as").unwrap().release.id,
        "unpinned"
    );
}

/// A product whose download is on another host than the dataset declares
/// is excluded, never fetched.
#[test]
fn tnm_query_foreign_download_host_excluded() {
    let server = FaultServer::start();
    let page = alone(service_document(
        "tnm/products-1as-page-2.json",
        "https://elsewhere.example",
    ));
    serve_pages(&server, "3dep-1as", WIDE, &[page]);
    let mut s = session_at(&server, WIDE);
    let found = search(&mut s, "usgs.3dep-1as", &[]);
    assert!(found.candidates.is_empty());
    let x = &found.excluded[0];
    assert_eq!(x.source_id.as_deref(), Some("fx1as0000000000000000003"));
    assert!(
        x.reason
            .starts_with("downloads from elsewhere.example, not 127.0.0.1:"),
        "{}",
        x.reason
    );
    assert!(found.selection.is_none());
}

/// A scripted answer for [`get`]: 429s (with an optional `Retry-After`)
/// then a 200; the result, the requests sent and each wait.
fn scripted_get(
    retry_after: &[Option<&str>],
    max_wait_s: u64,
) -> (Result<(), String>, usize, Vec<u64>) {
    use std::cell::RefCell;
    use std::collections::BTreeMap;
    let mut sent = 0usize;
    let waits = RefCell::new(Vec::new());
    let mut fetch = |_: &str, _: usize| -> Result<HttpResponse, SessionError> {
        let n = sent;
        sent += 1;
        let mut headers = BTreeMap::new();
        let status = match retry_after.get(n) {
            Some(value) => {
                if let Some(v) = value {
                    headers.insert("retry-after".to_string(), vec![v.to_string()]);
                }
                429
            }
            None => 200,
        };
        Ok(HttpResponse {
            request_bytes: 0,
            header_bytes: 0,
            status,
            headers,
            bytes: b"{}".to_vec(),
        })
    };
    let wait = |s: u64| waits.borrow_mut().push(s);
    let result = get(
        "http://127.0.0.1:1/api/v1/products?x=1",
        &AcquisitionLimits::default(),
        max_wait_s,
        &mut fetch,
        &wait,
    )
    .map(|_| ())
    .map_err(|e| e.to_string());
    (result, sent, waits.into_inner())
}

/// A 429 without `Retry-After` is retried once after the default wait; the
/// inline (locked) search refuses a `Retry-After` over its cap at once,
/// while the off-lock search waits it out.
#[test]
fn tnm_get_retry_waits_and_inline_cap() {
    // No Retry-After: one retry after the default wait.
    let (result, sent, waits) = scripted_get(&[None], MAX_RETRY_WAIT_S);
    assert_eq!(result, Ok(()));
    assert_eq!((sent, waits), (2, vec![DEFAULT_RETRY_WAIT_S]));
    // A long HTTP-date wait must not become the short default retry.
    let (result, sent, waits) =
        scripted_get(&[Some("Fri, 06 Nov 2099 08:49:37 GMT")], MAX_RETRY_WAIT_S);
    assert!(result.unwrap_err().starts_with("throttled"));
    assert_eq!((sent, waits), (1, vec![]));
    // A second 429 is throttled.
    let (result, sent, _) = scripted_get(&[None, None], MAX_RETRY_WAIT_S);
    assert!(result.unwrap_err().starts_with("throttled"));
    assert_eq!(sent, 2);
    // 30 s: waited off the lock; refused at once inline (one request).
    let (result, sent, waits) = scripted_get(&[Some("30")], MAX_RETRY_WAIT_S);
    assert_eq!((result, sent, waits), (Ok(()), 2, vec![30]));
    let (result, sent, waits) = scripted_get(&[Some("30")], INLINE_MAX_RETRY_WAIT_S);
    assert!(result.unwrap_err().contains("retry after 30 s"));
    assert_eq!((sent, waits), (1, vec![]));
    // Within the inline cap it is waited out.
    let (result, _, waits) = scripted_get(&[Some("10")], INLINE_MAX_RETRY_WAIT_S);
    assert_eq!((result, waits), (Ok(()), vec![10]));
    // Over a minute is refused off the lock too.
    let (result, sent, _) = scripted_get(&[Some("61")], MAX_RETRY_WAIT_S);
    assert!(result.is_err());
    assert_eq!(sent, 1);
}

/// One 429 is waited out (`Retry-After`), then the page is read.
#[test]
fn tnm_query_throttled_once_then_answers() {
    let server = FaultServer::start();
    let at = route(&server, "3dep-1as", WIDE, 0);
    server.script(
        &at,
        vec![
            Fault::RateLimited { retry_after_s: 0 },
            Fault::Ok(json(alone(tnm_body(&server, "products-1as-page-2.json")))),
        ],
    );
    let mut s = session_at(&server, WIDE);
    let found = search(&mut s, "usgs.3dep-1as", &[]);
    assert_eq!(found.candidates.len(), 1);
    assert_eq!(server.requests().len(), 2);
    // Twice is throttled.
    server.script(&at, vec![Fault::RateLimited { retry_after_s: 0 }]);
    let error = s
        .catalog_query_elevation_products(query("usgs.3dep-1as", &[]))
        .unwrap_err();
    assert!(
        matches!(
            error,
            SessionError::Acquisition(AcquisitionFailure::Throttled { .. })
        ),
        "{error}"
    );
}

/// A project can be delivered twice along a UTM boundary. Both choices
/// share a project ID and reported period, but are distinct native grids.
#[test]
fn tnm_same_survey_adjacent_utm_zones_need_an_explicit_grid() {
    use carto_testkit::catalog::usgs_project as fx;
    let server = FaultServer::start();
    let area = [-102.0001, 39.9999, -101.9999, 40.0001];
    let mut records = Vec::new();
    for (zone, x) in [(13, 75), (14, 24)] {
        let change = |s: &str| {
            s.replace("13_x47y443", &format!("{zone}_x{x}y444"))
                .replace("13 x47y443", &format!("{zone} x{x}y444"))
                .replace("13N", &format!("{zone}N"))
                .replace(">13<", &format!(">{zone}<"))
        };
        let mut row = fx::products(&server)["items"][0].clone();
        row["sourceId"] = format!("{zone:024x}").into();
        row["boundingBox"] =
            serde_json::json!({"minX":-102.04,"minY":39.94,"maxX":-101.92,"maxY":40.04});
        for field in ["title", "downloadURL"] {
            row[field] = change(row[field].as_str().unwrap()).into();
        }
        records.push(row);
        let xml = change(&fx::metadata(443, fx::PROJECT));
        server.set_resource(
            &change(&fx::route(443, fx::PROJECT, true)),
            Resource::new(xml.into_bytes(), "\"zone\"", "application/xml"),
        );
    }
    serve_pages(
        &server,
        "3dep-1m",
        area,
        &[
            serde_json::to_vec(&serde_json::json!({"total":2,"errors":[],"items":records}))
                .unwrap(),
        ],
    );
    let mut s = session_at(&server, area);
    let mut q = query(fx::DATASET, &[]);
    q.project_id = Some(fx::PROJECT.into());
    let choices = s.catalog_query_elevation_products(q.clone()).unwrap();
    assert!(!choices.stored);
    assert_eq!(choices.surveys.len(), 2);
    assert!(
        choices.surveys.iter().all(|c| c.blocker.is_none()),
        "{:?}",
        choices.surveys
    );
    for zone in [13, 14] {
        q.utm_zone = Some(zone);
        let selected = s
            .catalog_query_elevation_products(q.clone())
            .unwrap()
            .selection
            .unwrap();
        assert_eq!(selected.assets.len(), 1);
        assert_eq!(
            selected.assets[0]
                .item
                .as_ref()
                .unwrap()
                .survey
                .as_ref()
                .unwrap()
                .footprint
                .utm_zone,
            zone
        );
    }
}

#[test]
fn tnm_refuses_one_source_id_shared_by_two_projects_before_fetching_metadata() {
    use carto_testkit::catalog::usgs_project as fx;
    let server = FaultServer::start();
    let mut body = fx::products(&server);
    body["items"][1]["sourceId"] = body["items"][0]["sourceId"].clone();
    serve_pages(
        &server,
        "3dep-1m",
        fx::NEAR,
        &[serde_json::to_vec(&body).unwrap()],
    );
    let mut session = session_at(&server, fx::NEAR);
    let error = session
        .catalog_query_elevation_products(query(fx::DATASET, &[]))
        .unwrap_err();
    assert_eq!(problem_of(error).0, "conflict");
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn tnm_project_untrusted_records_and_server_errors_never_reach_history() {
    use carto_testkit::catalog::usgs_project as fx;
    let server = FaultServer::start();
    let path = route(&server, "3dep-1m", fx::NEAR, 0);
    let mut s = session_at(&server, fx::NEAR);
    let mut page = fx::products(&server);
    page["items"][0]["downloadURL"] = format!(
        "{}/StagedProducts/Elevation/1m/Projects/never-share-this/plain.tif",
        server.base_url()
    )
    .into();
    page["items"][1]["sourceId"] = "token=never-share-this".into();
    page["items"][2]["title"] = "never-share-this".into();
    server.set_resource(&path, json(serde_json::to_vec(&page).unwrap()));
    let result = search(&mut s, fx::DATASET, &[]);
    assert!(result.candidates.is_empty() && !result.stored && result.selection.is_none());
    assert!(
        !serde_json::to_string(&result)
            .unwrap()
            .contains("never-share-this")
    );
    assert_eq!(server.requests().len(), 1);
    for body in [
        r#"{"errors":[{"message":"token=never-share-this"}]}"#,
        r#"<ServiceExceptionReport><ServiceException code="never-share-this">token=never-share-this</ServiceException></ServiceExceptionReport>"#,
    ] {
        server.set_resource(&path, json(body.as_bytes().to_vec()));
        let error = s
            .catalog_query_elevation_products(query(fx::DATASET, &[]))
            .unwrap_err();
        assert!(!format!("{error:?}").contains("never-share-this"));
    }
    assert_eq!(server.requests().len(), 3);
}
