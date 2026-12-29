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
            imagery: None,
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
    let sites = s
        .run_acquisition(p, Default::default(), Default::default())
        .unwrap();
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
    let read = s
        .run_acquisition(plan, Default::default(), Default::default())
        .unwrap();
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
        let result = s
            .run_acquisition(p, Default::default(), Default::default())
            .unwrap();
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
    let rows=s.db.as_ref().unwrap().query_json(&format!("SELECT observation_id, station_id, value, unit_of_measure, utc_offset, time_zone, approval_status FROM {} ORDER BY observation_id",carto_data::quote_ident(table))).unwrap();
    let parsed: Vec<serde_json::Value> = rows
        .iter()
        .map(|row| serde_json::from_str(row).unwrap())
        .collect();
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
    let error = s
        .run_acquisition(plan, Default::default(), Default::default())
        .unwrap_err();
    assert!(!error.to_string().contains("private-value"));
    assert_eq!(server.requests().len(), 1);
    assert!(s.list_layers().is_empty());
}
