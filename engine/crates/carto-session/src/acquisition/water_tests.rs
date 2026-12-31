use super::*;
use crate::{AreaKind, PlanRequest};
use carto_catalog::{ServiceOptions, water::*};
use carto_testkit::catalog::server::{FaultServer, Resource};

fn setup(server: &FaultServer) -> Session {
    carto_testkit::catalog::fixtures::serve_water(server);
    let mut s = Session::new("Watershed");
    s.set_crs("EPSG:4326").unwrap();
    s.set_catalog_water_base_url(Some(&server.base_url()))
        .unwrap();
    s
}
fn add(s: &mut Session, plan: AcquisitionPlan) -> Result<AcquisitionOutcome, SessionError> {
    s.run_acquisition(plan, Default::default(), Default::default())?
        .into_new()
}

fn request(id: &str) -> PlanRequest {
    PlanRequest {
        dataset_id: id.into(),
        area: AreaKind::TypedBounds {
            bounds: carto_catalog::GeographicBounds {
                west: -105.18,
                south: 40.05,
                east: -105.17,
                north: 40.06,
            },
        },
        clip: true,
        area_rule: Default::default(),
        layer_name: None,
        credential: Default::default(),
        zoom: None,
        service_options: (id == READINGS).then(|| ServiceOptions {
            water: Some(WaterSelection {
                station_ids: vec!["USGS-00000001".into(), "USGS-00000002".into()],
                parameter_code: "00060".into(),
                start: "2024-05-01".into(),
                end: "2024-05-03".into(),
            }),
            ..Default::default()
        }),
        ogc_imagery: None,
    }
}

