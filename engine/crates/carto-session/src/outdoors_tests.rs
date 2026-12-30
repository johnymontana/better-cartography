use super::*;
use crate::art::attribution_tests::{session, spec};
use crate::{
    AcquisitionOptions, AreaKind, Bbox, JobRequest, PageExportFormat, PageExportOptions,
    PublicationReview, ServiceLicence,
};
use carto_catalog::{CredentialRef, PlanRequest, SourceSnapshot, UseDecision};
use carto_data::http::HttpResponse;
use carto_testkit::catalog::server::{FaultServer, Resource};
use serde_json::{Value, json};

fn fixture(source: OutdoorSource) -> Value {
    serde_json::from_str(match source {
        Usfs => include_str!("../../../../testdata/catalog-outdoors/usfs.json"),
        Blm => include_str!("../../../../testdata/catalog-outdoors/blm.json"),
        PadUs => include_str!("../../../../testdata/catalog-outdoors/pad_us.json"),
    })
    .unwrap()
}

fn review(source: &Source, status: u16, display: bool) -> OutdoorInspection {
    review_with(source, status, display, |_, _| {})
}

fn review_with(
    source: &Source,
    status: u16,
    display: bool,
    mut edit: impl FnMut(&str, &mut Value),
) -> OutdoorInspection {
    let fixture = fixture(source.source);
    let mut layer = fixture["metadata"].clone();
    if display {
        layer["capabilities"] = json!("Map");
    }
    let object = &layer["fields"][0]["name"];
    let n = fixture["page"]["features"].as_array().unwrap().len();
    let synthetic = Source {
        owner_digest: "b3cc0475bb78a5026098858e9889acf666d31062d513d303314eca31d36e72f2",
        ..*source
    };
    inspect_with(&synthetic, &mut |url, _| {
        let portal = url.starts_with("https://www.arcgis.com/");
        let mut data = if portal {
            json!({
                "id":source.item, "url":source.endpoint, "modified":fixture["modified"],
                "owner":"synthetic","access":"public","type":"Feature Service"
            })
        } else if url.ends_with("/0?f=json") {
            layer.clone()
        } else if url.ends_with("returnCountOnly=true") {
            json!({"count":n})
        } else if url.ends_with("returnIdsOnly=true") {
            json!({"objectIdFieldName":object,"objectIds":[]})
        } else {
            assert!(url.contains("where=1%3D0"));
            json!({"type":"FeatureCollection","features":[]})
        };
        edit(url, &mut data);
        Ok(HttpResponse {
            status: if portal { 200 } else { status },
            bytes: serde_json::to_vec(&data).unwrap(),
            headers: Default::default(),
            header_bytes: 0,
            request_bytes: 0,
        })
    })
    .unwrap()
}

fn install(s: &mut Session, source: &Source, server: &FaultServer) -> String {
    let mut review = review(source, 200, false);
    assert_eq!(
        review.listing.status,
        OutdoorStatus::QueryVerified,
        "{}",
        review.listing.message
    );
    assert_eq!(review.listing.item_date, source.item_date);
    // Route the already verified descriptor to loopback for the transfer.
    let fixture = fixture(source.source);
    let d = review.description.as_mut().unwrap();
    let root = format!("/trails/{}/0", review.listing.server);
    let base = server.url(&root);
    d.service_url = base.clone();
    let dataset = &mut d.datasets[0];
    dataset.source_location = base.clone();
    dataset.network.destination_host = authority_of(&base);
    let ep = dataset.service.as_mut().unwrap();
    ep.service_url = base.clone();
    ep.capabilities.location = base.clone();
    let layer = ep.arcgis.as_ref().unwrap();
    let page = &fixture["page"];
    let ids = page["features"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["id"].as_i64().unwrap())
        .collect::<Vec<_>>();
    let area = "&geometry=10,50,10.1,50.08&geometryType=esriGeometryEnvelope&inSR=4326&spatialRel=esriSpatialRelIntersects";
    let serve = |path: String, value: &Value| {
        server.set_resource(
            &path,
            Resource::new(
                serde_json::to_vec(value).unwrap(),
                "\"outdoor\"",
                "application/json",
            ),
        )
    };
    serve(arcgis::metadata(&root), &fixture["metadata"]);
    serve(arcgis::count_url(&root, area), &json!({"count":ids.len()}));
    serve(
        arcgis::ids_url(&root, area),
        &json!({"objectIdFieldName":layer.object_id,"objectIds":ids}),
    );
    serve(
        arcgis::feature_url(
            &root,
            source.fields,
            &ids.iter().map(i64::to_string).collect::<Vec<_>>().join(","),
        ),
        page,
    );
    let id = dataset.id.clone();
    let release_id = dataset.release.id.clone();
    s.catalog_record_outdoor(review).unwrap();
    s.set_service_licence(
        &id,
        ServiceLicence {
            name: "Synthetic public fixture".into(),
            attribution: "Test".into(),
            url: None,
            note: None,
            permits_storage: false,
            publication: Some(PublicationReview {
                release_id,
                printing: Some(true),
                embedding: Some(false),
                redistribution: Some(false),
            }),
        },
    )
    .unwrap();
    id
}

