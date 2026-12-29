//! Exercise a multipart fixture on every run and the actual public pins
//! when present. All HTTP goes to the loopback fault server.
use super::*;
use carto_catalog::{
    AreaKind, AreaRule, Catalog, DescriptorBundle, GeographicBounds, PlanRequest,
    boundary::{self, FULL, GADM, SIMPLIFIED},
};
use carto_testkit::catalog::server::{FaultServer, Resource};
use std::sync::Arc;

fn request(id: &str) -> PlanRequest {
    PlanRequest {
        dataset_id: id.into(),
        area: AreaKind::TypedBounds {
            bounds: GeographicBounds {
                west: -180.,
                south: -90.,
                east: 180.,
                north: 90.,
            },
        },
        clip: true,
        area_rule: AreaRule::Intersect,
        layer_name: None,
        credential: CredentialRef::None,
        zoom: None,
        service_options: None,
        ogc_imagery: None,
    }
}

#[test]
fn gbopen_or_gadm_only_a_reviewed_eligible_plan_can_start() {
    let mut session = Session::new("Administrative boundaries");
    let revision = session.revision();
    let mut plan = session.catalog_plan(request(GADM)).unwrap();
    assert!(!plan.acquirable);
    for _ in 0..2 {
        assert!(
            session
                .run_acquisition(
                    plan.clone(),
                    JobRequest::default(),
                    AcquisitionOptions::default()
                )
                .is_err()
        );
        plan.blockers.clear();
        plan.acquirable = true;
    }
    assert_eq!(revision, session.revision());
    assert!(session.list_layers().is_empty());
}

