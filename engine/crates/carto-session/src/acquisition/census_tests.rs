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

fn acs_counties() -> Option<(Session, String, crate::acs::AcsRequest)> {
    let request = crate::acs::AcsRequest {
        boundary_id: "census.county-2024-20m".into(),
        estimate: "B01003_001E".into(),
        denominator: None,
        comparison_end_year: Some(2022),
    };
    let server = FaultServer::start();
    fixture(&server, &request.boundary_id, false)?;
    let mut s = setup(&server);
    let p = plan(&s, &request.boundary_id, [-88.6, 30., -84.7, 35.2], false);
    let id = s
        .run_acquisition(p, Default::default(), Default::default())
        .unwrap()
        .into_new()
        .unwrap()
        .layer
        .id;
    Some((s, id, request))
}

#[test]
fn acs_checks_boundary_identity_and_destination_columns_before_fetch() {
    use crate::acs::Source;
    let Some((mut s, id, request)) = acs_counties() else {
        return;
    };
    let _offline = carto_data::http::NetworkDenied::enter();
    // Unrelated edits and repacking the clipped source must keep the join usable.
    s.add_column(&id, "DEMO24_LOCAL", Some("INTEGER"), "1")
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Counties.bcarto");
    s.save_package(&path).unwrap();
    drop(s);
    let mut s = Session::open_package(&path).unwrap();
    let prepare = |s: &mut Session, source| s.prepare_acs_fetch(request.clone(), &id, source, true);
    s.add_column(&id, "acs24_b01003_001ma", Some("VARCHAR"), "'local'")
        .unwrap();
    let err = prepare(&mut s, Source::Api).err().unwrap().to_string();
    assert!(err.contains("ACS24_B01003_001MA"), "{err}");
    assert!(prepare(&mut s, Source::Example).is_ok());

    // The sorted GEOIDs and all live FIPS fields still agree after this swap.
    s.set_column(
        &id,
        "GEOID",
        "CASE GEOID WHEN '01001' THEN '01003' WHEN '01003' THEN '01001' ELSE GEOID END",
    )
    .unwrap();
    s.set_column(&id, "COUNTYFP", "right(GEOID,3)").unwrap();
    s.set_column(&id, "GEOIDFQ", "'0500000US' || GEOID")
        .unwrap();
    let before = s.revision();
    let err = prepare(&mut s, Source::Example).err().unwrap().to_string();
    assert!(err.contains("GEOID") && err.contains("fresh"), "{err}");
    assert_eq!(s.revision(), before);
    for _ in 0..3 {
        s.undo().unwrap();
    }
    assert!(prepare(&mut s, Source::Example).is_ok());

    // A legacy receipt must not silently trust the current attributes.
    let mut legacy = s.project().clone();
    let layer = legacy.layer_mut(id.parse().unwrap()).unwrap();
    let Some(carto_core::LayerSource::Catalog { snapshot }) = &mut layer.source else {
        panic!("expected a Census source")
    };
    snapshot["transformations"] = serde_json::json!([]);
    s.load_project_json(&serde_json::to_string(&legacy).unwrap())
        .unwrap();
    let err = prepare(&mut s, Source::Example).err().unwrap().to_string();
    assert!(
        err.contains("no saved Census GEOID") && err.contains("fresh"),
        "{err}"
    );
}

