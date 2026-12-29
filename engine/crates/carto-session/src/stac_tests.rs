//! STAC discovery against the #335 loopback fault server and the committed
//! `stac/` fixtures (#347). No public network.

use std::sync::atomic::AtomicBool;

use carto_catalog::{Area, AreaKind, GeographicBounds, LicenceStatus, ServiceKind, StacMode};
use carto_core::Bbox;
use carto_testkit::catalog::fixtures::{read, service_document};
use carto_testkit::catalog::server::{FaultServer, Resource};

use super::*;
use crate::catalog_service::{describe_service, tests::route};

/// The conformance area: every fixture item meets it.
pub(crate) const AREA: [f64; 4] = [10.0, 50.0, 10.1, 50.08];

fn json(bytes: Vec<u8>) -> Resource {
    Resource::new(bytes, "\"stac\"", "application/json")
}

/// A `stac/` document with `{{base}}` as the server's root.
pub(crate) fn doc(server: &FaultServer, name: &str) -> Vec<u8> {
    service_document(name, &server.base_url())
}

/// A band file, with a strong ETag of its name.
pub(crate) fn band(name: &str) -> Resource {
    Resource::new(
        read(name),
        &format!("\"{}\"", name.replace('/', "-")),
        "image/tiff",
    )
}

/// Every band file at `/stac/bands/…`.
pub(crate) fn serve_bands(server: &FaultServer) {
    for (item, bands) in [
        ("s2-32632", &["B04", "B03", "B02", "SCL"][..]),
        ("s2-32633", &["B04", "B03", "B02"][..]),
        ("partial", &["B04", "B03", "B02"][..]),
        ("cloudy", &["B04"][..]),
    ] {
        for b in bands {
            let name = format!("stac/bands/{item}/{b}.tif");
            server.set_resource(&format!("/{name}"), band(&name));
        }
    }
}

/// The items at `/stac/items/<id>.json` (static) and as API items.
pub(crate) fn serve_items(server: &FaultServer) {
    for item in [
        "s2-32632",
        "s2-32633",
        "partial",
        "cloudy",
        "missing-band",
        "signed",
    ] {
        let bytes = doc(server, &format!("stac/items/{item}.json"));
        server.set_resource(&format!("/stac/items/{item}.json"), json(bytes.clone()));
        server.set_resource(
            &format!("/stac/api/collections/s2-fixture/items/{item}"),
            json(bytes),
        );
    }
}

/// The search route the API's first page answers for `bbox` (and
/// `datetime`), as [`StacClient::search`] sends it.
pub(crate) fn search_route(server: &FaultServer, bbox: [f64; 4], datetime: Option<&str>) -> String {
    let mut url = format!(
        "{}/stac/api/search?collections=s2-fixture&bbox={},{},{},{}",
        server.base_url(),
        bbox[0],
        bbox[1],
        bbox[2],
        bbox[3]
    );
    if let Some(d) = datetime {
        url.push_str(&format!("&datetime={}", query_value(d)));
    }
    url.push_str("&limit=100");
    route(&url)
}

/// A STAC API on `server` at `/stac/api`, with every item and band; the
/// search's first page at the area's route. Returns the API root.
pub(crate) fn serve_api(server: &FaultServer) -> String {
    let base = server.url("/stac/api");
    server.set_resource("/stac/api", json(doc(server, "stac/api/landing.json")));
    server.set_resource(
        "/stac/api/conformance",
        json(doc(server, "stac/api/conformance.json")),
    );
    let collection = doc(server, "stac/api/collection-s2.json");
    server.set_resource(
        "/stac/api/collections",
        json(
            format!(
                "{{\"collections\":[{}],\"links\":[]}}",
                String::from_utf8(collection.clone()).unwrap().trim()
            )
            .into_bytes(),
        ),
    );
    server.set_resource("/stac/api/collections/s2-fixture", json(collection));
    let page1 = doc(server, "stac/api/search-page-1.json");
    // One sample item for describe.
    server.set_resource(
        "/stac/api/collections/s2-fixture/items?limit=1",
        json(page1.clone()),
    );
    server.set_resource(&search_route(server, AREA, None), json(page1));
    server.set_resource(
        "/stac/api/search?page=2",
        json(doc(server, "stac/api/search-page-2.json")),
    );
    serve_items(server);
    serve_bands(server);
    base
}

/// The static catalog on `server`; returns its `catalog.json` URL.
pub(crate) fn serve_static(server: &FaultServer) -> String {
    server.set_resource(
        "/stac/static/catalog.json",
        json(doc(server, "stac/static/catalog.json")),
    );
    server.set_resource(
        "/stac/static/collection.json",
        json(doc(server, "stac/static/collection.json")),
    );
    serve_items(server);
    serve_bands(server);
    server.url("/stac/static/catalog.json")
}