fn acquire(id: &str, file: Vec<u8>, synthetic: bool) {
    let server = FaultServer::start();
    let route = "/usa-adm1.geojson";
    let mut d = Catalog::bundled().describe(id).unwrap().clone();
    if synthetic {
        use sha2::{Digest, Sha256};
        d.pinned_assets[0].bytes = Some(file.len() as u64);
        d.pinned_assets[0].sha256 = Some(format!("{:x}", Sha256::digest(&file)));
        d.feature_count = Some(1);
    }
    server.set_resource(
        route,
        Resource::new(file, "\"usa-adm1\"", "application/geo+json"),
    );
    d.source_location = server.url(route);
    d.pinned_assets[0].location = d.source_location.clone();
    d.network.destination_host = server
        .base_url()
        .trim_start_matches("http://")
        .trim_end_matches('/')
        .into();
    let catalog = Catalog::from_bundle(DescriptorBundle {
        include_census: false,
        include_hydrosheds: false,
        schema_version: carto_catalog::BUNDLE_SCHEMA_VERSION,
        cached_on: "2026-12-29".into(),
        descriptors: vec![d.clone()],
    })
    .unwrap();
    let mut s = Session::new("Administrative boundaries");
    s.set_crs("EPSG:4326").unwrap();
    s.set_acquisition_catalog(Arc::new(catalog));
    let mut req = request(id);
    if synthetic {
        req.area = AreaKind::TypedBounds {
            bounds: GeographicBounds {
                west: -99.5,
                south: 34.5,
                east: -97.5,
                north: 35.5,
            },
        };
        req.area_rule = AreaRule::Clip;
    }
    let plan = s.catalog_plan(req).unwrap();
    assert!(plan.acquirable && server.requests().is_empty());
    let outcome = s
        .run_acquisition(plan, JobRequest::default(), AcquisitionOptions::default())
        .unwrap()
        .into_new()
        .unwrap();
    let old = &outcome.snapshot;
    assert_eq!(old.delivered_count, d.feature_count);
    assert_eq!(old.attribution, d.licence.attribution);
    assert_eq!(old.feature_key.as_ref().unwrap().column, "shapeID");
    assert_eq!(old.resolved_assets[0].sha256, d.pinned_assets[0].sha256);
    assert!(outcome.duplicate_ids.is_empty());
    if synthetic {
        assert!(
            old.transformations
                .iter()
                .any(|t| t == carto_catalog::CUT_TO_AREA)
        );
        let table = s.describe_layer(&outcome.layer.id).unwrap().table;
        let rows = s
            .database()
            .unwrap()
            .query_json(&format!(
                "SELECT shapeID, shapeName, shapeGroup, shapeType, disputed FROM {}",
                carto_data::quote_ident(&table)
            ))
            .unwrap();
        assert_eq!(rows.len(), 1);
        let row: serde_json::Value = serde_json::from_str(&rows[0]).unwrap();
        assert_eq!(row["shapeID"], "demo-01");
        assert_eq!(row["shapeName"], "Example Islands");
        assert_eq!(row["shapeGroup"], "USA");
        assert_eq!(row["shapeType"], "ADM1");
        assert_eq!(row["disputed"], "Example claim");
    }
    use crate::catalog_rights::CatalogUse;
    let credit = old.attribution.as_deref().unwrap();
    assert!(
        s.require_snapshot_use(old, CatalogUse::Printing(&[]))
            .is_err()
    );
    s.require_snapshot_use(old, CatalogUse::Printing(&[credit]))
        .unwrap();
    boundary::review_refresh(old, &d).unwrap();
    if synthetic {
        for (field, value, restore) in [
            ("shapeGroup", "'MEX'", "'USA'"),
            ("shapeID", "'demo-02'", "'demo-01'"),
        ] {
            s.set_column(&outcome.layer.id, field, value).unwrap();
            let before = s.project_json().unwrap();
            let result = s.run_refresh_preview(
                &outcome.layer.id,
                JobRequest::default(),
                AcquisitionOptions::default(),
            );
            assert!(
                matches!(result, Err(SessionError::Validation(ref e)) if e.iter().any(|a| a.code == "conflict"))
            );
            assert_eq!(before, s.project_json().unwrap());
            s.set_column(&outcome.layer.id, field, restore).unwrap();
        }
    }
    let base = s.project_json().unwrap();
    for change in 0..4 {
        let mut changed = d.clone();
        match change {
            0 => changed.licence.attribution = None,
            1 => changed.boundary.as_mut().unwrap().viewpoint = boundary::BoundaryViewpoint::Gadm,
            2 => changed.feature_key.as_mut().unwrap().column = "shapeISO".into(),
            _ => changed.pinned_assets[0].sha256 = Some("0".repeat(64)),
        }
        assert!(boundary::review_refresh(old, &changed).is_err());
        s.set_acquisition_catalog(Arc::new(
            Catalog::from_bundle(DescriptorBundle {
                include_census: false,
                include_hydrosheds: false,
                schema_version: carto_catalog::BUNDLE_SCHEMA_VERSION,
                cached_on: "2026-12-29".into(),
                descriptors: vec![changed],
            })
            .unwrap(),
        ));
        let refused = s.begin_refresh_preview(
            &outcome.layer.id,
            JobRequest::default(),
            AcquisitionOptions::default(),
        );
        assert!(
            matches!(refused, Err(SessionError::Validation(ref e)) if e.iter().any(|a| a.code == "conflict"))
        );
        assert_eq!(base, s.project_json().unwrap());
    }
    if synthetic {
        // A project from elsewhere can already have an unverified GADM
        // source. Even a hidden layer with a forged approved credit must
        // never bypass portable-package review.
        let mut restricted = old.clone();
        restricted.dataset_id = GADM.into();
        restricted.provider_id = "gadm".into();
        restricted.release = Catalog::bundled().describe(GADM).unwrap().release.clone();
        let layer = s.existing_layer(&outcome.layer.id).unwrap();
        let layer = s.project.layer_mut(layer).unwrap();
        layer.visible = false;
        layer.source = Some(carto_core::LayerSource::Catalog {
            snapshot: serde_json::to_value(restricted).unwrap(),
        });
        s.set_catalog_fixture_base_url(None).unwrap();
        let denied = s.snapshot_portable_package(&s.document_id().to_string(), s.revision());
        assert!(
            matches!(denied, Err(SessionError::Validation(ref issues)) if issues.iter().any(|i| i.code == "catalog_use_restricted"))
        );
    }
}

#[test]
fn gbopen_clip_preserves_multipart_keys_and_refresh_conflicts() {
    acquire(
        FULL,
        include_bytes!("../../../../../testdata/boundary-examples/multipart.geojson").to_vec(),
        true,
    );
}

#[test]
fn gbopen_verified_public_snapshots() {
    let Some(root) = std::env::var_os("CARTO_GBOPEN_FIXTURES") else {
        return;
    };
    for (id, file) in [(FULL, "full"), (SIMPLIFIED, "simple")] {
        acquire(
            id,
            std::fs::read(std::path::Path::new(&root).join(file)).unwrap(),
            false,
        );
    }
}