#[test]
fn acs_review_applies_one_undoable_join_and_preserves_uncertainty_offline() {
    use crate::acs::Source;
    let Some((mut s, id, request)) = acs_counties() else {
        return;
    };
    let _offline = carto_data::http::NetworkDenied::enter();
    let status = s.catalog_acs_describe(request.clone()).unwrap();
    assert!(status.plan.overlaps && !status.connected && status.join.is_none());
    assert_eq!(status.boundaries[0].layer_id, id);
    assert!(
        s.prepare_acs_fetch(request.clone(), &id, Source::Api, false)
            .is_err()
    );
    assert!(
        s.prepare_acs_fetch(request.clone(), &id, Source::Api, true)
            .err()
            .unwrap()
            .to_string()
            .contains("API key")
    );
    let mut wrong = request.clone();
    wrong.boundary_id = "census.state-2024-20m".into();
    assert!(
        s.prepare_acs_fetch(wrong, &id, Source::Example, false)
            .is_err()
    );
    let preview = |s: &mut Session| {
        let response = s
            .prepare_acs_fetch(request.clone(), &id, Source::Example, false)
            .unwrap()
            .run()
            .unwrap();
        s.preview_acs(response).unwrap()
    };
    let stale = preview(&mut s);
    s.rename_layer(&id, "Counties").unwrap();
    assert!(s.apply_acs(&stale.id).is_err());
    let before = s.revision();
    let review = preview(&mut s);
    assert_eq!(review.counts.matched, 9);
    assert_eq!(review.counts.unmatched_estimates, 1);
    assert!(review.counts.unmatched_boundaries > 0);
    assert_eq!(review.counts.zero, 1);
    assert_eq!(review.counts.suppressed, 1);
    assert_eq!(review.counts.missing, 1);
    assert_eq!(review.counts.unavailable_margin, 1);
    assert_eq!(s.revision(), before);
    assert!(
        s.catalog_acs_describe(request.clone())
            .unwrap()
            .join
            .is_none(),
        "practice data must not impersonate an API preview"
    );
    let values = |s: &Session| {
        let table = carto_data::quote_ident(s.layer_table(&id).unwrap().0);
        s.database().unwrap().query_json(&format!("SELECT GEOID, DEMO24_B01003_001E, DEMO24_B01003_001M, DEMO24_B01003_001EA, DEMO24_B01003_001MA, DEMO24_STATUS, DEMO24_SOURCE FROM {table} ORDER BY GEOID"))
    };
    assert!(values(&s).is_err());
    // Warm the generalized county geometry before Apply stages its database
    // copy. Clipping the national file left gaps in its original rowids.
    use carto_core::display_list::{Group, Item};
    use carto_core::style::Color;
    fn fills(group: &Group, out: &mut std::collections::HashMap<i64, Color>) {
        for item in &group.items {
            match item {
                Item::Group(child) => fills(child, out),
                Item::Path(path) => {
                    if let (Some(feature), Some(fill)) = (path.feature, &path.fill) {
                        out.insert(feature.feature_id, fill.color);
                    }
                }
                _ => {}
            }
        }
    }
    let viewport = carto_render::Viewport::fit(s.data_extent().unwrap().unwrap(), 865, 625);
    let map = |session: &Session| {
        let scene =
            carto_render::build_scene(session.database().unwrap(), session.project(), &viewport)
                .unwrap();
        let mut colors = std::collections::HashMap::new();
        fills(&scene.root, &mut colors);
        colors
    };
    let counties = map(&s).len();
    assert_eq!(
        counties,
        review.counts.matched + review.counts.unmatched_boundaries
    );
    let check_map = |session: &Session| {
        let colors = map(session);
        assert_eq!(colors.len(), counties);
        let ramp: std::collections::HashSet<_> =
            review.classes.iter().map(|class| class.color).collect();
        assert_eq!(
            colors
                .values()
                .filter(|color| ramp.contains(*color))
                .count(),
            review.counts.usable
        );
        assert!(ramp.iter().all(|color| colors.values().any(|c| c == color)));
    };
    s.apply_acs(&review.id).unwrap();
    check_map(&s);
    assert!(s.apply_acs(&review.id).is_err());
    let applied = s.revision();
    let err = s
        .prepare_acs_fetch(request.clone(), &id, Source::Example, false)
        .err()
        .unwrap()
        .to_string();
    assert!(
        err.contains("DEMO24_B01003_001E") && err.contains("Undo"),
        "{err}"
    );
    assert_eq!(s.revision(), applied);
    let expected = values(&s).unwrap();
    let rows: Vec<serde_json::Value> = expected
        .iter()
        .map(|v| serde_json::from_str(v).unwrap())
        .collect();
    let row = |key: &str| rows.iter().find(|r| r["GEOID"] == key).unwrap();
    assert_eq!(row("01001")["DEMO24_B01003_001M"], 840);
    assert_eq!(row("01003")["DEMO24_B01003_001E"], 0);
    assert_eq!(row("01005")["DEMO24_B01003_001EA"], "N");
    assert_eq!(row("01005")["DEMO24_STATUS"], "suppressed");
    assert_eq!(row("01007")["DEMO24_STATUS"], "missing");
    assert_eq!(row("01009")["DEMO24_B01003_001MA"], "*****");
    assert!(row("01019")["DEMO24_STATUS"].is_null());
    assert!(
        row("01001")["DEMO24_SOURCE"]
            .as_str()
            .unwrap()
            .contains("Simulated")
    );
    let style = s.style(&id).unwrap();
    s.undo().unwrap();
    assert!(values(&s).is_err());
    assert_ne!(s.style(&id).unwrap(), style);
    s.redo().unwrap();
    assert_eq!(values(&s).unwrap(), expected);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Join.bcarto");
    s.save_package(&path).unwrap();
    let reopened = Session::open_package(&path).unwrap();
    assert_eq!(values(&reopened).unwrap(), expected);
    assert_eq!(reopened.style(&id).unwrap(), style);
    check_map(&reopened);
}
