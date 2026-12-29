use super::*;
use crate::catalog_rights::CatalogUse;
use crate::{AreaKind, CredentialRef, JobRequest, PlanRequest, Session};
use carto_catalog::{AreaRule, GeographicBounds};
use carto_testkit::catalog::server::{FaultServer, Resource};
use serde_json::{Value, json};

fn setup(server: &FaultServer, product: &str, altered: bool) -> (Session, PlanRequest) {
    let mut s = Session::new("Catchment");
    let id = format!("hydrosheds.{product}");
    let mut bytes = s.hydro_fixture_for_test(product, &server.base_url());
    if altered {
        bytes[80] ^= 1;
    }
    server.set_resource(
        &format!("/{product}.zip"),
        Resource::new(bytes, "\"v1\"", "application/zip"),
    );
    (
        s,
        PlanRequest {
            dataset_id: id,
            area: AreaKind::TypedBounds {
                bounds: GeographicBounds {
                    west: -110.9,
                    south: 43.6,
                    east: -110.7,
                    north: 43.8,
                },
            },
            area_rule: AreaRule::Clip,
            clip: true,
            layer_name: None,
            credential: CredentialRef::None,
            zoom: None,
            service_options: None,
            ogc_imagery: None,
        },
    )
}

#[test]
fn hydrosheds_clips_before_classifying_links_and_keeps_release_and_credit() {
    for product in ["rivers-na", "basins-na-06", "basins-na-12", "lakes"] {
        let server = FaultServer::start();
        let (mut s, r) = setup(&server, product, false);
        let plan = s.catalog_plan(r).unwrap();
        assert!(plan.acquirable && server.requests().is_empty());
        let expected = plan.licence.clone();
        let release = plan.release.clone();
        let staged = s
            .begin_acquisition(plan, JobRequest::default(), Default::default())
            .unwrap()
            .into_new()
            .unwrap()
            .prepare()
            .unwrap();
        let added = s.commit_acquisition(staged).unwrap();
        assert_eq!(added.snapshot.delivered_count, Some(1));
        assert_eq!(
            added.snapshot.requested_detail,
            added.snapshot.delivered_detail
        );
        assert!(added.snapshot.resolved_assets[0].sha256.is_some());
        assert!(
            added.snapshot.resolved_assets[0]
                .published_checksum
                .is_some()
        );
        s.undo().unwrap();
        assert!(s.list_layers().is_empty());
        s.redo().unwrap();
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("water.bcarto");
        s.save_package(&file).unwrap();
        drop(server);
        let mut reopened = Session::open_package(&file).unwrap();
        let snapshot = reopened
            .layer_source(&added.layer.id)
            .unwrap()
            .unwrap()
            .snapshot;
        assert_eq!(snapshot.licence, expected);
        assert_eq!(snapshot.release, release);
        let credit = expected.attribution.as_deref().unwrap();
        assert_eq!(snapshot.attribution_text().as_deref(), Some(credit));
        let (key, edition) = match product {
            "rivers-na" => (
                "HYRIV_ID",
                "HydroRIVERS · North and Central America rivers v1.0",
            ),
            "basins-na-06" => (
                "HYBAS_ID",
                "HydroBASINS · Level 06 · North and Central America v1c",
            ),
            "basins-na-12" => (
                "HYBAS_ID",
                "HydroBASINS · Level 12 · North and Central America v1c",
            ),
            "lakes" => ("Hylak_id", "HydroLAKES v1.0 pour points"),
            _ => unreachable!(),
        };
        assert_eq!(snapshot.feature_key.as_ref().unwrap().column, key);
        assert!(credit.starts_with(edition), "{credit}");
        if product == "lakes" {
            assert!(credit.contains("Messager et al. (2016), doi:10.1038/ncomms13603"));
            assert!(credit.contains("https://creativecommons.org/licenses/by/4.0/"));
        } else {
            assert!(credit.contains("Lehner & Grill (2013), doi:10.1002/hyp.9740"));
            assert!(credit.contains("© World Wildlife Fund, Inc. (2006-2022)"));
        }
        assert!(
            reopened
                .require_snapshot_use(&snapshot, CatalogUse::Printing(&[]))
                .is_err()
        );
        reopened
            .require_snapshot_use(&snapshot, CatalogUse::Printing(&[credit]))
            .unwrap();
        assert!(
            reopened
                .require_snapshot_use(&snapshot, CatalogUse::Redistribution)
                .is_err()
        );
        let schema = reopened.describe_layer(&added.layer.id).unwrap();
        assert_eq!(schema.crs, "EPSG:4326");
        let (select, expected) = match product {
            "rivers-na" => (
                "HYRIV_ID, NEXT_DOWN, downstream_link, ORD_FLOW, ORD_STRA, ORD_CLAS, LENGTH_KM, DIS_AV_CMS, river_style_role, HYBAS_L12",
                json!({"HYRIV_ID":70000001,"NEXT_DOWN":70000002,"downstream_link":"external","ORD_FLOW":6,"ORD_STRA":3,"ORD_CLAS":1,"LENGTH_KM":1,"DIS_AV_CMS":1,"river_style_role":"medium","HYBAS_L12":7120000010_u64}),
            ),
            "lakes" => (
                "Hylak_id, Lake_area, Vol_total, Vol_src, Depth_avg, depth_basis",
                json!({"Hylak_id":1188,"Lake_area":1,"Vol_total":1,"Vol_src":3,"Depth_avg":12,"depth_basis":"modelled volume"}),
            ),
            "basins-na-06" => (
                "HYBAS_ID, PFAF_ID, basin_level, NEXT_DOWN, downstream_link, SUB_AREA, UP_AREA",
                json!({"HYBAS_ID":7060000010_u64,"PFAF_ID":"782199","basin_level":6,"NEXT_DOWN":7060000020_u64,"downstream_link":"external","SUB_AREA":1,"UP_AREA":1}),
            ),
            _ => (
                "HYBAS_ID, PFAF_ID, basin_level, NEXT_DOWN, downstream_link, SUB_AREA, UP_AREA",
                json!({"HYBAS_ID":7120000010_u64,"PFAF_ID":"782199917999","basin_level":12,"NEXT_DOWN":7120000020_u64,"downstream_link":"external","SUB_AREA":1,"UP_AREA":1}),
            ),
        };
        let check_row = |session: &Session| {
            let rows = session
                .database()
                .unwrap()
                .query_json(&format!(
                    "SELECT {select} FROM {}",
                    quote_ident(&schema.table)
                ))
                .unwrap();
            assert_eq!(rows.len(), 1);
            assert_eq!(serde_json::from_str::<Value>(&rows[0]).unwrap(), expected);
        };
        check_row(&reopened);
        check_exports(&mut reopened, temp.path(), &added.layer.id, key, credit);
        check_row(&reopened);
        assert_eq!(
            reopened
                .layer_source(&added.layer.id)
                .unwrap()
                .unwrap()
                .snapshot,
            snapshot
        );
    }
}

