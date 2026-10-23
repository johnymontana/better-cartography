//! Conformance of #318's rows: each runs exactly the session call, as one
//! inline import job and one undo step (`terrain.source.set`,
//! `terrain.source_link.set`), a pure inspection
//! (`terrain.source_conflict.list`) or a Download job the policy asks about
//! first (`terrain.offline.run`).

use super::*;
use crate::policy::{Rule, rule_for};
use crate::{TerrainLinkMode, TerrainReplacementSpec, TerrainSourceOwnership};
use carto_testkit::catalog::server::{FaultServer, Resource};

/// The gradient written with doubled heights at `path` (the same grid).
fn steeper(path: &Path) {
    use gdal::{DriverManager, raster::Buffer, spatial_ref::SpatialRef};
    let mut ds = DriverManager::get_driver_by_name("GTiff")
        .unwrap()
        .create_with_band_type::<f32, _>(path, 16, 16, 1)
        .unwrap();
    ds.set_spatial_ref(&SpatialRef::from_epsg(2056).unwrap())
        .unwrap();
    ds.set_geo_transform(&[2_600_000., 10., 0., 1_200_000., 0., -10.])
        .unwrap();
    ds.rasterband(1)
        .unwrap()
        .write(
            (0, 0),
            (16, 16),
            &mut Buffer::new((16, 16), (0..256).map(|i| (i as f32 - 50.) * 2.).collect()),
        )
        .unwrap();
    ds.close().unwrap();
}

fn source_json(path: &Path) -> Value {
    json!({"location": {"type": "linked_file", "path": path},
           "band": 1, "horizontal_crs": null, "vertical_unit": "metres",
           "expected_revision": null, "tile_selection": null})
}

/// The document without its source ids and managed paths: the same new
/// DEM prepared twice compares equal.
fn shape(s: &Session, id: &str) -> Value {
    let document = s.terrain_document(id).unwrap();
    json!({
        "pipeline": canonical(&serde_json::to_value(&document.pipeline).unwrap(),
                              serde_json::to_value(&document.pipeline).unwrap()),
        "processing": document.processing,
        "revisions": document.sources.iter().map(|s| s.revision.clone()).collect::<Vec<_>>(),
        "locations": document.sources.iter().map(|s| match &s.location {
            TerrainLocation::Managed { file } => json!({"managed": file.sha256}),
            other => serde_json::to_value(other).unwrap(),
        }).collect::<Vec<_>>(),
    })
}

#[test]
fn terrain_source_set_matches_session() {
    const ROW: &str = "terrain.source.set";
    let (dir, mut s, id) = terrain_session();
    let new = dir.path().join("steeper.tif");
    steeper(&new);
    let (_d2, mut direct, direct_id) = terrain_session();
    direct
        .run_terrain_source_replacement(
            &direct_id,
            TerrainReplacementSpec {
                sources: vec![{
                    let mut r = TerrainSourceRequest::linked(new.to_str().unwrap());
                    r.vertical_unit = Some(VerticalUnit::Metres);
                    r
                }],
                ownership: TerrainSourceOwnership::ManagedCopy,
                ..TerrainReplacementSpec::default()
            },
            read_control(),
            JobRequest::default(),
        )
        .unwrap();
    let request = InvokeRequest::new(
        ROW,
        json!({"layer_id": id, "sources": [source_json(&new)], "copy_into_map": true}),
    )
    .with_idempotency_key(Some("replace-1".into()));
    let revision = s.revision();
    let got = result(invoke_approved(&mut s, request.clone()));
    assert_eq!(s.revision(), revision + 1);
    assert_eq!(s.undo_label(), Some("Replace DEM of “Relief”"));
    assert_eq!(got["layer"]["id"], id.as_str());
    assert_eq!(got["source_count"], 1);
    assert_eq!(got["conflicts"]["retouch"], "none in this build (#317)");
    assert_eq!(got["conflicts"]["blocking"], false);
    let record = job(&s, &got["job_id"]);
    assert_eq!(record.state, JobState::Completed);
    assert_eq!(record.kind, crate::JobKind::Import);
    assert_eq!(record.operation_id.as_deref(), Some(ROW));
    // The same document the direct call made, but for its own ids.
    assert_eq!(shape(&s, &id), shape(&direct, &direct_id));
    // A replayed key: the job record, nothing replaced again.
    let again = result(s.invoke(request));
    assert_eq!(again["id"], got["job_id"]);
    assert_eq!(s.revision(), revision + 1);
    s.undo().unwrap();
    // A blocking conflict: validation_error conflict at /sources.
    let lonlat = dir.path().join("lonlat.tif");
    carto_data::raster::test_rasters::write_gradient(&lonlat);
    let refused = call(
        &mut s,
        ROW,
        json!({"layer_id": id, "sources": [source_json(&lonlat)]}),
    );
    assert_eq!(problems(&refused), [("/sources".into(), "conflict".into())]);
    // A remote source: enum at /sources, before anything is read.
    let remote = call(
        &mut s,
        ROW,
        json!({"layer_id": id, "sources": [{"location": {"type": "https",
            "url": "https://example.invalid/dem.tif"}, "band": 1, "horizontal_crs": null,
            "vertical_unit": null, "expected_revision": null, "tile_selection": null}]}),
    );
    assert_eq!(problems(&remote), [("/sources".into(), "enum".into())]);
    // Not terrain; read-only.
    let (mut v, _d, vector) = conformance::session_with_layer();
    assert_eq!(
        call(
            &mut v,
            ROW,
            json!({"layer_id": vector, "sources": [source_json(&new)]})
        ),
        denied(ROW, "terrain_layer")
    );
    s.set_terrain_edit_permission(false);
    assert_eq!(
        call(
            &mut s,
            ROW,
            json!({"layer_id": id, "sources": [source_json(&new)]})
        ),
        denied(ROW, "terrain_writable")
    );
    // Every argument: `sources` and `from_layer_id` together are refused
    // after both are read.
    let (_d3, mut full, full_id) = terrain_session();
    conformance::assert_reads_every_argument(
        &mut full,
        ROW,
        json!({"layer_id": full_id, "sources": [source_json(&new)], "from_layer_id": full_id,
               "copy_into_map": false, "accept": ["crs_differs"]}),
    );
}