#[test]
fn water_stations_measurements_and_context_survive_an_offline_reopen() {
    let server = FaultServer::start();
    let mut s = setup(&server);
    let goal = carto_catalog::ProposalRequest {
        text: "Show streamflow in this watershed last month".into(),
        filters: Default::default(),
        area: request(READINGS).area,
        dataset_ids: vec![],
    };
    let first = s.catalog_propose(goal.clone()).unwrap();
    assert_eq!(first.candidates.len(), 1);
    assert!(!first.candidates[0].acquirable);
    assert!(
        first.candidates[0]
            .service_use
            .as_ref()
            .unwrap()
            .contains("unknown until Add")
    );
    let mut wrong = goal.clone();
    wrong.dataset_ids.push(LEGACY.into());
    assert!(s.catalog_propose(wrong).is_err());
    let blocked = s.catalog_plan(request(READINGS)).unwrap();
    assert!(
        !blocked.acquirable
            && s.run_acquisition(blocked, Default::default(), Default::default())
                .is_err()
    );
    let p = s.catalog_plan(request(STATIONS)).unwrap();
    assert_eq!(
        p.water.as_ref().unwrap().collections[20],
        "coordinate-accuracy-codes"
    );
    assert!(server.requests().is_empty());
    let sites = add(&mut s, p).unwrap();
    assert_eq!(sites.snapshot.delivered_count, Some(2));
    let calls = server.requests().len();
    let proposal = s.catalog_propose(goal).unwrap();
    let candidate = &proposal.candidates[0];
    let selection = candidate
        .plan_request
        .service_options
        .as_ref()
        .unwrap()
        .water
        .as_ref()
        .unwrap();
    assert!(candidate.acquirable);
    assert_eq!(selection.station_ids, ["USGS-00000001", "USGS-00000002"]);
    assert_eq!(selection.parameter_code, "00060");
    assert_eq!(
        selection.start,
        last_month(&crate::acquisition::utc_today()).unwrap().0
    );
    let note = candidate.service_use.as_ref().unwrap();
    assert!(note.contains("ft³/s") && note.contains("m³/s") && note.contains(&selection.end));
    assert_eq!(server.requests().len(), calls);
    let plan = s.catalog_plan(request(READINGS)).unwrap();
    assert_eq!(plan.water.as_ref().unwrap().station_ids.len(), 2);
    assert!(plan.acquirable, "{:?}", plan.blockers);
    let mut tampered = plan.clone();
    tampered.requested_detail = Some("An unreviewed measurement".into());
    assert!(add(&mut s, tampered).is_err());
    assert_eq!(server.requests().len(), calls);
    let read = add(&mut s, plan).unwrap();
    assert_eq!(read.snapshot.delivered_count, Some(3));
    assert!(
        read.snapshot
            .delivered_detail
            .as_ref()
            .unwrap()
            .contains("1 provisional")
    );
    assert!(
        read.snapshot
            .resolved_assets
            .iter()
            .all(|a| !a.location.contains('?'))
    );
    for id in [WBD, FLOWLINES, WETLANDS, IMAGERY] {
        let p = s.catalog_plan(request(id)).unwrap();
        assert_eq!(p.area_rule, carto_catalog::AreaRule::Clip);
        let result = add(&mut s, p).unwrap();
        assert_eq!(result.snapshot.delivered_count, Some(1));
        let b = result.snapshot.delivered_area.unwrap();
        assert!(b.west >= -105.180001 && b.east <= -105.169999);
        if id == IMAGERY {
            assert!(result.snapshot.delivered_detail.unwrap().contains("2023"));
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("water.bcarto");
    s.save_package(&package).unwrap();
    let calls = server.requests().len();
    drop(s);
    let s = Session::open_package(&package).unwrap();
    let (table, _, _) = s.layer_table(&read.layer.id).unwrap();
    let mut selection = request(READINGS).service_options.unwrap().water.unwrap();
    let summary = s.discharge_summary(table, &selection).unwrap();
    assert!(summary.contains("3 rows including 1 explicit gaps and 1 provisional"));
    selection.station_ids.pop();
    assert!(s.discharge_summary(table, &selection).is_none());
    selection.station_ids.push("USGS-00000003".into());
    assert!(s.discharge_summary(table, &selection).is_none());
    let sql = format!(
        "SELECT observation_id, station_id, value, unit_of_measure, utc_offset,
            time_zone, approval_status, instant_us, parameter_code, huc12
         FROM {} ORDER BY observation_id",
        carto_data::quote_ident(table)
    );
    let rows = s.db.as_ref().unwrap().query_json(&sql).unwrap();
    let parsed: Vec<serde_json::Value> = rows
        .iter()
        .map(|row| serde_json::from_str(row).unwrap())
        .collect();
    assert_eq!(parsed.len(), 3);
    assert_eq!(parsed[0]["huc12"], "010203040506");
    assert_eq!(parsed[0]["parameter_code"], "00060");
    assert_eq!(parsed[0]["observation_id"], "observation-0");
    assert_eq!(parsed[0]["instant_us"], parsed[1]["instant_us"]);
    assert_ne!(parsed[0]["instant_us"], parsed[2]["instant_us"]);
    assert_eq!(parsed[0]["unit_of_measure"], "ft^3/s");
    assert_eq!(parsed[1]["unit_of_measure"], "m^3/s");
    assert_eq!(parsed[0]["approval_status"], "Provisional");
    assert_ne!(parsed[0]["station_id"], parsed[1]["station_id"]);
    assert_ne!(parsed[0]["utc_offset"], parsed[1]["utc_offset"]);
    assert_ne!(parsed[0]["time_zone"], parsed[1]["time_zone"]);
    assert_eq!(parsed[1]["value"].as_f64(), Some(0.));
    assert!(parsed[2]["value"].is_null());
    assert_eq!(server.requests().len(), calls);
}

#[test]
fn water_foreign_next_refuses_without_contact_or_disclosure() {
    let server = FaultServer::start();
    let mut s = setup(&server);
    let doc = carto_testkit::catalog::fixtures::water_pages();
    let (path, first) = doc
        .as_object()
        .unwrap()
        .iter()
        .find(|(k, _)| k.contains("monitoring-locations") && !k.contains("cursor"))
        .unwrap();
    let mut page = first.clone();
    page["links"][0]["href"] = serde_json::json!("https://example.invalid/items?key=private-value");
    server.set_resource(
        path,
        Resource::new(
            serde_json::to_vec(&page).unwrap(),
            "\"bad\"",
            "application/geo+json",
        ),
    );
    let plan = s.catalog_plan(request(STATIONS)).unwrap();
    let error = add(&mut s, plan).unwrap_err();
    assert!(!error.to_string().contains("private-value"));
    assert_eq!(server.requests().len(), 1);
    assert!(s.list_layers().is_empty());
}

fn change_page(server: &FaultServer, pattern: &str, change: impl FnOnce(&mut serde_json::Value)) {
    let doc = carto_testkit::catalog::fixtures::water_pages();
    let (path, first) = doc
        .as_object()
        .unwrap()
        .iter()
        .find(|(k, _)| k.contains(pattern) && !k.contains("cursor"))
        .unwrap();
    let mut page = first.clone();
    change(&mut page);
    server.set_resource(
        path,
        Resource::new(
            serde_json::to_vec(&page).unwrap(),
            "\"changed\"",
            "application/geo+json",
        ),
    );
}

#[test]
fn water_counts_distinct_station_ids_across_overlapping_pages() {
    let server = FaultServer::start();
    let mut s = setup(&server);
    // The first page has A, the second A and B at the same coordinates.
    change_page(&server, "monitoring-locations", |page| {
        page["numberMatched"] = serde_json::json!(3);
    });
    let plan = s.catalog_plan(request(STATIONS)).unwrap();
    let before = s.project_json().unwrap();
    let error = add(&mut s, plan).unwrap_err().to_string();
    assert!(error.contains("2 distinct records"), "{error}");
    assert_eq!(server.requests().len(), 2);
    assert_eq!(s.project_json().unwrap(), before);

    change_page(&server, "monitoring-locations", |page| {
        page["numberMatched"] = serde_json::json!(2);
    });
    let plan = s.catalog_plan(request(STATIONS)).unwrap();
    assert_eq!(add(&mut s, plan).unwrap().snapshot.delivered_count, Some(2));
}

#[test]
fn water_repeated_observation_cannot_hide_a_missing_measurement() {
    let server = FaultServer::start();
    let mut s = setup(&server);
    let sites = s.catalog_plan(request(STATIONS)).unwrap();
    add(&mut s, sites).unwrap();
    let before = s.project_json().unwrap();
    let overlap = |total: u64| {
        change_page(&server, "/continuous/", |page| {
            let repeated = page["features"][1].clone();
            page["features"].as_array_mut().unwrap().push(repeated);
            page["numberReturned"] = serde_json::json!(3);
            page["numberMatched"] = serde_json::json!(total);
        });
    };
    overlap(4);
    let plan = s.catalog_plan(request(READINGS)).unwrap();
    let error = add(&mut s, plan).unwrap_err().to_string();
    assert!(error.contains("3 distinct records"), "{error}");
    assert_eq!(server.requests().len(), 6);
    assert_eq!(s.project_json().unwrap(), before);

    overlap(3);
    let plan = s.catalog_plan(request(READINGS)).unwrap();
    assert_eq!(add(&mut s, plan).unwrap().snapshot.delivered_count, Some(3));
}

#[test]
fn water_context_refuses_conflicting_page_metadata() {
    let server = FaultServer::start();
    let mut s = setup(&server);
    change_page(&server, "wbd/MapServer", |page| {
        page["exceededTransferLimit"] = serde_json::json!(false);
        page["properties"] = serde_json::json!({"exceededTransferLimit":true});
    });
    let plan = s.catalog_plan(request(WBD)).unwrap();
    assert!(add(&mut s, plan).is_err());
    change_page(&server, "wbd/MapServer", |page| {
        page["numberReturned"] = serde_json::json!(2);
    });
    let plan = s.catalog_plan(request(WBD)).unwrap();
    assert!(add(&mut s, plan).is_err());
    assert_eq!(server.requests().len(), 2);
    assert!(s.list_layers().is_empty());
}

#[test]
fn water_absent_station_reading_preserves_source_identity_and_window() {
    let server = FaultServer::start();
    let mut s = setup(&server);
    let first = s.catalog_plan(request(STATIONS)).unwrap();
    add(&mut s, first).unwrap();
    change_page(&server, "/continuous/", |page| {
        // A source observation ID can look like an old synthetic gap marker.
        page["features"][0]["id"] = serde_json::json!("gap-USGS-00000002");
        page["features"].as_array_mut().unwrap().truncate(1);
        page["numberReturned"] = serde_json::json!(1);
        page["numberMatched"] = serde_json::json!(1);
        page["links"] = serde_json::json!([]);
    });
    let plan = s.catalog_plan(request(READINGS)).unwrap();
    let read = add(&mut s, plan).unwrap();
    assert_eq!(read.snapshot.delivered_count, Some(2));
    assert!(read.duplicate_ids.is_empty());
    let (table, _, _) = s.layer_table(&read.layer.id).unwrap();
    let sql = format!(
        "SELECT water_id, observation_id, value, station_id, instant_us, window_start, window_end FROM {} ORDER BY station_id",
        carto_data::quote_ident(table)
    );
    let rows: Vec<serde_json::Value> =
        s.db.as_ref()
            .unwrap()
            .query_json(&sql)
            .unwrap()
            .iter()
            .map(|r| serde_json::from_str(r).unwrap())
            .collect();
    assert_eq!(rows[0]["observation_id"], "gap-USGS-00000002");
    assert_eq!(rows[0]["value"], 15.5);
    assert_eq!(rows[1]["water_id"], "gap:USGS-00000002");
    assert!(rows[1]["value"].is_null());
    assert!(rows[1]["observation_id"].is_null());
    assert!(rows[1]["instant_us"].is_null());
    assert_eq!(rows[1]["window_start"], "2024-05-01");
    assert_eq!(rows[1]["window_end"], "2024-05-03");
}

#[test]
fn water_conflicting_station_and_retired_project_cannot_silently_replace_data() {
    let server = FaultServer::start();
    let mut s = setup(&server);
    change_page(&server, "monitoring-locations", |page| {
        page["features"][0]["properties"]["monitoring_location_name"] =
            serde_json::json!("Inconsistent station");
    });
    let plan = s.catalog_plan(request(STATIONS)).unwrap();
    assert!(add(&mut s, plan).is_err());
    assert_eq!(server.requests().len(), 2);
    change_page(&server, "3DHP_all", |page| {
        page["features"][0]["properties"]["workunitid"] = serde_json::json!("NHD");
    });
    let plan = s.catalog_plan(request(FLOWLINES)).unwrap();
    assert!(add(&mut s, plan).is_err());
    assert_eq!(server.requests().len(), 3);
    assert!(s.list_layers().is_empty());
}

#[test]
fn water_refresh_rechecks_stations_and_never_replays_unconfirmed_measurements() {
    let server = FaultServer::start();
    let mut s = setup(&server);
    for id in [STATIONS, READINGS, WBD, IMAGERY] {
        let plan = s.catalog_plan(request(id)).unwrap();
        let layer = add(&mut s, plan).unwrap().layer;
        let calls = server.requests().len();
        let before = s.project_json().unwrap();
        let result = s.run_refresh_preview(&layer.id, Default::default(), Default::default());
        if matches!(id, READINGS | IMAGERY) {
            assert!(result.is_err());
            assert_eq!(server.requests().len(), calls);
        } else {
            result.unwrap();
            assert!(server.requests().len() > calls);
            assert!(s.discard_staged_refresh(None));
        }
        assert_eq!(s.project_json().unwrap(), before);
    }
}
