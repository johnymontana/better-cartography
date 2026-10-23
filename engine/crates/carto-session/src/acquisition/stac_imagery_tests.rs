//! STAC true-colour composites end to end (#347) against the #335
//! loopback fault server and the committed `stac/` fixtures. No public
//! network; the live smoke tests at the end are `#[ignore]` and need
//! `CARTO_LIVE_PROVIDERS=1`.

use std::sync::{Arc, Mutex, OnceLock};

use carto_catalog::{
    DisplayStretch, ImageryRequest, ResolvedAsset, ScenePriority, ServiceOptions, SourceSnapshot,
    Stage,
};
use carto_core::{LayerKind, RasterSource};
use carto_testkit::catalog::conformance::{
    self, AoiFacts, Case, CaseControl, CommitFacts, ConformanceSubject, InstalledRoutes, PlanFacts,
    Refusal, RunFacts,
};
use carto_testkit::catalog::server::{Fault, FaultServer};

use super::*;
use crate::stac::tests::{AREA, band, doc, search_route, serve_api};
use crate::{AreaKind, Bbox, JobState, PlanRequest, ServiceLicence};

/// A lon/lat map viewing the conformance area, empty (so the first layer
/// sets the view).
fn session() -> Session {
    let mut s = Session::new("STAC");
    s.set_crs("EPSG:4326").unwrap();
    s.set_view_extent(Bbox::new(AREA[0], AREA[1], AREA[2], AREA[3]))
        .unwrap();
    s.take_change_events();
    s
}

/// Describe the fixture API and record a licence for its dataset.
fn describe(s: &mut Session, base: &str) -> String {
    let d = s.catalog_describe_service(base).unwrap();
    let id = d.datasets[0].id.clone();
    s.set_service_licence(
        &id,
        ServiceLicence {
            name: "CC0-1.0".into(),
            attribution: "Fixture imagery".into(),
            url: None,
            note: None,
        },
    )
    .unwrap();
    id
}

fn imagery(request: ImageryRequest) -> Option<ServiceOptions> {
    Some(ServiceOptions {
        imagery: Some(request),
    })
}

/// The conformance area as a frozen view snapshot: the first layer moves
/// the view, the area stays.
fn view() -> AreaKind {
    AreaKind::CurrentView {
        extent: Bbox::new(AREA[0], AREA[1], AREA[2], AREA[3]),
    }
}

fn plan(s: &Session, id: &str, request: ImageryRequest) -> AcquisitionPlan {
    let plan = s
        .catalog_plan(PlanRequest {
            dataset_id: id.into(),
            area: view(),
            clip: true,
            layer_name: Some("Imagery".into()),
            credential: CredentialRef::None,
            zoom: None,
            service_options: imagery(request),
        })
        .unwrap();
    assert!(plan.acquirable, "{:?}", plan.blockers);
    plan
}

fn scenes(ids: &[&str]) -> ImageryRequest {
    ImageryRequest {
        scenes: ids.iter().map(|s| s.to_string()).collect(),
        ..ImageryRequest::default()
    }
}

/// Plan `request` and run it.
fn add(
    s: &mut Session,
    id: &str,
    request: ImageryRequest,
) -> Result<AcquisitionOutcome, SessionError> {
    let p = plan(s, id, request);
    run(s, p)
}

fn run(s: &mut Session, plan: AcquisitionPlan) -> Result<AcquisitionOutcome, SessionError> {
    s.run_acquisition(plan, JobRequest::default(), AcquisitionOptions::default())
        .map(|started| started.into_new().unwrap())
}

fn last_job(s: &Session) -> crate::JobRecord {
    s.job_list()
        .into_iter()
        .rev()
        .find(|j| j.operation_id.as_deref() == Some(ACQUISITION_OPERATION))
        .expect("an acquisition job")
}