#[test]
fn terrain_source_link_set_matches_session() {
    const ROW: &str = "terrain.source_link.set";
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("dem.tif");
    gradient_geotiff(&path);
    let linked = |path: &Path| {
        let mut s = Session::new("linked");
        let mut spec = crate::terrain::test_support::import_spec(path);
        spec.ownership = TerrainSourceOwnership::Linked;
        let prepared = s
            .snapshot_terrain_import(spec, read_control())
            .unwrap()
            .prepare()
            .unwrap();
        let id = s.commit_terrain_import(prepared, "Relief").unwrap().id;
        (s, id)
    };
    let (mut s, id) = linked(&path);
    let (mut direct, direct_id) = linked(&path);
    direct
        .run_terrain_relink(
            &direct_id,
            TerrainLinkMode::Managed,
            0,
            read_control(),
            JobRequest::default(),
        )
        .unwrap();
    let got = result(call(
        &mut s,
        ROW,
        json!({"layer_id": id, "mode": "managed"}),
    ));
    assert_eq!(s.undo_label(), Some("Copy DEM of “Relief” into map"));
    assert_eq!(shape(&s, &id), shape(&direct, &direct_id));
    assert_eq!(job(&s, &got["job_id"]).operation_id.as_deref(), Some(ROW));
    s.undo().unwrap();
    // A file with other bytes: source_changed at /path, nothing changed.
    let altered = dir.path().join("altered.tif");
    steeper(&altered);
    let before = s.project_json().unwrap();
    let refused = call(
        &mut s,
        ROW,
        json!({"layer_id": id, "mode": "linked", "path": altered}),
    );
    assert_eq!(
        problems(&refused),
        [("/path".into(), "source_changed".into())]
    );
    assert_eq!(s.project_json().unwrap(), before);
    // Linked needs a path.
    let missing = call(&mut s, ROW, json!({"layer_id": id, "mode": "linked"}));
    assert_eq!(
        problems(&missing),
        [("/path".into(), "missing_required".into())]
    );
    // Every argument.
    let moved = dir.path().join("moved.tif");
    std::fs::copy(&path, &moved).unwrap();
    conformance::assert_reads_every_argument(
        &mut s,
        ROW,
        json!({"layer_id": id, "mode": "linked", "path": moved, "source_index": 0}),
    );
    assert_eq!(s.undo_label(), Some("Relink DEM of “Relief”"));
}