fn describe(url: &str) -> Result<carto_catalog::ServiceDescription, SessionError> {
    describe_service(url, &AcquisitionLimits::default(), &AtomicBool::new(false))
}

fn problem(error: SessionError) -> (String, String, String) {
    match error {
        SessionError::Validation(p) => (p[0].path.clone(), p[0].code.clone(), p[0].message.clone()),
        other => panic!("not a validation problem: {other}"),
    }
}

pub(crate) fn area() -> Area {
    Area::freeze(
        AreaKind::MapExtent,
        GeographicBounds {
            west: AREA[0],
            south: AREA[1],
            east: AREA[2],
            north: AREA[3],
        },
        "EPSG:4326",
        Bbox::new(AREA[0], AREA[1], AREA[2], AREA[3]),
        0,
    )
    .unwrap()
}

#[test]
fn stac_api_describe_reads_conformance_collection_and_bands() {
    let server = FaultServer::start();
    let base = serve_api(&server);
    let d = describe(&base).unwrap();
    assert_eq!(d.kind, ServiceKind::Stac);
    assert_eq!(d.version, "1.0.0");
    assert_eq!(d.title.as_deref(), Some("Fixture STAC API"));
    assert_eq!(d.datasets.len(), 1, "{:?}", d.unsupported);
    let x = &d.datasets[0];
    assert!(x.id.starts_with("stac.s2-fixture-"), "{}", x.id);
    assert_eq!(x.provider_id, "stac");
    // Licence: the collection's terms, which the user must record.
    assert_eq!(x.licence.status, LicenceStatus::Varies);
    let note = x.licence.note.as_deref().unwrap();
    assert!(note.contains("license: various"), "{note}");
    assert!(note.contains("https://example.org/fixture-terms"), "{note}");
    let endpoint = x.service.as_ref().unwrap();
    assert_eq!(endpoint.kind, ServiceKind::Stac);
    assert_eq!(endpoint.service_url, base);
    assert!(
        endpoint
            .conformance
            .iter()
            .any(|c| c.ends_with("/item-search")),
        "{:?}",
        endpoint.conformance
    );
    let stac = endpoint.stac.as_ref().unwrap();
    assert_eq!(stac.mode, StacMode::Api);
    assert_eq!(stac.collection_id, "s2-fixture");
    // Bands from eo:bands/raster:bands, not from file names.
    assert_eq!(stac.red.asset_key, "red");
    assert_eq!(stac.red.eo_name.as_deref(), Some("B04"));
    assert_eq!(stac.green.common_name.as_deref(), Some("green"));
    assert_eq!(stac.blue.data_type, "uint16");
    assert_eq!(stac.red.nodata, Some(0.0));
    assert_eq!(stac.red.scale, 0.0001);
    assert_eq!(stac.red.offset, -0.1);
    assert_eq!(stac.resolution_m, 1000.0);
    assert_eq!(stac.recipe_id, None, "no recipe for a loopback API");
    // One asset host: the descriptor's destination; the API stays the URL.
    let host = authority_of(&base);
    assert_eq!(stac.asset_host, host);
    assert_eq!(x.network.destination_host, host);
    assert!(
        x.network.sends.contains("item searches"),
        "{}",
        x.network.sends
    );
    assert_eq!(
        x.detail.as_deref(),
        Some("1000 m native (collection metadata)")
    );
    // In the session's catalog after describe; plannable, blocked by the
    // licence until the user records it.
    let mut s = crate::Session::new("STAC");
    s.set_crs("EPSG:4326").unwrap();
    s.catalog_add_service(d.clone()).unwrap();
    let plan = s
        .catalog_plan(carto_catalog::PlanRequest {
            area_rule: Default::default(),
            dataset_id: x.id.clone(),
            area: AreaKind::CurrentView {
                extent: Bbox::new(AREA[0], AREA[1], AREA[2], AREA[3]),
            },
            clip: true,
            layer_name: None,
            credential: carto_catalog::CredentialRef::None,
            zoom: None,
            service_options: None,
            ogc_imagery: None,
        })
        .unwrap();
    assert!(!plan.acquirable);
    assert!(matches!(
        plan.blockers[..],
        [carto_catalog::Blocker::LicenceVaries { .. }]
    ));
    assert_eq!(plan.stages.len(), 5);
}