#[test]
fn outdoor_refuses_stale_portal_dates_and_restricted_display_before_queries() {
    let source = &SOURCES[0];
    for modified in [1_660_000_000_000u64, 4_102_444_799_000] {
        let result = review_with(source, 200, false, |url, item| {
            assert!(url.starts_with("https://www.arcgis.com/"));
            item["modified"] = json!(modified);
        });
        assert_eq!(result.listing.status, OutdoorStatus::Unavailable);
        assert!(result.description.is_none());
    }
    let result = review_with(source, 200, true, |url, layer| {
        if !url.starts_with("https://www.arcgis.com/") {
            assert!(url.ends_with("/MapServer/0?f=json"));
            layer["access"] = json!("private");
        }
    });
    assert_eq!(result.listing.status, OutdoorStatus::Unavailable);
    assert!(result.listing.message.contains("restricted access"));
    assert!(result.description.is_none());
}

#[test]
fn outdoor_status_retries_503_and_keeps_map_images_out_of_feature_plans() {
    let mut s = Session::new("Hiking");
    let initial = s.catalog_outdoors();
    let source = &SOURCES[0];
    for (status, display, expected) in [
        (503, false, OutdoorStatus::Unavailable),
        (200, true, OutdoorStatus::DisplayOnly),
        (200, false, OutdoorStatus::QueryVerified),
    ] {
        let r = review(source, status, display);
        assert_eq!(r.listing.status, expected);
        assert_eq!(
            r.description.is_some(),
            expected == OutdoorStatus::QueryVerified
        );
        s.catalog_record_outdoor(r).unwrap();
        let rows = s.catalog_outdoors().listings;
        assert_eq!(rows[0].item_id, source.item);
        assert_eq!(rows[1..], initial.listings[1..]);
    }
    let id = s.catalog_outdoors().listings[0].dataset_id.clone().unwrap();
    assert!(s.catalog_describe(&id).is_ok());
    s.catalog_record_outdoor(review(source, 503, false))
        .unwrap();
    assert!(
        s.catalog_describe(&id).is_err(),
        "the failed inspection must retire stale Add plans"
    );
    assert_eq!(
        s.catalog_outdoors().listings[0].status,
        OutdoorStatus::Unavailable
    );
    let mut calls = 0;
    let r = inspect_with(source, &mut |_, _| {
        calls += 1;
        Ok(HttpResponse {
            status: 200,
            bytes: br#"{"modified":1661465423000,"url":"https://secret.invalid"}"#.to_vec(),
            headers: Default::default(),
            request_bytes: 0,
            header_bytes: 0,
        })
    })
    .unwrap();
    assert_eq!(calls, 1);
    assert_eq!(r.listing.status, OutdoorStatus::Unavailable);
    assert!(!r.listing.message.contains("secret"));
}

fn stamp(snapshot: &mut SourceSnapshot, day: &str) {
    snapshot.retrieved_on = day.into();
    snapshot.release.date = Some(day.into());
    snapshot.release.verified_on = Some(day.into());
    snapshot.licence.checked_on = Some(day.into());
    snapshot.licence.note = Some(format!("entered by the user on {day}"));
}

fn check_review_identity(s: &Session, saved: &SourceSnapshot) {
    let rights = |copy: &SourceSnapshot| copy.edition_rights(s.catalog()).printing;
    assert_eq!(rights(saved), UseDecision::Conditional);

    let mut changed = saved.clone();
    changed.licence.publication.as_mut().unwrap().printing = Some(false);
    assert_eq!(rights(&changed), UseDecision::Unknown);
    let mut changed = saved.clone();
    changed.dataset_id.push_str("-another-layer");
    assert_eq!(rights(&changed), UseDecision::Unknown);
    let mut changed = saved.clone();
    changed.release.id.push_str("-another-edition");
    assert_eq!(rights(&changed), UseDecision::Unknown);
    let mut changed = saved.clone();
    changed.resolved_assets[0].location = "https://other.invalid/MapServer/0".into();
    assert_eq!(rights(&changed), UseDecision::Unknown);
    let mut changed = saved.clone();
    changed.attribution = None;
    assert_eq!(rights(&changed), UseDecision::Unknown);
    let mut changed = saved.clone();
    changed.resolved_assets[0].sha256 = None;
    assert_eq!(rights(&changed), UseDecision::Unknown);
    let mut changed = saved.clone();
    changed.licence.attribution = Some("Replacement credit".into());
    assert_eq!(rights(&changed), UseDecision::Unknown);
    let mut changed = saved.clone();
    if let Some(key) = changed.feature_key.as_mut() {
        key.scope.push_str("-different-fields");
        assert_eq!(rights(&changed), UseDecision::Unknown);
    }
    let mut changed = saved.clone();
    stamp(&mut changed, "2999-12-31");
    assert_eq!(
        rights(&changed),
        UseDecision::Unknown,
        "a prior review cannot authorize a later snapshot"
    );
}