#[test]
fn terrain_source_conflict_list_matches_session() {
    const ROW: &str = "terrain.source_conflict.list";
    let (dir, mut s, id) = terrain_session();
    let lonlat = dir.path().join("lonlat.tif");
    carto_data::raster::test_rasters::write_gradient(&lonlat);
    let mut candidate = TerrainSourceRequest::linked(lonlat.to_str().unwrap());
    candidate.vertical_unit = Some(VerticalUnit::Metres);
    let direct = result_json(
        &s.terrain_source_conflicts(&id, Some(&[candidate]), &read_control())
            .unwrap(),
    )
    .unwrap();
    assert_eq!(direct["blocking"], true);
    assert!(
        direct["conflicts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["code"] == "crs_differs" && c["blocking"] == true)
    );
    inspect(
        &mut s,
        ROW,
        json!({"layer_id": id, "sources": [source_json(&lonlat)]}),
        direct,
    );
    let standing = result_json(
        &s.terrain_source_conflicts(&id, None, &read_control())
            .unwrap(),
    )
    .unwrap();
    assert_inspect_matches(&mut s, ROW, json!({"layer_id": id}), standing);
    let (mut v, _d, vector) = conformance::session_with_layer();
    assert_eq!(
        call(&mut v, ROW, json!({"layer_id": vector})),
        denied(ROW, "terrain_layer")
    );
}

#[test]
fn terrain_offline_run_is_a_download_job_the_policy_gates() {
    const ROW: &str = "terrain.offline.run";
    let row = crate::capabilities::find(ROW).unwrap();
    assert_eq!(row.kind, crate::capabilities::Kind::Job);
    assert_eq!(row.effect, crate::capabilities::Effect::Download);
    assert!(row.cancellable && row.undoable);
    assert_eq!(
        rule_for(row),
        Rule::Approve {
            reason_code: "policy.download"
        }
    );
    // A remote layer on the loopback server.
    let server = FaultServer::start();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("dem.tif");
    gradient_geotiff(&path);
    server.set_resource(
        "/dem.tif",
        Resource::new(std::fs::read(&path).unwrap(), "\"dem\"", "image/tiff"),
    );
    let base = server.base_url();
    let resolver: Arc<TerrainUrlResolver> =
        Arc::new(move |url: &str| Ok(url.replace("https://terrain.example.invalid", &base)));
    let mut spec = crate::terrain::test_support::import_spec(&path);
    spec.ownership = TerrainSourceOwnership::Linked;
    spec.sources[0].location = TerrainLocation::Https {
        url: "https://terrain.example.invalid/dem.tif".into(),
    };
    let mut s = Session::new("remote");
    let prepared = s
        .snapshot_terrain_import(spec, read_control())
        .unwrap()
        .with_url_resolver(resolver.clone())
        .prepare()
        .unwrap();
    let id = s.commit_terrain_import(prepared, "Remote").unwrap().id;
    s.terrain_job_test_url_resolver = Some(resolver);
    // Without approval: staged, nothing sent, no job.
    let requests = server.requests().len();
    let jobs = s.job_list().len();
    let revision = s.revision();
    let outcome = s.invoke(InvokeRequest::new(ROW, json!({"layer_id": id})));
    assert!(
        matches!(outcome, Outcome::NeedsApproval { .. }),
        "{}",
        outcome.to_json()
    );
    assert_eq!(server.requests().len(), requests);
    assert_eq!(s.job_list().len(), jobs);
    assert_eq!(s.revision(), revision);
    // A live user region constraint over the document refuses the row, as
    // it refuses terrain.source.set: nothing sent, no job, no edit.
    let constraint: crate::ConstraintRecord = serde_json::from_value(json!({
        "id": "", "kind": "restrict_region", "text": "Keep the terrain as it is",
        "scope": {"document_id": s.document_id().to_string(), "layer_ids": [],
            "region": {"min_x": 0, "min_y": 0, "max_x": 1, "max_y": 1}},
        "provenance": {"source": "user_explicit", "event_id": 1},
        "lifetime": {"kind": "until_revoked"}, "active": true}))
    .unwrap();
    let constraint = s.add_constraint(constraint).unwrap().id;
    let revision = s.revision();
    let refused = invoke_approved(&mut s, InvokeRequest::new(ROW, json!({"layer_id": id})));
    assert!(
        matches!(&refused, Outcome::Denied { reason_code, .. } if reason_code == "policy.constraint"),
        "{}",
        refused.to_json()
    );
    assert_eq!(server.requests().len(), requests);
    assert_eq!(s.job_list().len(), jobs);
    assert_eq!(s.revision(), revision);
    assert!(s.remove_constraint(&constraint).unwrap());
    let revision = s.revision();
    // Approved: the session call's outcome, one Undo step.
    let request =
        InvokeRequest::new(ROW, json!({"layer_id": id})).with_idempotency_key(Some("off".into()));
    let got = result(invoke_approved(&mut s, request.clone()));
    assert_eq!(s.revision(), revision + 1);
    assert_eq!(s.undo_label(), Some("Prepare “Remote” Offline"));
    assert_eq!(got["encoding"], "geotiff");
    assert_eq!(got["layer_id"], id.as_str());
    let record = job(&s, &got["job_id"]);
    assert_eq!(record.state, JobState::Completed);
    assert_eq!(record.operation_id.as_deref(), Some(ROW));
    assert_eq!(record.label, "Preparing “Remote” offline");
    let describe = result(call(
        &mut s,
        "catalog.offline.describe",
        json!({"layer_id": id}),
    ));
    assert_eq!(describe["layers"][0]["state"], json!({"state": "offline"}));
    assert_eq!(
        describe["layers"][0]["source_pinning"],
        json!({"state": "not_applicable"})
    );
    assert!(describe["layers"][0]["covered_area"].is_object());
    // A replay returns the job; nothing is downloaded again.
    let requests = server.requests().len();
    let replay = result(invoke_approved(&mut s, request));
    assert_eq!(replay["id"], got["job_id"]);
    assert_eq!(server.requests().len(), requests);
    // The managed layer now: unsupported, after every argument is read.
    let refused = invoke_approved(&mut s, InvokeRequest::new(ROW, json!({"layer_id": id})));
    assert_eq!(
        problems(&refused),
        [("/layer_id".into(), "unsupported".into())]
    );
    let (_d, mut local, local_id) = terrain_session();
    conformance::assert_reads_every_argument(&mut local, ROW, json!({"layer_id": local_id}));
}
