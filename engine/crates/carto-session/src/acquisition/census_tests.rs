//! Test both national 2025 archives against their real digests. These tests
//! run after testdata/fetch.sh --census and make no public network requests.
use super::*;
use crate::{AreaKind, PlanRequest};
use carto_testkit::catalog::server::{FaultServer, Resource};
use std::sync::{Arc, OnceLock};

const COUNTY: &str = "census.county-2025-20m";
const STATE: &str = "census.state-2025-20m";
const USA: [f64; 4] = [-180., 10., 180., 75.];
const AL: [f64; 4] = [-86.7, 32.47, -86.65, 32.51];

fn fixture(server: &FaultServer, id: &str, corrupt: bool) -> Option<()> {
    let stem = carto_catalog::census::archive(id).unwrap().stem();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(format!("../../../testdata/downloads/census/{stem}.zip"));
    if !path.exists() {
        eprintln!("skipping {id}, run testdata/fetch.sh --census");
        return None;
    }
    let mut bytes = std::fs::read(path).unwrap();
    if corrupt {
        bytes[1500] ^= 1;
    }
    server.set_resource(
        &format!("/{stem}.zip"),
        Resource::new(bytes, "\"census-2025\"", "application/zip"),
    );
    Some(())
}
fn setup(server: &FaultServer) -> Session {
    let mut s = Session::new("Census");
    s.set_crs("EPSG:4326").unwrap();
    s.set_catalog_census_base_url(Some(&server.base_url()))
        .unwrap();
    s
}
fn plan(s: &Session, id: &str, [west, south, east, north]: [f64; 4], cut: bool) -> AcquisitionPlan {
    s.catalog_plan(PlanRequest {
        area_rule: if cut {
            carto_catalog::AreaRule::Clip
        } else {
            Default::default()
        },
        area: AreaKind::TypedBounds {
            bounds: GeographicBounds {
                west,
                south,
                east,
                north,
            },
        },
        clip: true,
        dataset_id: id.into(),
        layer_name: None,
        credential: CredentialRef::None,
        zoom: None,
        service_options: None,
        ogc_imagery: None,
    })
    .unwrap()
}

#[test]
fn census_counties_round_trip_nad83_text_identifiers_and_compatible_joins() {
    let server = FaultServer::start();
    let Some(()) = fixture(&server, COUNTY, false) else {
        return;
    };
    let mut s = setup(&server);
    let p = plan(&s, COUNTY, USA, false);
    assert!(p.acquirable && server.requests().is_empty());
    let add = s
        .run_acquisition(p, Default::default(), Default::default())
        .unwrap()
        .into_new()
        .unwrap();
    let id = add.layer.id;
    let snapshot = add.snapshot;
    assert_eq!(snapshot.delivered_count, Some(3222));
    assert!(
        snapshot
            .delivered_detail
            .as_ref()
            .unwrap()
            .contains("1:20,000,000")
    );
    assert_eq!(
        snapshot.resolved_assets[0].sha256,
        carto_catalog::census::archive(COUNTY).unwrap().sha256
    );
    assert_eq!(
        snapshot.feature_key.as_ref().unwrap().scope,
        "2025 county geography"
    );
    assert!(
        snapshot
            .attribution
            .as_ref()
            .unwrap()
            .contains("U.S. Census Bureau")
    );
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("County.bcarto");
    s.save_package(&package).unwrap();
    drop(server);
    let mut opened = Session::open_package(&package).unwrap();
    assert_eq!(
        opened.layer_source(&id).unwrap().unwrap().snapshot,
        snapshot
    );
    let (table, _, crs) = opened.layer_table(&id).unwrap();
    assert_eq!(crs.to_auth_string(), "EPSG:4269");
    let rows=opened.database().unwrap().query_json(&format!(
        "SELECT GEOID, STATEFP, COUNTYFP, NAME, ALAND, AWATER FROM {} WHERE GEOID IN ('01001','35013','72033') ORDER BY GEOID",carto_data::quote_ident(table))).unwrap();
    let rows: Vec<serde_json::Value> = rows
        .iter()
        .map(|r| serde_json::from_str(r).unwrap())
        .collect();
    assert_eq!(
        rows[0],
        serde_json::json!({"GEOID":"01001","STATEFP":"01","COUNTYFP":"001","NAME":"Autauga","ALAND":1539631460,"AWATER":25677536})
    );
    assert_eq!(rows[1]["NAME"], "Doña Ana");
    assert_eq!(rows[2]["NAME"], "Cataño");
    let csv = dir.path().join("statistics.csv");
    for (row, why) in [
        ("01001,county,2024,42", "VINTAGE"),
        ("01,state,2025,42", "GEOLEVEL"),
        ("1001,county,2025,42", "GEOID"),
    ] {
        std::fs::write(&csv, format!("GEOID,GEOLEVEL,VINTAGE,sample\n{row}\n")).unwrap();
        let revision = opened.revision();
        let error = opened
            .join_table(&id, &csv, "GEOID", "GEOID", None, None)
            .unwrap_err()
            .to_string();
        assert!(error.contains(why), "{error}");
        let copy = opened.capture_sheet_join(&id).unwrap().review_copy(
            &csv,
            "GEOID",
            "GEOID",
            &["sample".into()],
            None,
        );
        match copy {
            Ok(_) => panic!("one-time copy ignored {why}"),
            Err(e) => assert!(e.to_string().contains(why), "{e}"),
        }
        assert_eq!(opened.revision(), revision);
    }
    std::fs::write(
        &csv,
        "GEOID,GEOLEVEL,VINTAGE,sample\n01001,county,2025,42\n",
    )
    .unwrap();
    let copy = opened
        .capture_sheet_join(&id)
        .unwrap()
        .review_copy(&csv, "GEOID", "GEOID", &["sample".into()], None)
        .unwrap();
    assert_eq!(copy.diagnostics.matched, 1);
    drop(copy);
    assert_eq!(
        opened
            .join_table(&id, &csv, "GEOID", "GEOID", Some(&["sample".into()]), None)
            .unwrap()
            .matched,
        1
    );
}