/// A failure that published nothing, with `needle` in the job's
/// diagnostic and `code` its failure code; returns the diagnostic.
fn refused(s: &mut Session, plan: AcquisitionPlan, code: &str, needle: &str) -> String {
    let before = s.project_json().unwrap();
    let undo = s.undo_label().map(str::to_owned);
    let error = run(s, plan).expect_err("the acquisition fails");
    match &error {
        SessionError::Acquisition(f) => assert_eq!(f.code(), code, "{error}"),
        other => panic!("not an acquisition failure: {other}"),
    }
    let record = last_job(s);
    assert_eq!(record.state, JobState::Failed, "{error}");
    let diagnostic = record.diagnostic.unwrap_or_default();
    assert!(
        diagnostic.contains(needle),
        "{needle:?} not in {diagnostic:?}"
    );
    assert_eq!(s.project_json().unwrap(), before);
    assert_eq!(s.undo_label().map(str::to_owned), undo);
    diagnostic
}

/// The composite's RGBA at pixel (col, row), read back.
fn pixel(path: &std::path::Path, col: usize, row: usize) -> [u8; 4] {
    let ds = gdal::Dataset::open(path).unwrap();
    let mut out = [0u8; 4];
    for (b, o) in out.iter_mut().enumerate() {
        let band = ds.rasterband(b + 1).unwrap();
        let buf = band
            .read_as::<u8>((col as isize, row as isize), (1, 1), (1, 1), None)
            .unwrap();
        *o = buf.data()[0];
    }
    out
}

fn composite_path(s: &Session, layer: &str) -> std::path::PathBuf {
    let l = s.project.layer(layer.parse().unwrap()).unwrap();
    let LayerKind::Raster { source, .. } = &l.kind else {
        panic!("a raster layer")
    };
    carto_data::xyz::raster_source_path(source, s.package_dir()).unwrap()
}

fn snapshot_of(outcome: &AcquisitionOutcome) -> &SourceSnapshot {
    &outcome.snapshot
}

/// #347's slice on loopback: one scene, one Undo step, a managed composite
/// in `assets/rasters/`, and a snapshot naming the scene, its assets and
/// the stretch.
#[test]
fn stac_add_is_one_undo_step_with_managed_composite_and_snapshot() {
    let server = FaultServer::start();
    let base = serve_api(&server);
    let mut s = session();
    let id = describe(&mut s, &base);
    let p = plan(&s, &id, scenes(&["s2-32632"]));
    assert_eq!(
        p.stages.iter().map(Stage::as_str).collect::<Vec<_>>(),
        [
            "resolve_release",
            "download",
            "verify",
            "clip_write",
            "add_layer"
        ]
    );
    let outcome = run(&mut s, p.clone()).unwrap();
    assert_eq!(s.undo_label(), Some("Add “Imagery”"));
    let layer = s.project.layer(outcome.layer.id.parse().unwrap()).unwrap();
    let LayerKind::Raster { source, style } = &layer.kind else {
        panic!("a raster layer")
    };
    let RasterSource::File { path, managed } = source else {
        panic!("a file source")
    };
    let managed = managed.as_ref().expect("managed composite");
    assert!(
        managed.path.starts_with("assets/rasters/"),
        "{}",
        managed.path
    );
    assert_eq!(path.to_str(), Some(managed.path.as_str()));
    assert_eq!(*style, carto_core::RasterStyle::default_for(4, Some(4)));
    assert!(matches!(
        layer.source,
        Some(carto_core::LayerSource::Catalog { .. })
    ));
    let snap = snapshot_of(&outcome);
    assert_eq!(snap.provider_id, "stac");
    assert_eq!(
        snap.requested_detail.as_deref(),
        Some("1000 m native (collection metadata)")
    );
    let detail = snap.delivered_detail.as_deref().unwrap();
    assert!(
        detail.starts_with("1000 m pixels in EPSG:32632, "),
        "{detail}"
    );
    assert_eq!(snap.delivered_count, None);
    assert_eq!(snap.completeness, Completeness::Complete);
    let imagery = snap.imagery.as_ref().unwrap();
    assert_eq!(imagery.scenes.len(), 1);
    assert_eq!(imagery.scenes[0].item_id, "s2-32632");
    assert_eq!(imagery.scenes[0].epsg, Some(32632));
    assert_eq!(imagery.materialisation, "aoi_window");
    assert_eq!(imagery.grid.crs, "EPSG:32632");
    assert_eq!(imagery.rule, carto_catalog::FIRST_VALID_RULE);
    // Assets: the documents read, then one per band asset with its ETag and
    // the bytes read for the window.
    let bands: Vec<&ResolvedAsset> = snap
        .resolved_assets
        .iter()
        .filter(|a| a.location.ends_with(".tif"))
        .collect();
    assert_eq!(bands.len(), 3);
    for a in &bands {
        assert!(a.etag.is_some(), "{a:?}");
        assert!(a.bytes.is_some_and(|b| b > 0), "{a:?}");
        assert!(
            a.published_checksum
                .as_deref()
                .is_some_and(|c| c.starts_with("1220"))
        );
    }
    assert!(
        snap.transformations
            .iter()
            .any(|t| t.contains("full assets were not downloaded")),
        "{:?}",
        snap.transformations
    );
    // The view moved to the first layer's extent; Undo removes both.
    let path = composite_path(&s, &outcome.layer.id);
    assert!(path.is_file());
    assert_eq!(pixel(&path, 1, 1)[3], 255, "inside the scene: opaque");
    s.undo().unwrap();
    assert!(s.project.layers.is_empty());
    s.redo().unwrap();
    assert_eq!(s.project.layers.len(), 1);
}