fn check_exports(s: &mut Session, dir: &Path, layer: &str, key: &str, credit: &str) {
    use crate::{PageExportFormat, PageExportOptions};

    // Give the unabridged WWF notice room to print as one line.
    s.set_crs("EPSG:4326").unwrap();
    let page = s
        .add_page(serde_json::from_value(json!({"size_pt": [4096, 842]})).unwrap())
        .unwrap()
        .id
        .to_string();
    s.add_frame(
        &page,
        serde_json::from_value(json!({
            "at_pt": [40, 40], "size_pt": [400, 300],
            "center": [-110.75, 43.72], "scale_denominator": 300000
        }))
        .unwrap(),
    )
    .unwrap();
    let options = PageExportOptions {
        format: PageExportFormat::Svg,
        ..Default::default()
    };
    let svg = dir.join("water.svg");
    let export = |s: &Session| {
        s.export_page(&page, &svg, &options, JobRequest::default(), &mut |_| true)
            .and_then(|started| started.into_new())
    };
    let restricted = |error: SessionError, usage: &str| {
        assert!(
            matches!(&error, SessionError::Validation(problems) if problems.iter().any(|p|
                p.code == "catalog_use_restricted" && p.message.contains(usage)
            )),
            "{error:?}"
        );
    };
    restricted(export(s).unwrap_err(), "printing is conditional");
    assert!(!svg.exists());
    s.add_attribution(&page, crate::art::attribution_tests::spec())
        .unwrap();
    export(s).unwrap();
    let text = std::fs::read_to_string(svg).unwrap();
    let doc = roxmltree::Document::parse(&text).unwrap();
    assert!(
        doc.descendants()
            .any(|n| n.has_tag_name("path") && n.has_attribute("data-id"))
    );
    assert!(
        doc.descendants()
            .any(|n| n.has_tag_name("text") && n.text() == Some(credit)),
        "missing printed credit: {credit}"
    );

    // A credited page does not grant redistribution of source attributes.
    let raw = serde_json::from_value(json!({
        "format": "geojson", "discard_zm": false,
        "layers": [{"layer_id": layer, "name": "water",
                    "fields": [{"source": key, "name": "identifier"}]}]
    }))
    .unwrap();
    restricted(
        s.describe_data_export(raw).unwrap_err(),
        "redistribution is conditional",
    );
}

#[test]
fn hydrosheds_refuses_changed_archive_and_release_before_publication() {
    let server = FaultServer::start();
    let (s, r) = setup(&server, "rivers-na", true);
    let before = s.project_json().unwrap();
    let mut plan = s.catalog_plan(r.clone()).unwrap();
    plan.release.id.push_str("-other");
    assert!(
        s.begin_acquisition(plan, JobRequest::default(), Default::default())
            .is_err()
    );
    assert!(server.requests().is_empty());
    let plan = s.catalog_plan(r).unwrap();
    let error = s
        .begin_acquisition(plan, JobRequest::default(), Default::default())
        .unwrap()
        .into_new()
        .unwrap()
        .prepare()
        .err()
        .unwrap();
    assert!(error.to_string().contains("checksum"), "{error}");
    assert_eq!(s.project_json().unwrap(), before);
    assert!(s.list_layers().is_empty());
}
