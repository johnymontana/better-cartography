use super::*;
use crate::catalog_rights::CatalogUse;
use crate::{AreaKind, CredentialRef, JobRequest, PlanRequest, Session};
use base64::Engine;
use carto_catalog::{AreaRule, DescriptorBundle, GeographicBounds};
use carto_testkit::catalog::server::{FaultServer, Resource};
use serde_json::{Value, json};
use std::sync::Arc;

pub(super) fn fixture(product: &str) -> (Archive, Vec<u8>) {
    let json: Value = serde_json::from_str(include_str!(
        "../../../../../testdata/hydrosheds/fixtures.json"
    ))
    .unwrap();
    let record = &json[product];
    let archive = serde_json::from_value(record["archive"].clone()).unwrap();
    let zip = base64::engine::general_purpose::STANDARD
        .decode(record["zip"].as_str().unwrap())
        .unwrap();
    (archive, zip)
}

fn setup(server: &FaultServer, product: &str, altered: bool) -> (Session, PlanRequest) {
    let mut s = Session::new("Catchment");
    let id = format!("hydrosheds.{product}");
    let mut d = s.catalog_describe(&id).unwrap();
    d.network.destination_host = server.base_url().strip_prefix("http://").unwrap().into();
    let (_, mut bytes) = fixture(product);
    if altered {
        bytes[80] ^= 1;
    }
    server.set_resource(
        &format!("/{product}.zip"),
        Resource::new(bytes, "\"v1\"", "application/zip"),
    );
    s.set_acquisition_catalog(Arc::new(
        Catalog::from_bundle(DescriptorBundle {
            include_hydrosheds: false,
            schema_version: 1,
            cached_on: "2026-12-29".into(),
            descriptors: vec![d],
        })
        .unwrap(),
    ));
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
        let reopened = Session::open_package(&file).unwrap();
        let snapshot = reopened
            .layer_source(&added.layer.id)
            .unwrap()
            .unwrap()
            .snapshot;
        assert_eq!(snapshot.licence, expected);
        assert_eq!(snapshot.release, release);
        let credit = expected.attribution.as_deref().unwrap();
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
                "HYRIV_ID, NEXT_DOWN, downstream_link, ORD_FLOW, ORD_STRA, river_style_role, HYBAS_L12",
                json!({"HYRIV_ID":70000001,"NEXT_DOWN":70000002,"downstream_link":"external","ORD_FLOW":6,"ORD_STRA":3,"river_style_role":"medium","HYBAS_L12":7120000010_u64}),
            ),
            "lakes" => (
                "Hylak_id, Vol_src, Depth_avg, depth_basis",
                json!({"Hylak_id":1188,"Vol_src":3,"Depth_avg":12,"depth_basis":"modelled volume"}),
            ),
            "basins-na-06" => (
                "HYBAS_ID, PFAF_ID, basin_level, downstream_link",
                json!({"HYBAS_ID":7060000010_u64,"PFAF_ID":"782199","basin_level":6,"downstream_link":"external"}),
            ),
            _ => (
                "HYBAS_ID, PFAF_ID, basin_level, downstream_link",
                json!({"HYBAS_ID":7120000010_u64,"PFAF_ID":"782199917999","basin_level":12,"downstream_link":"external"}),
            ),
        };
        let rows = reopened
            .database()
            .unwrap()
            .query_json(&format!(
                "SELECT {select} FROM {}",
                quote_ident(&schema.table)
            ))
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(serde_json::from_str::<Value>(&rows[0]).unwrap(), expected);
    }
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