/// Two scenes in two UTM zones (32N and 33N) are read onto one grid, the
/// area's zone: the partial 32N scene fills the east, the 33N one the west.
#[test]
fn stac_mixed_crs_scenes_composite_on_one_grid() {
    let server = FaultServer::start();
    let base = serve_api(&server);
    let mut s = session();
    let id = describe(&mut s, &base);
    let outcome = add(&mut s, &id, scenes(&["partial", "s2-32633"])).unwrap();
    let imagery = outcome.snapshot.imagery.as_ref().unwrap();
    assert_eq!(imagery.grid.crs, "EPSG:32632");
    assert_eq!((imagery.grid.width, imagery.grid.height), (9, 11));
    assert_eq!(imagery.grid.origin, [571000.0, 5549000.0]);
    assert_eq!(
        imagery
            .scenes
            .iter()
            .map(|s| (s.item_id.as_str(), s.epsg))
            .collect::<Vec<_>>(),
        [("partial", Some(32632)), ("s2-32633", Some(32633))]
    );
    assert!(
        outcome
            .snapshot
            .transformations
            .iter()
            .any(|t| t.contains("a composite of 2 scenes, not one observation")),
        "{:?}",
        outcome.snapshot.transformations
    );
    let path = composite_path(&s, &outcome.layer.id);
    // East of 575 000 E: the partial scene (raw 3000s, bright red); west of
    // it: the 33N scene (raw 2000s, dark red).
    let east = pixel(&path, 6, 5);
    let west = pixel(&path, 1, 5);
    assert_eq!((east[3], west[3]), (255, 255));
    assert!(east[0] > 200 && west[0] < 40, "{east:?} {west:?}");
}

/// An item without its green band fails verify naming it; nothing is added.
#[test]
fn stac_missing_band_fails_verify_and_adds_nothing() {
    let server = FaultServer::start();
    let base = serve_api(&server);
    let mut s = session();
    let id = describe(&mut s, &base);
    let p = plan(&s, &id, scenes(&["missing-band"]));
    let requests = server.requests().len();
    let diagnostic = refused(&mut s, p, "verify", "missing-band");
    assert!(diagnostic.contains("green"), "{diagnostic}");
    // No band was read.
    assert!(
        server.requests()[requests..]
            .iter()
            .all(|r| !r.route.contains("/bands/")),
        "no band request"
    );
}