#[test]
fn outdoor_retrieval_preserves_access_and_overlap() {
    for source in SOURCES {
        let (mut s, dir, page, _) = session();
        let local = dir.path().join("initial.geojson");
        std::fs::write(&local,br#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"n":1},"geometry":{"type":"Point","coordinates":[10.02,50.01]}}]}"#).unwrap();
        s.import_vector(&local, None).unwrap();
        s.set_view_extent(Bbox::new(10., 50., 10.1, 50.08)).unwrap();
        let server = FaultServer::start();
        let id = install(&mut s, source, &server);
        let plan = s
            .catalog_plan(PlanRequest {
                dataset_id: id,
                area: AreaKind::MapExtent,
                area_rule: Default::default(),
                clip: true,
                layer_name: None,
                credential: CredentialRef::None,
                zoom: None,
                service_options: None,
                ogc_imagery: None,
            })
            .unwrap();
        assert!(server.requests().is_empty());
        let result = s
            .run_acquisition(plan, JobRequest::default(), AcquisitionOptions::default())
            .unwrap()
            .into_new()
            .unwrap();
        // A same-day review must bind the saved metadata and credit too.
        check_review_identity(&s, &result.snapshot);
        // Simulate a project saved the previous day. Neither the metadata
        // digest, the item edition nor the user's terms changed overnight.
        let now = carto_catalog::rfc3339_seconds(&format!("{}T00:00:00Z", utc_today())).unwrap();
        let mut previous = result.snapshot.clone();
        stamp(&mut previous, &civil_date((now as i64 / 86_400) - 1));
        let layer = s
            .project
            .layer_mut(result.layer.id.parse().unwrap())
            .unwrap();
        layer.source = Some(carto_core::LayerSource::Catalog {
            snapshot: serde_json::to_value(previous).unwrap(),
        });
        let mut credit = spec();
        credit.font = carto_core::art::FontSpec::new("Helvetica", 5.0);
        s.add_attribution(&page, credit).unwrap();
        let package = dir.path().join("Hiking.bcarto");
        s.save_package(&package).unwrap();
        drop(s);
        let _offline = carto_data::http::NetworkDenied::enter();
        let mut opened = Session::open_package(&package).unwrap();
        let source_record = opened.layer_source(&result.layer.id).unwrap().unwrap();
        if source.source == PadUs {
            assert!(
                source_record
                    .snapshot
                    .delivered_detail
                    .as_deref()
                    .is_some_and(
                        |s| s.contains("19127350 m²") && s.contains("overlaps counted once")
                    )
            );
        }
        let text = source_record.attribution_text.unwrap();
        assert!(text.contains(source.item) && text.contains(source.disclaimer));
        let layer = opened
            .project()
            .layer(result.layer.id.parse().unwrap())
            .unwrap();
        let table = match &layer.kind {
            carto_core::LayerKind::Vector {
                source: carto_core::VectorSource::Table { table, .. },
                ..
            } => table,
            _ => panic!("expected a local snapshot"),
        };
        let sql = match source.source {
            Usfs => {
                "trail_cn='000123' AND hiker_pedestrian_restricted='Winter closure' AND terra_motorized='N'"
            }
            Blm => "ADMIN_AGENCY_CODE='BLM' AND SMA_ID=3",
            PadUs => {
                "count(*)=2 AND count(DISTINCT Des_Tp)=2 AND count(Pub_Access)=1 AND count(DISTINCT Source_PAID)=2 AND abs(ST_Area(ST_Union_Agg(geom))-0.0024)<1e-9 AND ST_Area(ST_Union_Agg(geom))<sum(ST_Area(geom))"
            }
        };
        let rows = opened
            .database()
            .unwrap()
            .query_json(&format!("SELECT ({sql}) AS valid FROM \"{table}\""))
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert!(rows[0].contains("true"));
        let config = PageExportOptions {
            format: PageExportFormat::Svg,
            ..Default::default()
        };
        let output = dir.path().join("hiking.svg");
        assert!(
            opened.prepare_page_export(&page, &config).is_err(),
            "rights are checked again on reopen"
        );
        install(&mut opened, source, &server);
        check_review_identity(&opened, &source_record.snapshot);
        opened
            .export_page(&page, &output, &config, JobRequest::default(), &mut |_| {
                true
            })
            .unwrap();
        let svg = std::fs::read_to_string(&output).unwrap();
        assert!(svg.contains(source.disclaimer));
    }
}