#[test]
fn census_state_cancel_retry_clip_empty_and_missing_vintage_are_distinct() {
    let server = FaultServer::start();
    let Some(()) = fixture(&server, STATE, false) else {
        return;
    };
    let mut s = setup(&server);
    let p = plan(&s, STATE, AL, true);
    assert_ne!(
        p.plan_id,
        plan(&s, "census.state-2024-20m", AL, true).plan_id
    );
    let blocked = plan(&s, STATE, [13., 52., 14., 53.], false);
    assert!(
        !blocked.acquirable
            && s.run_acquisition(blocked, Default::default(), Default::default())
                .is_err()
    );
    assert!(server.requests().is_empty());
    let empty = plan(&s, STATE, [-89., 25., -88., 26.], false);
    assert!(empty.acquirable);
    let err = s
        .run_acquisition(empty, Default::default(), Default::default())
        .err()
        .unwrap();
    assert!(err.to_string().contains("no features"), "{err}");
    let jobs = s.jobs();
    let job = Arc::new(OnceLock::<String>::new());
    let target = job.clone();
    let options = AcquisitionOptions {
        stage_hook: Some(Arc::new(move |stage| {
            if stage == carto_catalog::Stage::Verify {
                assert!(jobs.cancel(target.get().unwrap()).unwrap());
            }
        })),
        ..Default::default()
    };
    let work = s
        .begin_acquisition(p.clone(), Default::default(), options)
        .unwrap()
        .into_new()
        .unwrap();
    job.set(work.job_id().to_string()).unwrap();
    assert!(matches!(work.prepare(), Err(SessionError::Cancelled)));
    assert!(s.list_layers().is_empty());
    fixture(&server, STATE, true).unwrap();
    let err = s
        .run_acquisition(p.clone(), Default::default(), Default::default())
        .err()
        .unwrap();
    assert!(err.to_string().contains("SHA-256"), "{err}");
    assert!(s.list_layers().is_empty());
    fixture(&server, STATE, false).unwrap();
    let add = s
        .run_acquisition(p, Default::default(), Default::default())
        .unwrap()
        .into_new()
        .unwrap();
    assert_eq!(add.snapshot.delivered_count, Some(1));
    let area = add.snapshot.delivered_area.unwrap();
    for (actual, expected) in [area.west, area.south, area.east, area.north]
        .into_iter()
        .zip(AL)
    {
        assert!((actual - expected).abs() < 0.0001);
    }
    assert!(
        add.snapshot
            .transformations
            .iter()
            .any(|t| t == carto_catalog::CUT_TO_AREA)
    );
}