/// Where no scene has data the composite is transparent, never filled.
#[test]
fn stac_partial_coverage_is_alpha_not_filled() {
    let server = FaultServer::start();
    let base = serve_api(&server);
    let mut s = session();
    let id = describe(&mut s, &base);
    let outcome = add(&mut s, &id, scenes(&["partial"])).unwrap();
    let path = composite_path(&s, &outcome.layer.id);
    let imagery = outcome.snapshot.imagery.as_ref().unwrap();
    let w = imagery.grid.width as usize;
    // The partial scene starts at 575 000 E: columns 0–3 (571–575 km) are
    // empty, 4–8 have data (its nodata corner excepted).
    for row in 1..imagery.grid.height as usize {
        for col in 0..w {
            let a = pixel(&path, col, row)[3];
            if col < 4 {
                assert_eq!(pixel(&path, col, row), [0, 0, 0, 0], "({col}, {row})");
            } else {
                assert_eq!(a, 255, "({col}, {row})");
            }
        }
    }
    assert_eq!(outcome.snapshot.completeness, Completeness::Complete);
    assert!(
        outcome
            .snapshot
            .transformations
            .iter()
            .any(|t| t.contains("alpha 0 where a band has no value"))
    );
}

/// A band asset host that wants a bearer token refuses it once it has
/// expired: sign-in required, distinct from a quota failure; the secret
/// never reaches the snapshot, the job or the document.
#[test]
fn stac_expired_token_is_auth_required_and_no_secret_in_snapshot() {
    const SECRET: &str = "fixture-stac-token-347-77aa";
    let server = FaultServer::start();
    let base = serve_api(&server);
    server.register_secret(SECRET);
    let mut s = session();
    let id = describe(&mut s, &base);
    // The dataset needs a key of the profile `fixture-stac`.
    let mut catalog_descriptor = s.catalog().describe(&id).unwrap().clone();
    catalog_descriptor.credential = carto_catalog::CredentialNeed::ApiKey {
        provider_profile: "fixture-stac".into(),
    };
    let mut description = s.catalog_describe_service(&base).unwrap();
    description.datasets[0] = catalog_descriptor;
    s.catalog_add_service(description).unwrap();
    s.set_service_licence(
        &id,
        ServiceLicence {
            name: "CC0-1.0".into(),
            attribution: "Fixture imagery".into(),
            url: None,
            note: None,
        },
    )
    .unwrap();
    let store = crate::MemoryCredentialStore::default();
    store
        .set(
            crate::ConnectionProfile {
                profile_id: "fixture-stac".into(),
                provider_profile: "fixture-stac".into(),
            },
            crate::Secret::new(SECRET.into()).unwrap(),
        )
        .unwrap();
    s.set_credential_store(Some(Arc::new(store)));
    for name in [
        "stac/bands/s2-32632/B04.tif",
        "stac/bands/s2-32632/B03.tif",
        "stac/bands/s2-32632/B02.tif",
    ] {
        // The signed item's hrefs carry an expiring query: a route of its own.
        server.script(
            &format!("/{name}?X-Amz-Signature=fixture&X-Amz-Expires=3600"),
            vec![Fault::RequireBearer {
                token: SECRET.into(),
                then: Box::new(Fault::Ok(band(name))),
            }],
        );
    }
    // First: the token works, and only the band host gets it.
    let p = s
        .catalog_plan(PlanRequest {
            dataset_id: id.clone(),
            area: view(),
            clip: true,
            layer_name: Some("Imagery".into()),
            credential: CredentialRef::Profile {
                profile_id: "fixture-stac".into(),
            },
            zoom: None,
            service_options: imagery(scenes(&["signed"])),
        })
        .unwrap();
    assert!(p.acquirable, "{:?}", p.blockers);
    let outcome = run(&mut s, p.clone()).unwrap();
    let text = serde_json::to_string(&outcome.snapshot).unwrap();
    assert!(!text.contains(SECRET), "no secret in the snapshot");
    assert!(!text.contains("X-Amz-Signature"), "no signed query: {text}");
    assert!(!s.project_json().unwrap().contains(SECRET));
    // Then it expires: sign-in, not throttled; nothing more is added.
    s.undo().unwrap();
    server.expire_auth();
    let p = s
        .catalog_plan(PlanRequest {
            dataset_id: id,
            area: view(),
            clip: true,
            layer_name: Some("Imagery".into()),
            credential: CredentialRef::Profile {
                profile_id: "fixture-stac".into(),
            },
            zoom: None,
            service_options: imagery(scenes(&["signed"])),
        })
        .unwrap();
    let diagnostic = refused(&mut s, p, "auth_required", "sign-in required");
    assert!(!diagnostic.contains(SECRET));
    let record = serde_json::to_string(&last_job(&s)).unwrap();
    assert!(!record.contains(SECRET));
    for r in server.requests() {
        assert!(!r.route.contains(SECRET), "{}", r.route);
    }
}

