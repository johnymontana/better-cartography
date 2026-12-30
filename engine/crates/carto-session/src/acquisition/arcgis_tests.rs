use super::*;
use crate::arcgis::{count_url, feature_url, ids_url};
use carto_testkit::catalog::fixtures::arcgis;
const AREA_FILTER: &str = "&geometry=10,50,10.1,50.08&geometryType=esriGeometryEnvelope&inSR=4326&spatialRel=esriSpatialRelIntersects";
const FIELDS: &str = "OBJECTID,GLOBALID,CLASS,UPDATED";

#[test]
fn arcgis_redirect_cannot_change_the_reviewed_operation_on_the_same_host() {
    let server = FaultServer::start();
    let base = arcgis(&server, "FeatureServer");
    let (mut s, dir) = session();
    let description = s.catalog_describe_service(&base).unwrap();
    let plan = licence_and_plan(&mut s, &description.datasets[0].id);
    s.set_job_journal_directory(Some(dir.path().join("jobs")));
    let before = server.requests().len();
    server.script(
        &route(&format!("{base}?f=json")),
        vec![Fault::Redirect {
            code: 302,
            location: server.url("/other-layer"),
        }],
    );
    refused_and_nothing_added(&mut s, plan.clone(), "redirected");
    assert_eq!(server.requests().len(), before + 1);
    assert!(server.requests_for("/other-layer").is_empty());
    let status = s.catalog_transfer_status(&plan.plan_id).unwrap();
    assert_eq!(status.attempt.unwrap().usage.requests, 1);
    assert!(status.delivery.is_none());
}