#[test]
fn stac_without_item_search_conformance_is_refused_with_its_classes() {
    let server = FaultServer::start();
    let base = serve_api(&server);
    let landing = String::from_utf8(doc(&server, "stac/api/landing.json"))
        .unwrap()
        .replace("\"https://api.stacspec.org/v1.0.0/item-search\",", "");
    server.set_resource("/stac/api", json(landing.into_bytes()));
    let (path, code, message) = problem(describe(&base).unwrap_err());
    assert_eq!((path.as_str(), code.as_str()), ("/url", "unsupported"));
    assert!(message.contains("item-search"), "{message}");
    assert!(
        message.contains("https://api.stacspec.org/v1.0.0/core"),
        "names the classes listed: {message}"
    );
    // A landing without conformsTo is asked for /conformance.
    let landing = String::from_utf8(doc(&server, "stac/api/landing.json")).unwrap();
    let mut value: serde_json::Value = serde_json::from_str(&landing).unwrap();
    value.as_object_mut().unwrap().remove("conformsTo");
    let mut links = value["links"].as_array().unwrap().clone();
    links.push(serde_json::json!({"rel": "search", "href": "x", "method": "GET"}));
    value["links"] = links.into();
    server.set_resource("/stac/api", json(serde_json::to_vec(&value).unwrap()));
    server.set_resource(
        "/stac/api/conformance",
        json(br#"{"conformsTo":["https://api.stacspec.org/v1.0.0/core"]}"#.to_vec()),
    );
    let (_, code, message) = problem(describe(&base).unwrap_err());
    assert_eq!(code, "unsupported");
    assert!(
        message.contains("it lists: https://api.stacspec.org/v1.0.0/core"),
        "{message}"
    );
}

#[test]
fn stac_static_catalog_walks_children_within_bounds() {
    let server = FaultServer::start();
    let url = serve_static(&server);
    let d = describe(&url).unwrap();
    assert_eq!(d.kind, ServiceKind::Stac);
    assert_eq!(d.datasets.len(), 1, "{:?}", d.unsupported);
    let stac = d.datasets[0]
        .service
        .as_ref()
        .unwrap()
        .stac
        .clone()
        .unwrap();
    assert_eq!(stac.mode, StacMode::Static);
    // A static search walks the collection's item links and filters by
    // bbox and datetime here.
    let endpoint = d.datasets[0].service.clone().unwrap();
    let all = stac_search(
        &endpoint,
        &area(),
        &SceneFilters::default(),
        &AcquisitionLimits::default(),
        &AtomicBool::new(false),
    )
    .unwrap();
    let ids: Vec<&str> = all.candidates.iter().map(|c| c.item_id.as_str()).collect();
    assert_eq!(ids, ["s2-32632", "s2-32633"]);
    assert_eq!(all.truncated, None);
    let august_2 = stac_search(
        &endpoint,
        &area(),
        &SceneFilters {
            datetime: Some("2026-08-02T00:00:00Z/..".into()),
            ..SceneFilters::default()
        },
        &AcquisitionLimits::default(),
        &AtomicBool::new(false),
    )
    .unwrap();
    let ids: Vec<&str> = august_2
        .candidates
        .iter()
        .map(|c| c.item_id.as_str())
        .collect();
    assert_eq!(ids, ["s2-32633"]);
    // Bounded: a chain of children deeper than the limit is not followed,
    // and the description says so.
    let deep = FaultServer::start();
    for i in 0..=MAX_STATIC_DEPTH + 1 {
        let body = serde_json::json!({
            "type": "Catalog", "stac_version": "1.0.0", "id": format!("c{i}"),
            "links": [{"rel": "child", "href": format!("./c{}.json", i + 1)}],
        });
        deep.set_resource(
            &format!("/s/c{i}.json"),
            json(serde_json::to_vec(&body).unwrap()),
        );
    }
    let d = describe(&deep.url("/s/c0.json")).unwrap();
    assert!(d.datasets.is_empty());
    assert!(
        d.unsupported
            .iter()
            .any(|u| u.reason.contains("deeper than 4 levels")),
        "{:?}",
        d.unsupported
    );
    let read = deep.requests().len();
    assert_eq!(read, MAX_STATIC_DEPTH + 1, "never past the depth");
    // A child on another host is not followed.
    let foreign = FaultServer::start();
    foreign.set_resource(
        "/s/catalog.json",
        json(
            br#"{"type":"Catalog","stac_version":"1.0.0","id":"x","links":[{"rel":"child","href":"https://elsewhere.example/c.json"}]}"#
                .to_vec(),
        ),
    );
    let d = describe(&foreign.url("/s/catalog.json")).unwrap();
    assert!(
        d.unsupported
            .iter()
            .any(|u| u.reason.contains("elsewhere.example")),
        "{:?}",
        d.unsupported
    );
}

#[test]
fn stac_collection_without_band_semantics_is_unsupported() {
    let server = FaultServer::start();
    let base = serve_api(&server);
    let collection = describe(&base).unwrap().datasets[0]
        .service
        .clone()
        .unwrap()
        .stac
        .unwrap();
    // Strip eo:bands and raster:bands from the collection and its items: the
    // assets keep their names (red.tif), which are never read as semantics.
    let strip = |bytes: Vec<u8>| -> Vec<u8> {
        let mut v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        fn walk(v: &mut serde_json::Value) {
            match v {
                serde_json::Value::Object(o) => {
                    o.remove("eo:bands");
                    o.remove("raster:bands");
                    for x in o.values_mut() {
                        walk(x);
                    }
                }
                serde_json::Value::Array(a) => a.iter_mut().for_each(walk),
                _ => {}
            }
        }
        walk(&mut v);
        serde_json::to_vec(&v).unwrap()
    };
    server.set_resource(
        "/stac/api/collections/s2-fixture",
        json(strip(doc(&server, "stac/api/collection-s2.json"))),
    );
    server.set_resource(
        "/stac/api/collections/s2-fixture/items?limit=1",
        json(strip(doc(&server, "stac/api/search-page-1.json"))),
    );
    let d = describe(&format!("{base}/collections/s2-fixture")).unwrap();
    assert!(d.datasets.is_empty());
    assert_eq!(d.unsupported.len(), 1);
    assert_eq!(d.unsupported[0].reason, NO_BAND_SEMANTICS);
    // An item without band semantics is the selector's typed refusal.
    let item: Map<String, Value> =
        serde_json::from_slice(&strip(doc(&server, "stac/items/s2-32632.json"))).unwrap();
    assert!(matches!(
        AssetSelector::true_colour(&collection).select(&item),
        Err(AssetSelectionError::NoBandSemantics { .. })
    ));
}

#[test]
fn stac_recipe_disagreeing_with_metadata_is_unsupported() {
    let recipe =
        carto_catalog::imagery_recipe("earth-search.aws.element84.com", "landsat-c2-l2").unwrap();
    let band = |scale: f64, offset: f64, data_type: &str| BandRef {
        asset_key: "red".into(),
        band_index: 1,
        eo_name: Some("OLI_B4".into()),
        common_name: Some("red".into()),
        data_type: data_type.into(),
        nodata: Some(0.0),
        scale,
        offset,
    };
    assert_eq!(
        recipe_disagreement(recipe, "red", &band(0.0000275, -0.2, "uint16")),
        None
    );
    let why = recipe_disagreement(recipe, "red", &band(0.0001, -0.2, "uint16")).unwrap();
    assert!(
        why.contains("0.0000275") || why.contains("2.75e-5"),
        "{why}"
    );
    assert!(why.contains("0.0001"), "names both values: {why}");
    let why = recipe_disagreement(recipe, "red", &band(0.0000275, 0.0, "uint16")).unwrap();
    assert!(why.contains("-0.2") && why.contains("declares 0"), "{why}");
    let why = recipe_disagreement(recipe, "red", &band(0.0000275, -0.2, "int16")).unwrap();
    assert!(why.contains("uint16") && why.contains("int16"), "{why}");
    // Through describe: a recipe asset the collection does not declare.
    let s2 =
        carto_catalog::imagery_recipe("earth-search.aws.element84.com", "sentinel-2-l2a").unwrap();
    assert_eq!(s2.red, "red");
    assert_eq!(s2.verified_on, "2026-10-22");
}

#[test]
fn stac_search_pages_follow_get_next_links() {
    let server = FaultServer::start();
    let base = serve_api(&server);
    let d = describe(&base).unwrap();
    let endpoint = d.datasets[0].service.clone().unwrap();
    let before = server.requests().len();
    let search = stac_search(
        &endpoint,
        &area(),
        &SceneFilters::default(),
        &AcquisitionLimits::default(),
        &AtomicBool::new(false),
    )
    .unwrap();
    let ids: Vec<&str> = search
        .candidates
        .iter()
        .map(|c| c.item_id.as_str())
        .collect();
    assert_eq!(ids, ["s2-32632", "s2-32633", "cloudy", "partial"]);
    assert_eq!(search.matched, Some(4));
    assert_eq!(search.truncated, None);
    assert_eq!(search.requests, 2);
    assert_eq!(
        server.requests().len() - before,
        2,
        "two pages, nothing else"
    );
    assert_eq!(search.request.limit, 100);
    assert_eq!(search.request.collections, ["s2-fixture"]);
    // What the picker shows: date, cloud, coverage, CRS, thumbnail-less.
    let first = &search.candidates[0];
    assert_eq!(first.datetime.as_deref(), Some("2026-08-01T10:00:00Z"));
    assert_eq!(first.cloud_cover, Some(5.0));
    assert!(first.covers_area);
    assert_eq!(first.epsg, Some(32632));
    assert_eq!(first.problem, None);
    assert_eq!(
        first
            .assets
            .iter()
            .map(|a| a.role.as_str())
            .collect::<Vec<_>>(),
        ["red", "green", "blue"]
    );
    assert!(
        first.assets[0]
            .published_checksum
            .as_deref()
            .unwrap()
            .starts_with("1220")
    );
    assert!(first.assets[0].published_size.is_some());
    let partial = &search.candidates[3];
    assert!(
        !partial.covers_area,
        "the partial scene covers half the area"
    );
    // max_cloud drops the cloudy scene.
    let clear = stac_search(
        &endpoint,
        &area(),
        &SceneFilters {
            max_cloud: Some(10.0),
            ..SceneFilters::default()
        },
        &AcquisitionLimits::default(),
        &AtomicBool::new(false),
    )
    .unwrap();
    assert!(
        clear
            .candidates
            .iter()
            .all(|c| c.item_id != "cloudy" && c.item_id != "s2-32633")
    );
}

#[test]
fn stac_malformed_or_post_next_link_is_truncated() {
    let server = FaultServer::start();
    let base = serve_api(&server);
    let d = describe(&base).unwrap();
    let endpoint = d.datasets[0].service.clone().unwrap();
    server.set_resource(
        &search_route(&server, AREA, None),
        json(doc(&server, "stac/api/search-malformed-next.json")),
    );
    let before = server.requests().len();
    let search = stac_search(
        &endpoint,
        &area(),
        &SceneFilters::default(),
        &AcquisitionLimits::default(),
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(search.candidates.len(), 1);
    let why = search.truncated.as_deref().unwrap();
    // The first next link leads to another host: not followed.
    assert!(why.contains("elsewhere.example"), "{why}");
    assert_eq!(server.requests().len() - before, 1, "only the first page");
    // A POST next link (with a body) stops the traversal too.
    let page = String::from_utf8(doc(&server, "stac/api/search-malformed-next.json")).unwrap();
    let mut v: serde_json::Value = serde_json::from_str(&page).unwrap();
    let links: Vec<serde_json::Value> = v["links"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|l| l["method"] == "POST")
        .cloned()
        .collect();
    v["links"] = links.into();
    server.set_resource(
        &search_route(&server, AREA, None),
        json(serde_json::to_vec(&v).unwrap()),
    );
    let search = stac_search(
        &endpoint,
        &area(),
        &SceneFilters::default(),
        &AcquisitionLimits::default(),
        &AtomicBool::new(false),
    )
    .unwrap();
    let why = search.truncated.as_deref().unwrap();
    assert!(why.contains("POST"), "{why}");
}

#[test]
fn stac_datetime_is_validated_before_sending() {
    let server = FaultServer::start();
    let base = serve_api(&server);
    let d = describe(&base).unwrap();
    let endpoint = d.datasets[0].service.clone().unwrap();
    let before = server.requests().len();
    for bad in [
        "last summer",
        "2026-08-01",
        "../..",
        "2026-09-01T00:00:00Z/2026-08-01T00:00:00Z",
    ] {
        let error = stac_search(
            &endpoint,
            &area(),
            &SceneFilters {
                datetime: Some(bad.into()),
                ..SceneFilters::default()
            },
            &AcquisitionLimits::default(),
            &AtomicBool::new(false),
        )
        .unwrap_err();
        let (path, code, _) = problem(error);
        assert_eq!(
            (path.as_str(), code.as_str()),
            ("/datetime", "format"),
            "{bad}"
        );
    }
    let error = stac_search(
        &endpoint,
        &area(),
        &SceneFilters {
            max_cloud: Some(101.0),
            ..SceneFilters::default()
        },
        &AcquisitionLimits::default(),
        &AtomicBool::new(false),
    )
    .unwrap_err();
    assert_eq!(problem(error).0, "/max_cloud");
    assert_eq!(server.requests().len(), before, "nothing was sent");
    // A valid interval is sent, encoded.
    let datetime = "2026-07-01T00:00:00Z/..";
    server.set_resource(
        &search_route(&server, AREA, Some(datetime)),
        json(doc(&server, "stac/api/search-page-2.json")),
    );
    let search = stac_search(
        &endpoint,
        &area(),
        &SceneFilters {
            datetime: Some(datetime.into()),
            ..SceneFilters::default()
        },
        &AcquisitionLimits::default(),
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(search.request.datetime.as_deref(), Some(datetime));
    assert_eq!(search.candidates.len(), 2);
}

#[test]
fn stac_candidates_strip_signed_queries() {
    let server = FaultServer::start();
    let base = serve_api(&server);
    let d = describe(&base).unwrap();
    let collection = d.datasets[0].service.clone().unwrap().stac.unwrap();
    let item: Map<String, Value> =
        serde_json::from_slice(&doc(&server, "stac/items/signed.json")).unwrap();
    let candidate = scene_candidate(&item, &collection).unwrap();
    assert_eq!(candidate.problem, None);
    for asset in &candidate.assets {
        assert!(!asset.href.contains('?'), "{}", asset.href);
        assert!(!asset.href.contains("Signature"), "{}", asset.href);
    }
    let text = serde_json::to_string(&candidate).unwrap();
    assert!(!text.contains("X-Amz-Signature"), "{text}");
    // The live href, which the job fetches, keeps it (never recorded).
    let live = item_asset_href(&item, "red").unwrap();
    assert!(
        live.ends_with("?X-Amz-Signature=fixture&X-Amz-Expires=3600"),
        "{live}"
    );
    // A missing band is the typed refusal naming it.
    let missing: Map<String, Value> =
        serde_json::from_slice(&doc(&server, "stac/items/missing-band.json")).unwrap();
    match scene_candidate(&missing, &collection) {
        Err(AssetSelectionError::MissingBand { item_id, want }) => {
            assert_eq!((item_id.as_str(), want.as_str()), ("missing-band", "green"));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn stac_session_search_is_kept_and_pins_scenes_for_the_plan() {
    let server = FaultServer::start();
    let base = serve_api(&server);
    let mut s = crate::Session::new("STAC");
    s.set_crs("EPSG:4326").unwrap();
    s.set_view_extent(Bbox::new(AREA[0], AREA[1], AREA[2], AREA[3]))
        .unwrap();
    let d = s.catalog_describe_service(&base).unwrap();
    let id = d.datasets[0].id.clone();
    let revision = s.revision();
    let search = s
        .catalog_stac_search(carto_catalog::SceneSearchRequest {
            dataset_id: id.clone(),
            area: AreaKind::MapExtent,
            datetime: None,
            max_cloud: None,
            limit: None,
        })
        .unwrap();
    assert_eq!(search.dataset_id, id);
    assert_eq!(search.candidates.len(), 4);
    assert_eq!(s.revision(), revision, "a search commits nothing");
    let plan = s
        .catalog_plan(carto_catalog::PlanRequest {
            area_rule: Default::default(),
            dataset_id: id,
            area: AreaKind::MapExtent,
            clip: true,
            layer_name: None,
            credential: carto_catalog::CredentialRef::None,
            zoom: None,
            service_options: Some(carto_catalog::ServiceOptions {
                water: None,
                survey: None,
                overture: None,
                imagery: Some(carto_catalog::ImageryRequest {
                    scenes: vec!["s2-32632".into()],
                    ..Default::default()
                }),
            }),
            ogc_imagery: None,
        })
        .unwrap();
    let imagery = plan.service_options.unwrap().imagery.unwrap();
    let selection = imagery.selection.expect("pinned from the search");
    assert_eq!(selection.scenes[0].item_id, "s2-32632");
    assert_eq!(selection.scenes[0].epsg, Some(32632));
    assert!(selection.scenes[0].assets[0].published_checksum.is_some());
    // Not a STAC dataset: refused before any request.
    let before = server.requests().len();
    let error = s
        .catalog_stac_search(carto_catalog::SceneSearchRequest {
            dataset_id: "natural-earth.ne_110m_admin_0_countries".into(),
            area: AreaKind::MapExtent,
            datetime: None,
            max_cloud: None,
            limit: None,
        })
        .unwrap_err();
    assert_eq!(problem(error).1, "unsupported");
    assert_eq!(server.requests().len(), before);
}

/// A thumbnail is kept only from the API's host or the band host, the two
/// the dataset's network disclosure names; any other is dropped, never
/// contacted.
#[test]
fn stac_thumbnail_only_from_disclosed_hosts() {
    let api = "https://earth-search.aws.element84.com/v1";
    let bands = "sentinel-cogs.s3.us-west-2.amazonaws.com";
    assert!(thumbnail_host_disclosed(
        "https://earth-search.aws.element84.com/v1/thumb.png",
        api,
        bands
    ));
    assert!(thumbnail_host_disclosed(
        "https://sentinel-cogs.s3.us-west-2.amazonaws.com/a/preview.jpg",
        api,
        bands
    ));
    assert!(!thumbnail_host_disclosed(
        "https://landsatlook.usgs.gov/data/thumb.jpeg",
        api,
        bands
    ));
    assert!(!thumbnail_host_disclosed("not a url", api, ""));
    assert!(!thumbnail_host_disclosed(
        "https://elsewhere.example/t.png",
        api,
        ""
    ));
}

/// The bundled Earth Search Sentinel-2 L2A descriptor (#835).
const BUNDLED_SENTINEL_2: &str = "stac.sentinel-2-l2a-01fccd95";

/// #835 (CAT-01): with networking denied, a fresh session's catalog search
/// for "sentinel" returns the bundled Earth Search Sentinel-2 descriptor;
/// describe and plan read it too, and nothing reaches the network: a
/// request sent under the same denial (a scene search, here aimed at a
/// loopback server so it would be observed) is refused before it is sent.
#[test]
fn bundled_sentinel_2_is_found_offline_and_nothing_is_sent() {
    let mut s = crate::Session::new("Offline");
    s.set_crs("EPSG:4326").unwrap();
    s.set_view_extent(Bbox::new(-110.85, 43.70, -110.75, 43.80))
        .unwrap();
    let revision = s.revision();
    let _denied = carto_data::http::NetworkDenied::enter();
    let page = s
        .catalog_search(crate::CatalogSearchRequest {
            filters: Default::default(),
            cursor: None,
            text: "sentinel".into(),
            area: Some(AreaKind::MapExtent),
            limit: 20,
            offset: 0,
        })
        .unwrap();
    // Collection 1 leads while the original collection stays selectable.
    assert_eq!(
        page.hits
            .iter()
            .map(|hit| hit.dataset_id.as_str())
            .collect::<Vec<_>>(),
        [carto_catalog::SENTINEL_C1_DATASET, BUNDLED_SENTINEL_2]
    );
    for hit in &page.hits {
        assert_eq!(hit.licence_status, LicenceStatus::Known);
        assert_eq!(
            hit.licence_name.as_deref(),
            Some("Copernicus Sentinel data terms")
        );
        assert_eq!(
            hit.estimates.features.reason.as_deref(),
            Some(carto_catalog::UNTIL_SCENES_CHOSEN)
        );
    }
    let d = s.catalog_describe(BUNDLED_SENTINEL_2).unwrap();
    assert_eq!(d.service.as_ref().unwrap().kind, ServiceKind::Stac);
    let plan = s
        .catalog_plan(crate::PlanRequest {
            area_rule: Default::default(),
            dataset_id: BUNDLED_SENTINEL_2.into(),
            area: AreaKind::MapExtent,
            clip: true,
            layer_name: None,
            credential: crate::CredentialRef::None,
            zoom: None,
            service_options: None,
            ogc_imagery: None,
        })
        .unwrap();
    assert_eq!(plan.blockers, [crate::Blocker::ScenesNotChosen]);
    assert!(!plan.acquirable);
    assert_eq!(s.revision(), revision, "inspections commit nothing");
    // The denial is real: a scene search under it sends nothing.
    let server = FaultServer::start();
    let base = serve_api(&server);
    let mut endpoint = d.service.clone().unwrap();
    endpoint.service_url = base;
    let area = Area::freeze(
        AreaKind::MapExtent,
        GeographicBounds {
            west: AREA[0],
            south: AREA[1],
            east: AREA[2],
            north: AREA[3],
        },
        "EPSG:4326",
        Bbox::new(AREA[0], AREA[1], AREA[2], AREA[3]),
        1,
    )
    .unwrap();
    let error = stac_search(
        &endpoint,
        &area,
        &SceneFilters::default(),
        &AcquisitionLimits::default(),
        &AtomicBool::new(false),
    )
    .unwrap_err();
    assert!(
        error.to_string().contains(carto_data::http::NETWORK_DENIED),
        "{error}"
    );
    assert!(server.requests().is_empty(), "{:?}", server.requests());
}

/// #835: the bundled Sentinel-2 descriptor is a STAC dataset the session
/// can search scenes of (Find Scenes) without describing Earth Search
/// first, and a plan naming scenes is acquirable. Describing the same
/// collection later replaces the bundled descriptor (the same id) with
/// what the service says, rather than listing it twice.
#[test]
fn bundled_sentinel_2_searches_scenes_without_a_describe() {
    let mut s = {
        let mut s = crate::Session::new("Bundled");
        s.set_crs("EPSG:4326").unwrap();
        s.set_view_extent(Bbox::new(AREA[0], AREA[1], AREA[2], AREA[3]))
            .unwrap();
        s
    };
    let prepared = s
        .prepare_scene_search(carto_catalog::SceneSearchRequest {
            dataset_id: BUNDLED_SENTINEL_2.into(),
            area: AreaKind::MapExtent,
            datetime: None,
            max_cloud: None,
            limit: None,
        })
        .unwrap();
    assert_eq!(prepared.destination(), "earth-search.aws.element84.com");
    assert_eq!(prepared.endpoint.collection, "sentinel-2-l2a");
    let stac = prepared.endpoint.stac.as_ref().unwrap();
    assert_eq!(stac.red.asset_key, "red");
    assert_eq!(stac.mode, StacMode::Api);
    let mut request = crate::PlanRequest {
        area_rule: Default::default(),
        dataset_id: BUNDLED_SENTINEL_2.into(),
        area: AreaKind::MapExtent,
        clip: true,
        layer_name: None,
        credential: crate::CredentialRef::None,
        zoom: None,
        service_options: None,
        ogc_imagery: None,
    };
    assert!(!s.catalog_plan(request.clone()).unwrap().acquirable);
    request.service_options = Some(carto_catalog::ServiceOptions {
        water: None,
        survey: None,
        overture: None,
        imagery: Some(carto_catalog::ImageryRequest {
            scenes: vec!["S2B_32UNA_20260801_0_L2A".into()],
            ..carto_catalog::ImageryRequest::default()
        }),
    });
    let plan = s.catalog_plan(request).unwrap();
    assert!(plan.acquirable, "{:?}", plan.blockers);
    // Describing Earth Search's collection gives the same dataset id, so
    // the described descriptor replaces the bundled one, not beside it.
    let count = s.catalog().descriptors().count();
    let mut described = s.catalog_describe(BUNDLED_SENTINEL_2).unwrap();
    described.title = "Sentinel-2 Level-2A (described)".into();
    described
        .service
        .as_mut()
        .unwrap()
        .stac
        .as_mut()
        .unwrap()
        .scenes_required = false;
    s.catalog_add_service(carto_catalog::ServiceDescription {
        service_url: carto_catalog::EARTH_SEARCH_API.into(),
        kind: ServiceKind::Stac,
        version: "1.0.0".into(),
        title: Some("Earth Search by Element 84".into()),
        retrieved_on: "2026-10-25".into(),
        licence_text: None,
        output_formats: Vec::new(),
        datasets: vec![described],
        unsupported: Vec::new(),
    })
    .unwrap();
    assert_eq!(s.catalog().descriptors().count(), count);
    let now = s.catalog_describe(BUNDLED_SENTINEL_2).unwrap();
    assert_eq!(now.title, "Sentinel-2 Level-2A (described)");
    // The bundled Landsat stays beside it.
    assert!(s.catalog_describe("stac.landsat-c2-l2-4f81f7d4").is_ok());
}

#[test]
fn intake_stac_discloses_relative_licence_without_following_it() {
    let server = FaultServer::start();
    let base = serve_api(&server);
    let mut collection: Value =
        serde_json::from_slice(&doc(&server, "stac/api/collection-s2.json")).unwrap();
    collection["links"] = serde_json::json!([
        {"rel": "license", "href": "../terms/v1?signature=never-echo#private"},
        {"rel": "license", "href": "//other.example/never-echo"}
    ]);
    server.set_resource(
        "/stac/api/collections/s2-fixture",
        json(serde_json::to_vec(&collection).unwrap()),
    );
    let report = crate::inspect_service(
        &base,
        Some("s2-fixture"),
        &crate::AcquisitionLimits::default(),
        &AtomicBool::new(false),
    )
    .unwrap();
    let note = report.description.datasets[0]
        .licence
        .note
        .as_deref()
        .unwrap();
    assert!(note.contains("licence link: ../terms/v1"), "{note}");
    let evidence = serde_json::to_string(&report).unwrap();
    assert!(!evidence.contains("never-echo") && !evidence.contains("#private"));
    assert!(server.requests().iter().all(|r| !r.route.contains("terms")));
}

#[test]
fn intake_static_stac_lists_late_collections_without_following_web_or_token_links() {
    let server = FaultServer::start();
    let base = serve_static(&server);
    let mut links = Vec::new();
    for n in 1..=40 {
        links.push(serde_json::json!({"rel":"child","href":format!("./district-{n}.json")}));
        let record =
            serde_json::json!({"type":"Collection","id":format!("district-{n}"),"links":[]});
        server.set_resource(
            &format!("/stac/static/district-{n}.json"),
            json(serde_json::to_vec(&record).unwrap()),
        );
    }
    for link in [
        "../outside.json",
        "./login",
        "./offer.json?token=never-echo",
    ] {
        links.push(serde_json::json!({"rel":"child","href":link}));
    }
    let mut landing: Value =
        serde_json::from_slice(&doc(&server, "stac/static/catalog.json")).unwrap();
    landing["links"] = Value::Array(links);
    server.set_resource(
        "/stac/static/catalog.json",
        json(serde_json::to_vec(&landing).unwrap()),
    );
    let report = crate::inspect_service(
        &base,
        None,
        &crate::AcquisitionLimits::default(),
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(report.uninspected.len(), 40);
    assert_eq!(report.uninspected[30].name, "district-31");
    assert!(!report.incomplete.is_empty());
    assert_eq!(server.requests().len(), 41);
    assert!(
        !serde_json::to_string(&report)
            .unwrap()
            .contains("never-echo")
    );
}