/// Values are `raw × scale + offset` as each item declares, nodata is no
/// data, and a fixed stretch maps them exactly.
#[test]
fn stac_scale_offset_and_nodata_are_applied() {
    let server = FaultServer::start();
    let base = serve_api(&server);
    let mut s = session();
    let id = describe(&mut s, &base);
    // Physical red of s2-32632 at (row r, col c): (1000 + 10r + c) × 1e-4
    // − 0.1 = 0.0001·(10r + c). A fixed 0..0.0255 stretch gives 8-bit
    // 10r + c (×1, rounded) — so the bytes are the raw values minus 1000.
    let request = ImageryRequest {
        stretch: DisplayStretch::Fixed {
            min: 0.0,
            max: 0.0255,
        },
        ..scenes(&["s2-32632"])
    };
    let outcome = add(&mut s, &id, request).unwrap();
    let path = composite_path(&s, &outcome.layer.id);
    // Composite (col, row) lies in scene pixel (col + 1, row + 1): the grid
    // starts at 571 000 E, 5 549 000 N; the scene at 570 000, 5 550 000.
    for (col, row) in [(0usize, 0usize), (3, 2), (8, 10)] {
        let (sc, sr) = (col + 1, row + 1);
        let expected = ((10 * sr + sc) as f64 * 0.0001 / 0.0255 * 255.0).round() as u8;
        assert_eq!(pixel(&path, col, row)[0], expected, "({col}, {row})");
    }
    assert!(
        outcome
            .snapshot
            .transformations
            .iter()
            .any(|t| t.contains("s2-32632 × 0.0001 + -0.1")),
        "{:?}",
        outcome.snapshot.transformations
    );
    // The scene's nodata corner (scene pixel 0,0) is outside this grid; the
    // mixed mosaic's nodata cell is transparent where no other scene has a
    // value.
    let o = add(&mut s, &id, scenes(&["partial", "s2-32633"])).unwrap();
    let path = composite_path(&s, &o.layer.id);
    assert_eq!(pixel(&path, 0, 0), [0, 0, 0, 0], "nodata stays no data");
}