#[test]
fn arcgis_feature_server_splits_and_map_layer_retries_without_publishing_a_partial_result() {
    for server_kind in ["FeatureServer", "MapServer"] {
        let server = FaultServer::start();
        let base = arcgis(&server, server_kind);
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../../testdata/catalog-arcgis/replay.json"
        ))
        .unwrap();
        let metadata = route(&format!("{base}?f=json"));
        server.script(
            &metadata,
            vec![
                Fault::Status {
                    code: 503,
                    body: b"token=secret".to_vec(),
                    headers: vec![],
                },
                Fault::Ok(json(serde_json::to_vec(&fixture["?f=json"]).unwrap())),
            ],
        );
        let (mut s, dir) = session();
        let before = s.project_json().unwrap();
        let error = s.catalog_describe_service(&base).unwrap_err().to_string();
        assert!(error.contains("503") && !error.contains("secret"));
        let description = s.catalog_describe_service(&base).unwrap();
        let requests = server.requests().len();
        let plan = licence_and_plan(&mut s, &description.datasets[0].id);
        assert_eq!(server.requests().len(), requests);
        assert_eq!(s.project_json().unwrap(), before);
        let roster = route(&ids_url(&base, AREA_FILTER));
        let original = json(br#"{"objectIdFieldName":"OBJECTID","objectIds":[1,4,9]}"#.to_vec());
        server.script(
            &roster,
            vec![
                Fault::Ok(original.clone()),
                Fault::Ok(json(
                    br#"{"objectIdFieldName":"OBJECTID","objectIds":[1,4,10]}"#.to_vec(),
                )),
            ],
        );
        refused_and_nothing_added(&mut s, plan.clone(), "IDs changed");
        server.set_resource(&roster, original);
        let single = route(&feature_url(&base, FIELDS, "4"));
        server.set_resource(
            &single,
            json(br#"{"type":"FeatureCollection","features":[]}"#.to_vec()),
        );
        refused_and_nothing_added(&mut s, plan.clone(), "missing ID");
        arcgis(&server, server_kind);
        let job: Arc<OnceLock<String>> = Arc::new(OnceLock::new());
        let registry = s.jobs();
        let hook = job.clone();
        let options = AcquisitionOptions {
            stage_hook: Some(Arc::new(move |stage| {
                if stage == Stage::Verify
                    && let Some(id) = hook.get()
                {
                    assert!(registry.cancel(id).unwrap());
                }
            })),
            ..Default::default()
        };
        let started = s
            .begin_acquisition(plan.clone(), JobRequest::default(), options)
            .unwrap()
            .into_new()
            .unwrap();
        job.set(started.job_id().to_string()).unwrap();
        assert!(matches!(started.prepare(), Err(SessionError::Cancelled)));
        assert_eq!(s.project_json().unwrap(), before);
        let mut all = plan.clone();
        all.clip = false;
        all.plan_id = all.expected_id();
        s.set_job_journal_directory(Some(dir.path().join("jobs")));
        let outcome = run(&mut s, all).unwrap();
        let status = s
            .catalog_transfer_status(&outcome.snapshot.plan_id)
            .unwrap();
        let usage = status.attempt.unwrap().usage;
        let assets = &outcome.snapshot.resolved_assets;
        let metadata: u64 = assets
            .iter()
            .take(3)
            .chain(assets.iter().rev().take(3))
            .map(|a| a.bytes.unwrap())
            .sum();
        assert!(usage.metadata_bytes >= metadata);
        assert!(usage.staged_bytes > 0 && usage.staged_bytes <= status.budget.scratch_bytes);
        assert_eq!(usage.checkpoint_bytes, 0);
        assert_eq!(outcome.snapshot.delivered_count, Some(3));
        assert_eq!(
            outcome.snapshot.feature_key.as_ref().unwrap().column,
            "GLOBALID"
        );
        assert!(
            outcome
                .snapshot
                .resolved_assets
                .iter()
                .all(|a| !a.location.contains('?'))
        );
        let layer_id: carto_core::LayerId = outcome.layer.id.parse().unwrap();
        let read_rows = |session: &Session| {
            let table = match &session.project().layer(layer_id).unwrap().kind {
                carto_core::LayerKind::Vector {
                    source: carto_core::VectorSource::Table { table, .. },
                    ..
                } => table,
                _ => panic!("expected a local vector layer"),
            };
            session
                .database()
                .unwrap()
                .query_json(&format!(
                    "SELECT OBJECTID, CLASS, UPDATED FROM \"{table}\" ORDER BY OBJECTID"
                ))
                .unwrap()
        };
        let rows = read_rows(&s);
        assert_eq!(rows.len(), 3);
        for (row, oid) in rows.iter().zip([1, 4, 9]) {
            let row: serde_json::Value = serde_json::from_str(row).unwrap();
            assert_eq!(row["OBJECTID"], oid);
            assert_eq!(row["CLASS"], 1);
            assert_eq!(row["UPDATED"], 1709164800000_i64);
        }
        let added = s.project_json().unwrap();
        server.set_resource(
            &single,
            json(br#"{"error":{"code":498,"message":"never-echo"}}"#.to_vec()),
        );
        assert!(
            s.run_refresh_preview(&outcome.layer.id, Default::default(), Default::default())
                .is_err()
        );
        assert_eq!(s.project_json().unwrap(), added);
        arcgis(&server, server_kind);
        s.run_refresh_preview(&outcome.layer.id, Default::default(), Default::default())
            .unwrap();
        assert_eq!(s.project_json().unwrap(), added);
        assert!(s.discard_staged_refresh(None));
        // A saved Add must still be complete without the service or its job journal.
        let path = dir.path().join("arcgis.bcarto");
        s.save_package(&path).unwrap();
        let requests = server.requests().len();
        {
            let _offline = carto_data::http::NetworkDenied::enter();
            let reopened = Session::open_package(&path).unwrap();
            assert_eq!(read_rows(&reopened), rows);
            let source = reopened.layer_source(&outcome.layer.id).unwrap().unwrap();
            assert_eq!(source.snapshot.plan_id, outcome.snapshot.plan_id);
            let report = reopened.offline_readiness(Some(&outcome.layer.id)).unwrap();
            assert_eq!(report.layers[0].state, crate::OfflineState::Offline);
        }
        assert_eq!(server.requests().len(), requests);
        s.undo().unwrap();
        assert_eq!(s.list_layers().len(), 1);
        server.set_resource(
            &route(&count_url(&base, "")),
            json(br#"{"count":0}"#.to_vec()),
        );
        let empty = s.catalog_describe_service(&base).unwrap();
        assert!(
            empty.datasets[0]
                .unavailable
                .as_ref()
                .unwrap()
                .contains("empty")
        );
    }
}