/// The stretch is recorded with the range actually used: fixed as asked,
/// percentile from the composited values.
#[test]
fn stac_fixed_and_percentile_stretch_are_recorded() {
    let server = FaultServer::start();
    let base = serve_api(&server);
    let mut s = session();
    let id = describe(&mut s, &base);
    let fixed = add(
        &mut s,
        &id,
        ImageryRequest {
            stretch: DisplayStretch::Fixed { min: 0.0, max: 0.3 },
            ..scenes(&["s2-32632"])
        },
    )
    .unwrap();
    let imagery = fixed.snapshot.imagery.as_ref().unwrap();
    assert_eq!(
        imagery.stretch,
        DisplayStretch::Fixed { min: 0.0, max: 0.3 }
    );
    assert_eq!(imagery.stretch_applied, [[0.0, 0.3]; 3]);
    let percentile = add(&mut s, &id, scenes(&["s2-32632"])).unwrap();
    let imagery = percentile.snapshot.imagery.as_ref().unwrap();
    assert_eq!(imagery.stretch, DisplayStretch::default());
    // Red physical values in the grid: 0.0001·(10r + c) for scene rows 1–11
    // and columns 1–9, 0.0011..0.0119; 2nd and 98th percentiles lie inside.
    let [lo, hi] = imagery.stretch_applied[0];
    assert!(lo > 0.0011 && lo < 0.003, "{lo}");
    assert!(hi > 0.010 && hi < 0.0119 + 1e-9, "{hi}");
    let text = percentile
        .snapshot
        .transformations
        .iter()
        .find(|t| t.contains("percentile"))
        .unwrap();
    assert!(text.contains(&format!("{lo:.4}")), "{text}");
    // Reproducible: the same plan gives the same composite, byte for byte.
    let again = add(&mut s, &id, scenes(&["s2-32632"])).unwrap();
    assert_eq!(
        std::fs::read(composite_path(&s, &again.layer.id)).unwrap(),
        std::fs::read(composite_path(&s, &percentile.layer.id)).unwrap()
    );
}

/// Without scenes the job searches with the plan's filters and orders the
/// mosaic by its priority, recorded on the snapshot.
#[test]
fn stac_scene_priority_orders_the_mosaic() {
    let server = FaultServer::start();
    let base = serve_api(&server);
    let mut s = session();
    let id = describe(&mut s, &base);
    let order = |s: &mut Session, request: ImageryRequest| -> Vec<String> {
        let o = add(s, &id, request).unwrap();
        let imagery = o.snapshot.imagery.unwrap();
        imagery.scenes.into_iter().map(|x| x.item_id).collect()
    };
    // Least cloud first: partial (2), s2-32632 (5), s2-32633 (12), cloudy (80).
    assert_eq!(
        order(
            &mut s,
            ImageryRequest {
                max_scenes: Some(8),
                ..ImageryRequest::default()
            }
        ),
        ["partial", "s2-32632", "s2-32633", "cloudy"]
    );
    // Newest first: cloudy (08-20), s2-32633 (08-03), s2-32632 (08-01), partial.
    assert_eq!(
        order(
            &mut s,
            ImageryRequest {
                priority: ScenePriority::Newest,
                max_scenes: Some(2),
                ..ImageryRequest::default()
            }
        ),
        ["cloudy", "s2-32633"]
    );
    // max_cloud drops the cloudy scene; one scene by default.
    assert_eq!(
        order(
            &mut s,
            ImageryRequest {
                priority: ScenePriority::Newest,
                max_cloud: Some(20.0),
                ..ImageryRequest::default()
            }
        ),
        ["s2-32633"]
    );
    // The first valid sample wins: newest first, cloudy's red (raw 4000s)
    // shows where both have data.
    let o = add(
        &mut s,
        &id,
        ImageryRequest {
            priority: ScenePriority::Newest,
            max_scenes: Some(2),
            stretch: DisplayStretch::Fixed { min: 0.0, max: 0.5 },
            ..ImageryRequest::default()
        },
    )
    .unwrap();
    let path = composite_path(&s, &o.layer.id);
    let red = pixel(&path, 4, 4)[0];
    // cloudy's red: (4000 + 10·5 + 5)·1e-4 − 0.1 ≈ 0.3055 → 156.
    assert!((150..=160).contains(&red), "{red}");
    assert!(
        o.snapshot.transformations[0].contains("newest first"),
        "{:?}",
        o.snapshot.transformations
    );
    // An area no scene matches adds nothing (no features).
    let p = plan(
        &s,
        &id,
        ImageryRequest {
            max_cloud: Some(1.0),
            ..ImageryRequest::default()
        },
    );
    refused(&mut s, p, "no_features", "nothing was added");
}

/// Cancel on entering each stage: nothing is committed.
#[test]
fn stac_cancel_at_each_stage_adds_nothing() {
    let server = FaultServer::start();
    let base = serve_api(&server);
    let mut s = session();
    let id = describe(&mut s, &base);
    let p = plan(&s, &id, scenes(&["s2-32632"]));
    for stage in p.stages.clone() {
        let before = s.project_json().unwrap();
        let undo = s.undo_label().map(str::to_owned);
        let job: Arc<OnceLock<String>> = Arc::new(OnceLock::new());
        let registry = s.jobs();
        let hook_job = job.clone();
        let options = AcquisitionOptions {
            stage_hook: Some(Arc::new(move |at| {
                if at == stage
                    && let Some(id) = hook_job.get()
                {
                    let _ = registry.cancel(id);
                }
            })),
            ..AcquisitionOptions::default()
        };
        let snapshot = s
            .begin_acquisition(p.clone(), JobRequest::default(), options)
            .unwrap()
            .into_new()
            .unwrap();
        job.set(snapshot.job_id().to_string()).unwrap();
        let result = snapshot
            .prepare()
            .and_then(|prepared| s.commit_acquisition(prepared));
        assert!(
            matches!(result, Err(SessionError::Cancelled)),
            "{stage:?}: {result:?}"
        );
        assert_eq!(last_job(&s).state, JobState::Cancelled, "{stage:?}");
        assert_eq!(s.project_json().unwrap(), before, "{stage:?}");
        assert_eq!(s.undo_label().map(str::to_owned), undo, "{stage:?}");
    }
}

/// A band file whose ETag changes between the probe and the reads fails as
/// changed, and so does a pinned scene whose published identity changed;
/// nothing is published.
#[test]
fn stac_changed_asset_etag_fails_without_publishing() {
    let server = FaultServer::start();
    let base = serve_api(&server);
    let mut s = session();
    let id = describe(&mut s, &base);
    let name = "stac/bands/s2-32632/B04.tif";
    let route = format!("/{name}");
    let mut changed = band(name);
    changed.etag = Some("\"changed\"".into());
    // HEAD refused: the probe is a one-byte range GET (step 0, the old
    // ETag); the window's range read is step 1, another revision.
    server.script(
        &route,
        vec![
            Fault::RefuseHead {
                status: 405,
                then: Box::new(Fault::Ok(band(name))),
            },
            Fault::RefuseHead {
                status: 405,
                then: Box::new(Fault::Ok(changed)),
            },
        ],
    );
    let p = plan(&s, &id, scenes(&["s2-32632"]));
    refused(&mut s, p, "changed", "B04.tif");
    // A scene pinned by a search whose file:size has changed since: refused
    // as changed before any band is read.
    server.set_resource(&route, band(name));
    let search = s
        .catalog_stac_search(carto_catalog::SceneSearchRequest {
            dataset_id: id.clone(),
            area: view(),
            datetime: None,
            max_cloud: None,
            limit: None,
        })
        .unwrap();
    assert!(search.candidates.iter().any(|c| c.item_id == "s2-32632"));
    let pinned = plan(&s, &id, scenes(&["s2-32632"]));
    let selection = pinned
        .service_options
        .as_ref()
        .and_then(|o| o.imagery.as_ref())
        .and_then(|i| i.selection.as_ref());
    assert!(selection.is_some());
    let item = String::from_utf8(doc(&server, "stac/items/s2-32632.json")).unwrap();
    let edited = item.replace("\"file:size\":700", "\"file:size\":701");
    assert_ne!(item, edited, "the fixture declares file:size 700");
    server.set_resource(
        "/stac/api/collections/s2-fixture/items/s2-32632",
        carto_testkit::catalog::server::Resource::new(
            edited.into_bytes(),
            "\"v2\"",
            "application/json",
        ),
    );
    let requests = server.requests().len();
    let diagnostic = refused(&mut s, pinned, "changed", "file:size changed");
    assert!(diagnostic.contains("search again"), "{diagnostic}");
    assert!(
        server.requests()[requests..]
            .iter()
            .all(|r| !r.route.contains("/bands/")),
        "no band was read"
    );
}

