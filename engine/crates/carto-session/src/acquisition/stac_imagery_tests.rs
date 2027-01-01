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
use crate::stac::tests::{AREA, band, doc, serve_api};
use crate::{AreaKind, Bbox, JobState, PlanRequest, ServiceLicence};

/// A lon/lat map viewing the conformance area, empty (so the first layer
/// sets the view).
pub(super) fn session() -> Session {
    let mut s = Session::new("STAC");
    s.set_crs("EPSG:4326").unwrap();
    s.set_view_extent(Bbox::new(AREA[0], AREA[1], AREA[2], AREA[3]))
        .unwrap();
    s.take_change_events();
    s
}

/// Describe the fixture API and record a licence for its dataset.
pub(super) fn describe(s: &mut Session, base: &str) -> String {
    describe_with_storage(s, base, false)
}

fn describe_with_storage(s: &mut Session, base: &str, permits_storage: bool) -> String {
    let d = s.catalog_describe_service(base).unwrap();
    let id = d.datasets[0].id.clone();
    record_licence(s, &id, permits_storage);
    id
}

fn record_licence(s: &mut Session, id: &str, permits_storage: bool) {
    s.set_service_licence(
        id,
        ServiceLicence {
            publication: None,
            name: "CC0-1.0".into(),
            attribution: "Fixture imagery".into(),
            url: None,
            note: None,
            permits_storage,
        },
    )
    .unwrap();
}

pub(super) fn imagery(request: ImageryRequest) -> Option<ServiceOptions> {
    Some(ServiceOptions {
        water: None,
        survey: None,
        overture: None,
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
            area_rule: Default::default(),
            dataset_id: id.into(),
            area: view(),
            clip: true,
            layer_name: Some("Imagery".into()),
            credential: CredentialRef::None,
            zoom: None,
            service_options: imagery(request),
            ogc_imagery: None,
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

pub(super) fn run(
    s: &mut Session,
    plan: AcquisitionPlan,
) -> Result<AcquisitionOutcome, SessionError> {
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

pub(super) fn composite_path(s: &Session, layer: &str) -> std::path::PathBuf {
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
    let dir = tempfile::tempdir().unwrap();
    s.set_job_journal_directory(Some(dir.path().join("jobs")));
    let p = plan(&s, &id, scenes(&["s2-32632"]));
    assert!(
        p.transfer
            .as_ref()
            .is_none_or(|t| t.checkpoint_budget.is_none()),
        "recording a licence without storage permission cannot enable a durable copy"
    );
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
    let status = s.catalog_transfer_status(&p.plan_id).unwrap();
    assert!(status.attempt.is_none() && !status.can_resume);
    let delivery = status.delivery.unwrap();
    assert_eq!(delivery.layer_id, outcome.layer.id);
    assert_eq!(delivery.job_id, outcome.job_id.as_str());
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
    // Offline: only the band assets are AOI windows; the search and item
    // documents, read whole, are a live service's answers.
    for (asset, plan) in snap.resolved_assets.iter().zip(s.asset_plans(snap)) {
        let crate::offline::AssetPlan::Gap(gap) = plan else {
            panic!("{asset:?} is a gap")
        };
        let expected = if asset.location.ends_with(".tif") {
            crate::offline::OfflineGapCode::AoiWindow
        } else {
            crate::offline::OfflineGapCode::LiveService
        };
        assert_eq!(gap.code, expected, "{}", asset.location);
    }
    // Only a window was read: no band asset claims a whole-file SHA-256
    // unless the window read already fetched every byte of it.
    for a in &bands {
        if a.sha256.is_some() {
            assert_eq!(a.bytes, Some(700), "{a:?}");
        }
    }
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
    // The area mapped exactly and grown to whole 1000 m pixels.
    assert_eq!((imagery.grid.width, imagery.grid.height), (8, 10));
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
            publication: None,
            name: "CC0-1.0".into(),
            attribution: "Fixture imagery".into(),
            url: None,
            note: None,
            permits_storage: false,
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
            area_rule: Default::default(),
            dataset_id: id.clone(),
            area: view(),
            clip: true,
            layer_name: Some("Imagery".into()),
            credential: CredentialRef::Profile {
                profile_id: "fixture-stac".into(),
            },
            zoom: None,
            service_options: imagery(scenes(&["signed"])),
            ogc_imagery: None,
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
            area_rule: Default::default(),
            dataset_id: id,
            area: view(),
            clip: true,
            layer_name: Some("Imagery".into()),
            credential: CredentialRef::Profile {
                profile_id: "fixture-stac".into(),
            },
            zoom: None,
            service_options: imagery(scenes(&["signed"])),
            ogc_imagery: None,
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
    for (col, row) in [(0usize, 0usize), (3, 2), (7, 9)] {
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

/// Pause at Verify after all windows reached durable storage but before
/// any layer exists. Drop the reader and look up the ledger independently.
fn pause_windows(s: &mut Session, plan: &AcquisitionPlan) -> String {
    let jobs = s.jobs();
    let key = Arc::new(OnceLock::<String>::new());
    let hook = key.clone();
    let options = AcquisitionOptions {
        stage_hook: Some(Arc::new(move |stage| {
            if stage == Stage::Verify {
                assert!(jobs.cancel(hook.get().unwrap()).unwrap());
            }
        })),
        ..Default::default()
    };
    let initial = s
        .begin_acquisition(plan.clone(), JobRequest::default(), options)
        .unwrap()
        .into_new()
        .unwrap();
    key.set(initial.job_id().to_string()).unwrap();
    assert!(matches!(initial.prepare(), Err(SessionError::Cancelled)));
    let status = s.catalog_transfer_status(&plan.plan_id).unwrap();
    assert!(status.can_resume && status.delivery.is_none());
    assert!(s.list_layers().is_empty());
    let attempt = status.attempt.unwrap();
    assert_eq!(&attempt.job_id, key.get().unwrap());
    assert_eq!(attempt.usage.checkpoint_bytes, 3 * 700);
    attempt.job_id
}

#[test]
fn fresh_add_after_storage_revocation_outranks_an_old_pause() {
    let server = FaultServer::start();
    let base = serve_api(&server);
    let mut s = session();
    let id = describe_with_storage(&mut s, &base, true);
    let dir = tempfile::tempdir().unwrap();
    s.set_job_journal_directory(Some(dir.path().join("jobs")));
    let p = plan(&s, &id, scenes(&["s2-32632"]));
    let prior = pause_windows(&mut s, &p);
    record_licence(&mut s, &id, false);
    let fresh = plan(&s, &id, scenes(&["s2-32632"]));
    assert_eq!(fresh.plan_id, p.plan_id);
    assert!(fresh.transfer.as_ref().unwrap().checkpoint_budget.is_none());
    assert!(
        s.resume_acquisition(fresh.clone(), &prior, Default::default())
            .is_err()
    );
    let outcome = run(&mut s, fresh).unwrap();
    assert_ne!(outcome.job_id.as_str(), prior);
    let status = s.catalog_transfer_status(&p.plan_id).unwrap();
    assert!(status.attempt.is_none() && !status.can_resume);
    let delivery = status.delivery.unwrap();
    assert_eq!(delivery.layer_id, outcome.layer.id);
    assert_eq!(delivery.job_id, outcome.job_id.as_str());
    s.undo().unwrap();
    let stale = s.catalog_transfer_status(&p.plan_id).unwrap();
    assert!(stale.delivery.is_none() && !stale.can_resume);
    assert_eq!(stale.attempt.unwrap().job_id, prior);
}

#[test]
fn cog_interruption_keeps_progress_and_fetches_only_unfinished_windows() {
    let server = FaultServer::start();
    let base = serve_api(&server);
    let mut s = session();
    let id = describe_with_storage(&mut s, &base, true);
    let dir = tempfile::tempdir().unwrap();
    s.set_job_journal_directory(Some(dir.path().join("jobs")));
    let p = plan(&s, &id, scenes(&["s2-32632"]));
    let green = SUBJECT_BANDS[1];
    server.script(green, vec![Fault::Reset]);
    assert!(run(&mut s, p.clone()).is_err());
    let progress = last_job(&s).progress.unwrap();
    assert_eq!(progress.stage, "download");
    assert_eq!(progress.done, 700);
    let paused = s.catalog_transfer_status(&p.plan_id).unwrap();
    assert!(paused.can_resume && paused.delivery.is_none());
    let prior = paused.attempt.unwrap();
    assert_eq!(prior.usage.checkpoint_bytes, progress.done);
    assert!(prior.usage.staged_bytes > 0);
    server.set_resource(green, band(&green[1..]));
    let start = server.requests().len();
    s.resume_acquisition(p.clone(), &prior.job_id, Default::default())
        .unwrap();
    let done = s.catalog_transfer_status(&p.plan_id).unwrap();
    assert_eq!(done.attempt.unwrap().usage.reused_bytes, 700);
    let requests = server.requests();
    let bands = requests[start..]
        .iter()
        .filter(|r| r.method == "GET" && r.route.ends_with(".tif"))
        .map(|r| r.route.as_str())
        .collect::<Vec<_>>();
    assert_eq!(bands, SUBJECT_BANDS[1..]);
}

#[test]
fn changed_live_collection_terms_or_item_membership_refuse_before_band_reads() {
    for change_terms in [false, true] {
        let server = FaultServer::start();
        let base = serve_api(&server);
        let mut s = session();
        let id = describe_with_storage(&mut s, &base, true);
        let p = plan(&s, &id, scenes(&["s2-32632"]));
        let (file, route, key, code, reason) = if change_terms {
            (
                "stac/api/collection-s2.json",
                "/stac/api/collections/s2-fixture",
                "license",
                "changed",
                "collection changed",
            )
        } else {
            (
                "stac/items/s2-32632.json",
                "/stac/api/collections/s2-fixture/items/s2-32632",
                "collection",
                "verify",
                "different collection",
            )
        };
        let mut document: serde_json::Value = serde_json::from_slice(&doc(&server, file)).unwrap();
        document[key] = "unexpected".into();
        server.set_resource(
            route,
            carto_testkit::catalog::server::Resource::new(
                serde_json::to_vec(&document).unwrap(),
                "\"new\"",
                "application/json",
            ),
        );
        refused(&mut s, p, code, reason);
        assert!(server.requests_for(SUBJECT_BANDS[0]).is_empty());
    }
}

#[test]
fn licence_replaced_after_untracked_prepare_prevents_publication() {
    let server = FaultServer::start();
    let base = serve_api(&server);
    let mut s = session();
    let id = describe(&mut s, &base);
    let p = plan(&s, &id, scenes(&["s2-32632"]));
    let before = s.project_json().unwrap();
    let prepared = s
        .begin_acquisition(p, JobRequest::default(), Default::default())
        .unwrap()
        .into_new()
        .unwrap()
        .prepare()
        .unwrap();
    let count = server.requests().len();
    s.set_service_licence(
        &id,
        ServiceLicence {
            publication: None,
            name: "Replacement terms".into(),
            attribution: "New credit".into(),
            url: None,
            note: None,
            permits_storage: false,
        },
    )
    .unwrap();
    assert!(s.commit_acquisition(prepared).is_err());
    assert_eq!(s.project_json().unwrap(), before);
    assert_eq!(server.requests().len(), count);
}

#[test]
fn untracked_band_probe_and_head_fallback_stay_on_the_reviewed_origin() {
    for fallback in [false, true] {
        let server = FaultServer::start();
        let other = FaultServer::start();
        let base = serve_api(&server);
        let mut s = session();
        let id = describe(&mut s, &base);
        let p = plan(&s, &id, scenes(&["s2-32632"]));
        let redirect = Fault::Redirect {
            code: 307,
            location: other.url("/unreviewed"),
        };
        let fault = if fallback {
            Fault::RefuseHead {
                status: 405,
                then: Box::new(redirect),
            }
        } else {
            redirect
        };
        server.script(SUBJECT_BANDS[0], vec![fault]);
        refused(&mut s, p, "transport", "another host");
        let sent = server.requests_for(SUBJECT_BANDS[0]);
        assert_eq!(sent[0].method, "HEAD");
        assert_eq!(sent.len(), if fallback { 2 } else { 1 });
        if fallback {
            assert_eq!(sent[1].method, "GET");
            assert_eq!(sent[1].headers["range"], "bytes=0-0");
        }
        assert!(other.requests().is_empty());
    }
}

#[test]
fn stac_failed_page_keeps_picker_results_but_cannot_authorize_automatic_selection() {
    let server = FaultServer::start();
    let base = serve_api(&server);
    let mut s = session();
    let id = describe(&mut s, &base);
    server.script(
        "/stac/api/search?page=2",
        vec![Fault::Status {
            code: 401,
            body: vec![],
            headers: vec![],
        }],
    );
    let search = s
        .catalog_stac_search(carto_catalog::SceneSearchRequest {
            dataset_id: id.clone(),
            area: view(),
            datetime: None,
            max_cloud: None,
            limit: None,
        })
        .unwrap();
    assert!(!search.candidates.is_empty());
    assert!(search.truncated.as_deref().unwrap().contains("Page 2"));
    let p = plan(&s, &id, ImageryRequest::default());
    refused(&mut s, p.clone(), "auth_required", "sign-in required");

    // An unusable next link also leaves the ranking incomplete.
    server.set_resource(
        &crate::stac::tests::search_route(&server, AREA, None),
        carto_testkit::catalog::server::Resource::new(
            doc(&server, "stac/api/search-malformed-next.json"),
            "\"partial\"",
            "application/json",
        ),
    );
    refused(&mut s, p, "verify", "incomplete");
    assert!(server.requests().iter().all(|r| !r.route.ends_with(".tif")));
}

#[test]
fn stac_dates_survive_unfiltered_pages_and_guard_explicit_reads() {
    use carto_testkit::catalog::server::Resource;
    let server = FaultServer::start();
    let base = serve_api(&server);
    let mut s = session();
    let id = describe(&mut s, &base);
    let july = "2026-07-01T00:00:00Z/2026-07-31T23:59:59Z";
    // All of page one and the first scene on page two fall outside July.
    // Check the publisher's count before filtering, and keep paging even if
    // a whole page is discarded.
    server.set_resource(
        &crate::stac::tests::search_route(&server, AREA, Some(july)),
        Resource::new(
            doc(&server, "stac/api/search-page-1.json"),
            "\"mixed\"",
            "application/json",
        ),
    );
    let result = s
        .catalog_stac_search(carto_catalog::SceneSearchRequest {
            dataset_id: id.clone(),
            area: view(),
            datetime: Some(july.into()),
            max_cloud: None,
            limit: None,
        })
        .unwrap();
    assert_eq!((result.requests, result.matched), (2, Some(4)));
    assert_eq!(result.truncated, None);
    assert_eq!(result.candidates.len(), 1);
    assert_eq!(result.candidates[0].item_id, "partial");
    let request = ImageryRequest {
        datetime: Some(july.into()),
        priority: ScenePriority::Newest,
        ..Default::default()
    };
    let p = plan(
        &s,
        &id,
        ImageryRequest {
            scenes: vec!["s2-32632".into()],
            ..request.clone()
        },
    );
    refused(&mut s, p, "verify", "date filter");
    assert!(server.requests().iter().all(|r| !r.route.ends_with(".tif")));
    let outcome = add(&mut s, &id, request).unwrap();
    let scenes = outcome.snapshot.imagery.unwrap().scenes;
    assert_eq!(scenes.len(), 1);
    assert_eq!(scenes[0].item_id, "partial");
}

#[test]
fn stac_incomplete_pages_preserve_earlier_results_only_for_review() {
    use carto_testkit::catalog::server::Resource;
    let server = FaultServer::start();
    let base = serve_api(&server);
    let mut s = session();
    let id = describe(&mut s, &base);
    for (body, reason) in [
        (r#"{"type":"FeatureCollection"}"#, "Page 2"),
        (r#"{"features":[null]}"#, "Page 2"),
        (r#"{"features":[],"numberReturned":2}"#, "Page 2"),
        (r#"{"features":[]}"#, "4"),
    ] {
        server.set_resource(
            "/stac/api/search?page=2",
            Resource::new(
                body.as_bytes().to_vec(),
                "\"incomplete\"",
                "application/json",
            ),
        );
        let search = s
            .catalog_stac_search(carto_catalog::SceneSearchRequest {
                dataset_id: id.clone(),
                area: view(),
                datetime: None,
                max_cloud: None,
                limit: None,
            })
            .unwrap();
        assert_eq!(search.candidates.len(), 2);
        assert!(
            search
                .truncated
                .as_deref()
                .is_some_and(|msg| msg.contains(reason)),
            "{:?}",
            search.truncated
        );
        assert_eq!(search.requests, 2);
    }
    let p = plan(&s, &id, ImageryRequest::default());
    refused(&mut s, p, "verify", "incomplete");
    assert!(server.requests().iter().all(|r| !r.route.ends_with(".tif")));
}

#[test]
fn stac_overlapping_pages_must_account_for_every_distinct_match_before_auto_add() {
    use carto_testkit::catalog::server::Resource;

    let server = FaultServer::start();
    let base = serve_api(&server);
    let mut s = session();
    let id = describe(&mut s, &base);
    let first: serde_json::Value =
        serde_json::from_slice(&doc(&server, "stac/api/search-page-1.json")).unwrap();
    let second: serde_json::Value =
        serde_json::from_slice(&doc(&server, "stac/api/search-page-2.json")).unwrap();
    let search = |s: &mut Session, page: &serde_json::Value| {
        server.set_resource(
            "/stac/api/search?page=2",
            Resource::new(
                serde_json::to_vec(page).unwrap(),
                "\"overlap\"",
                "application/json",
            ),
        );
        s.catalog_stac_search(carto_catalog::SceneSearchRequest {
            dataset_id: id.clone(),
            area: view(),
            datetime: None,
            max_cloud: None,
            limit: None,
        })
        .unwrap()
    };

    // Four returned rows but only three scenes. The picker remains usable
    // for explicit review without silently selecting from a partial set.
    let mut repeated = second.clone();
    repeated["features"][1] = first["features"][0].clone();
    let result = search(&mut s, &repeated);
    assert_eq!(
        (result.requests, result.matched, result.candidates.len()),
        (2, Some(4), 3)
    );
    assert!(
        result
            .truncated
            .as_deref()
            .is_some_and(|why| why.contains("3 distinct"))
    );
    let p = plan(&s, &id, ImageryRequest::default());
    refused(&mut s, p, "verify", "incomplete");
    assert!(server.requests().iter().all(|r| !r.route.ends_with(".tif")));

    let mut changed = second.clone();
    changed["numberMatched"] = 5.into();
    let result = search(&mut s, &changed);
    assert_eq!(result.candidates.len(), 2);
    assert!(
        result
            .truncated
            .as_deref()
            .is_some_and(|why| why.contains("changed"))
    );

    changed["numberMatched"] = 4.into();
    changed["context"] = serde_json::json!({"matched":5});
    assert!(search(&mut s, &changed).truncated.is_some());
    changed["numberMatched"] = (-1).into();
    changed["context"] = serde_json::json!({"matched":4});
    assert!(search(&mut s, &changed).truncated.is_some());

    // A repeated boundary scene is fine if all four matches are present.
    let mut complete = second;
    complete["features"]
        .as_array_mut()
        .unwrap()
        .insert(0, first["features"][1].clone());
    complete["numberReturned"] = 3.into();
    let result = search(&mut s, &complete);
    assert_eq!(result.candidates.len(), 4);
    assert_eq!(result.truncated, None);

    // An anonymous extra item cannot win automatic selection even when
    // the advertised number of identified scenes is present.
    complete["features"][0]
        .as_object_mut()
        .unwrap()
        .remove("id");
    let result = search(&mut s, &complete);
    assert_eq!(result.candidates.len(), 2);
    assert!(result.truncated.as_deref().unwrap().contains("incomplete"));
    let p = plan(&s, &id, ImageryRequest::default());
    refused(&mut s, p, "verify", "no usable ID");
    assert!(server.requests().iter().all(|r| !r.route.ends_with(".tif")));
}

#[test]
fn partial_stac_documents_cannot_authorize_band_reads() {
    let server = FaultServer::start();
    let base = serve_api(&server);
    let mut s = session();
    let id = describe_with_storage(&mut s, &base, true);
    let p = plan(&s, &id, scenes(&["s2-32632"]));
    server.script(
        "/stac/api/collections/s2-fixture/items/s2-32632",
        vec![Fault::Status {
            code: 206,
            body: doc(&server, "stac/items/s2-32632.json"),
            headers: vec![],
        }],
    );
    refused(&mut s, p, "verify", "partial STAC");
    assert!(server.requests_for(SUBJECT_BANDS[0]).is_empty());
}

#[test]
fn reviewed_cog_resume_rechecks_windows_and_meters_metadata_and_probes() {
    let server = FaultServer::start();
    let base = serve_api(&server);
    let mut s = session();
    let id = describe_with_storage(&mut s, &base, true);
    let dir = tempfile::tempdir().unwrap();
    s.set_job_journal_directory(Some(dir.path().join("jobs")));
    let p = plan(&s, &id, scenes(&["s2-32632"]));
    let first = SUBJECT_BANDS[0];
    server.set_resource(first, band(&first[1..]).without_content_length());
    let start = server.requests().len();
    let prior = pause_windows(&mut s, &p);
    let at_resume = server.requests().len();
    let outcome = s
        .resume_acquisition(p.clone(), &prior, Default::default())
        .unwrap();
    assert!(server.wait_idle(std::time::Duration::from_secs(2)));
    let all = server.requests();
    let initial = &all[start..at_resume];
    let resumed = &all[at_resume..];
    // Each band gets a fresh HEAD, but only the length-less one needs
    // another GET and even that asks for exactly one byte.
    for route in SUBJECT_BANDS {
        assert!(
            resumed
                .iter()
                .any(|r| r.route == route && r.method == "HEAD")
        );
        let get = initial
            .iter()
            .find(|r| {
                r.route == route && r.headers.get("range").is_some_and(|h| h == "bytes=0-699")
            })
            .unwrap();
        assert_eq!(get.status, Some(206));
        assert_eq!(get.headers.get("if-match"), band(&route[1..]).etag.as_ref());
    }
    let rechecks = resumed
        .iter()
        .filter(|r| r.route.ends_with(".tif") && r.method == "GET")
        .collect::<Vec<_>>();
    assert_eq!(rechecks.len(), 1);
    assert_eq!(rechecks[0].route, first);
    assert_eq!(rechecks[0].headers["range"], "bytes=0-0");
    assert_eq!(
        rechecks[0].headers.get("if-match"),
        band(&first[1..]).etag.as_ref()
    );
    let status = s.catalog_transfer_status(&p.plan_id).unwrap();
    assert_eq!(status.delivery.unwrap().layer_id, outcome.layer.id);
    let usage = status.attempt.unwrap().usage;
    let measured = &all[start..];
    let bytes = measured
        .iter()
        .map(|r| r.sent_body_bytes as u64)
        .sum::<u64>();
    assert_eq!(usage.requests, measured.len() as u64);
    assert_eq!(usage.observed_body_bytes, bytes);
    assert_eq!(usage.reserved_body_bytes, bytes);
    assert_eq!(usage.reused_bytes, 3 * 700);
    assert_eq!(usage.checkpoint_bytes, 0);
    assert!(usage.metadata_bytes >= bytes - 3 * 700 - 2);
    let path = composite_path(&s, &outcome.layer.id);
    assert_eq!(
        usage.final_disk_bytes,
        Some(std::fs::metadata(path).unwrap().len())
    );
}

#[test]
fn cog_resume_after_reopen_accepts_only_the_same_freshly_recorded_grant() {
    let server = FaultServer::start();
    let base = serve_api(&server);
    let mut s = session();
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("map.bcarto");
    let journal = dir.path().join("jobs");
    s.save_package(&package).unwrap();
    s.set_job_journal_directory(Some(journal.clone()));
    // Reproduce a prior process's catalog without depending on wall-clock
    // midnight. All provider bytes and HTTP validators remain identical.
    let mut service = s.catalog_describe_service(&base).unwrap();
    let id = service.datasets[0].id.clone();
    let old = "2001-01-01";
    let licence = ServiceLicence {
        publication: None,
        name: "CC0-1.0".into(),
        attribution: "Fixture imagery".into(),
        url: None,
        note: Some("Credit entered in 2001-01-01".into()),
        permits_storage: true,
    };
    let mut descriptor = s.set_service_licence(&id, licence.clone()).unwrap();
    descriptor.release.date = Some(old.into());
    descriptor.release.verified_on = Some(old.into());
    descriptor.release.note = Some(format!(
        "a live catalog has no release: the collection document read on {old}; each \
         composite records the items and assets it read"
    ));
    descriptor.licence.checked_on = Some(old.into());
    descriptor.licence.note = Some(format!(
        "Credit entered in 2001-01-01; entered by the user on {old}"
    ));
    service.retrieved_on = old.into();
    service.datasets[0] = descriptor;
    s.catalog_add_service(service).unwrap();
    let p = plan(&s, &id, scenes(&["s2-32632"]));
    let prior = pause_windows(&mut s, &p);
    drop(s);
    let mut reopened = Session::open_package(&package).unwrap();
    reopened.set_job_journal_directory(Some(journal));
    reopened.catalog_describe_service(&base).unwrap();
    let count = server.requests().len();
    for changed in [
        ServiceLicence {
            permits_storage: false,
            ..licence.clone()
        },
        ServiceLicence {
            note: Some("Credit entered in 2002-01-01".into()),
            ..licence.clone()
        },
        ServiceLicence {
            name: "other terms".into(),
            ..licence.clone()
        },
    ] {
        reopened.set_service_licence(&id, changed).unwrap();
        assert!(
            reopened
                .begin_acquisition_resume(p.clone(), &prior, Default::default())
                .is_err()
        );
    }
    let current = reopened.set_service_licence(&id, licence).unwrap();
    let mut altered = p.clone();
    altered.release.note = Some("different release".into());
    assert!(
        reopened
            .begin_acquisition_resume(altered, &prior, Default::default())
            .is_err()
    );
    assert_eq!(server.requests().len(), count);
    let outcome = reopened
        .resume_acquisition(p.clone(), &prior, Default::default())
        .unwrap();
    assert_eq!(outcome.snapshot.release, current.release);
    assert_eq!(outcome.snapshot.licence, current.licence);
    let status = reopened.catalog_transfer_status(&p.plan_id).unwrap();
    assert_eq!(status.attempt.unwrap().usage.reused_bytes, 3 * 700);
}

#[test]
fn cog_resume_refuses_missing_or_changed_validators_and_a_changed_scene() {
    for change in ["missing", "revision", "size", "scene"] {
        let server = FaultServer::start();
        let base = serve_api(&server);
        let mut s = session();
        let id = describe_with_storage(&mut s, &base, true);
        let dir = tempfile::tempdir().unwrap();
        s.set_job_journal_directory(Some(dir.path().join("jobs")));
        let p = plan(&s, &id, scenes(&["s2-32632"]));
        let prior = pause_windows(&mut s, &p);
        let route = SUBJECT_BANDS[0];
        let mut resource = band(&route[1..]);
        match change {
            "missing" => resource.etag = None,
            "revision" => resource.etag = Some("\"v2\"".into()),
            "size" => Arc::make_mut(&mut resource.bytes).push(0),
            "scene" => {
                let item = String::from_utf8(doc(&server, "stac/items/s2-32632.json")).unwrap();
                let edited = item.replace("\"file:size\":700", "\"file:size\":701");
                assert_ne!(edited, item);
                server.set_resource(
                    "/stac/api/collections/s2-fixture/items/s2-32632",
                    carto_testkit::catalog::server::Resource::new(
                        edited.into_bytes(),
                        "\"v2\"",
                        "application/json",
                    ),
                );
            }
            _ => unreachable!(),
        }
        server.set_resource(route, resource);
        let start = server.requests().len();
        assert!(
            s.resume_acquisition(p.clone(), &prior, Default::default())
                .is_err(),
            "{change}"
        );
        let status = s.catalog_transfer_status(&p.plan_id).unwrap();
        assert!(status.delivery.is_none());
        assert_eq!(status.attempt.unwrap().usage.reused_bytes, 0);
        assert!(s.list_layers().is_empty());
        assert!(
            server.requests()[start..]
                .iter()
                .all(|r| !r.route.ends_with(".tif") || r.method == "HEAD")
        );
    }
}

#[test]
fn cog_refuses_a_server_ignoring_range_even_when_the_file_fits() {
    let server = FaultServer::start();
    let base = serve_api(&server);
    let mut s = session();
    let id = describe_with_storage(&mut s, &base, true);
    let dir = tempfile::tempdir().unwrap();
    s.set_job_journal_directory(Some(dir.path().join("jobs")));
    let route = SUBJECT_BANDS[0];
    let file = band(&route[1..]);
    server.script(
        route,
        vec![Fault::Status {
            code: 200,
            body: file.bytes.as_ref().clone(),
            headers: vec![("ETag".into(), file.etag.unwrap())],
        }],
    );
    let p = plan(&s, &id, scenes(&["s2-32632"]));
    assert!(run(&mut s, p.clone()).is_err());
    let status = s.catalog_transfer_status(&p.plan_id).unwrap();
    assert_eq!(status.attempt.unwrap().usage.checkpoint_bytes, 0);
    let requests = server.requests_for(route);
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].method, "HEAD");
    assert_eq!(requests[1].headers["range"], "bytes=0-699");
    assert!(s.list_layers().is_empty());
}

/// Seed only the session's private evidence for loopback. The real preview
/// reader requires the approved Collection 1 HTTPS paths even under test.
fn reviewed_scene(s: &mut Session, server: &FaultServer, id: &str) -> AcquisitionPlan {
    s.catalog_stac_search(carto_catalog::SceneSearchRequest {
        dataset_id: id.into(),
        area: view(),
        datetime: None,
        max_cloud: None,
        limit: None,
    })
    .unwrap();
    let other = plan(s, id, scenes(&["s2-32633"]));
    let keys = SUBJECT_BANDS.map(|route| {
        let file = band(&route[1..]);
        stac_imagery::preview_key(
            &server.url(route),
            file.etag.as_deref().unwrap(),
            file.bytes.len() as u64,
        )
    });
    s.scene_searches
        .get_mut(id)
        .unwrap()
        .previews
        .insert("s2-32632".into(), keys);
    assert_eq!(plan(s, id, scenes(&["s2-32633"])), other);
    assert!(
        !serde_json::to_string(&other)
            .unwrap()
            .contains("preview_keys")
    );
    let reviewed = plan(s, id, scenes(&["s2-32632"]));
    let json = serde_json::to_string(&reviewed).unwrap();
    assert!(json.contains("preview_keys"));
    let decoded: AcquisitionPlan = serde_json::from_str(&json).unwrap();
    assert_eq!(decoded.expected_id(), reviewed.plan_id);
    decoded
}

#[test]
fn stac_preview_refuses_replaced_rgb_at_the_same_url_before_reading_its_window() {
    let server = FaultServer::start();
    let base = serve_api(&server);
    let mut s = session();
    let id = describe(&mut s, &base);
    let p = reviewed_scene(&mut s, &server, &id);
    let route = SUBJECT_BANDS[0];
    for change in ["size", "missing", "etag"] {
        let mut replacement = band(&route[1..]);
        match change {
            "size" => Arc::make_mut(&mut replacement.bytes).push(0),
            "missing" => replacement.etag = None,
            "etag" => {
                Arc::make_mut(&mut replacement.bytes)[650] ^= 1;
                replacement.etag = Some("\"ab12\"".into());
            }
            _ => unreachable!(),
        }
        server.set_resource(route, replacement);
        refused(&mut s, p.clone(), "changed", "preview the bands again");
    }
    let probes = server.requests_for(route);
    assert_eq!(probes.len(), 3);
    assert!(probes.iter().all(|r| r.method == "HEAD"));
    assert!(server.requests_for(SUBJECT_BANDS[1]).is_empty());
    server.set_resource(route, band(&route[1..]));
    run(&mut s, p).unwrap();
}

#[test]
fn stac_preview_is_session_evidence_rechecked_before_begin_and_publication() {
    let server = FaultServer::start();
    let base = serve_api(&server);
    let mut s = session();
    let id = describe(&mut s, &base);
    let p = reviewed_scene(&mut s, &server, &id);
    let count = server.requests().len();
    for remove in [false, true] {
        let mut edited = p.clone();
        let imagery = edited
            .service_options
            .as_mut()
            .unwrap()
            .imagery
            .as_mut()
            .unwrap();
        if remove {
            imagery.selection = None;
        } else {
            let keys = &mut imagery.selection.as_mut().unwrap().preview_keys;
            keys.get_mut("s2-32632").unwrap()[1] = "0".repeat(64);
        }
        edited.plan_id = edited.expected_id();
        assert!(run(&mut s, edited).is_err());
    }
    assert_eq!(server.requests().len(), count);
    let prepared = s
        .begin_acquisition(p.clone(), JobRequest::default(), Default::default())
        .unwrap()
        .into_new()
        .unwrap()
        .prepare()
        .unwrap();
    let identical = s.scene_searches[&id].search.clone();
    s.catalog_add_scene_search(identical);
    assert!(s.commit_acquisition(prepared).is_err());
    assert!(s.list_layers().is_empty());
    let count = server.requests().len();
    assert!(run(&mut s, p).is_err());
    assert_eq!(server.requests().len(), count);
}

#[test]
fn stac_preview_resume_requires_matching_fresh_review_after_reopen() {
    let server = FaultServer::start();
    let base = serve_api(&server);
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("preview.bcarto");
    let journal = dir.path().join("jobs");
    let mut s = session();
    s.save_package(&package).unwrap();
    s.set_job_journal_directory(Some(journal.clone()));
    let id = describe_with_storage(&mut s, &base, true);
    let p = reviewed_scene(&mut s, &server, &id);
    let prior = pause_windows(&mut s, &p);
    drop(s);
    let mut reopened = Session::open_package(&package).unwrap();
    reopened.set_job_journal_directory(Some(journal));
    assert_eq!(describe_with_storage(&mut reopened, &base, true), id);
    let count = server.requests().len();
    assert!(
        reopened
            .begin_acquisition_resume(p.clone(), &prior, Default::default())
            .is_err()
    );
    assert_eq!(server.requests().len(), count);
    assert_eq!(
        reviewed_scene(&mut reopened, &server, &id).plan_id,
        p.plan_id
    );
    reopened
        .resume_acquisition(p.clone(), &prior, Default::default())
        .unwrap();
    let status = reopened.catalog_transfer_status(&p.plan_id).unwrap();
    assert_eq!(status.attempt.unwrap().usage.reused_bytes, 3 * 700);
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

/// The composite is a package file: rendered before the first save (from
/// the store), saved, and Undo removing the layer and the file leaving the
/// next save. Then the first session is dropped, so its store and the copy
/// it registered are gone, and the package is reopened with the server gone
/// and rendered from the reopened document's own copy.
#[test]
fn stac_composite_save_reopen_render_and_undo() {
    let server = FaultServer::start();
    let base = serve_api(&server);
    let mut s = session();
    let id = describe(&mut s, &base);
    // A stretch no other test in this binary uses: the managed-raster
    // registry (`carto_data::xyz::MANAGED_RASTERS`) is process-wide and
    // keyed by `assets/rasters/<sha256>.tif`, so a composite another test
    // also produces could resolve to that test's live copy under a
    // multithreaded `cargo test` and break the path assertions below.
    let request = ImageryRequest {
        stretch: DisplayStretch::Fixed {
            min: 0.0,
            max: 0.0257,
        },
        ..scenes(&["s2-32632"])
    };
    let outcome = add(&mut s, &id, request).unwrap();
    let opaque = |png: &[u8]| -> usize {
        let decoder = png::Decoder::new(std::io::Cursor::new(png));
        let mut reader = decoder.read_info().unwrap();
        let mut buf = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut buf).unwrap();
        let bytes = &buf[..info.buffer_size()];
        let step = info.color_type.samples();
        // Pixels the composite painted: not the white paper.
        bytes
            .chunks(step)
            .filter(|p| (p[0], p[1], p[2]) != (255, 255, 255))
            .count()
    };
    // Unsaved: rendered from the session's store.
    let before = s.render_png(64, 64).unwrap();
    assert!(opaque(&before) > 100, "the composite renders before saving");
    let layer = s.project.layer(outcome.layer.id.parse().unwrap()).unwrap();
    let managed = layer_managed(layer);
    // The copy the session's store holds (and registered).
    let first_copy = {
        let leases = s.terrain_assets.require(std::slice::from_ref(&managed));
        leases.unwrap()[0].path().to_path_buf()
    };
    assert_eq!(
        composite_path(&s, &outcome.layer.id),
        first_copy,
        "unsaved, the composite resolves to the session's store"
    );
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("imagery.bcarto");
    s.save_package(&package).unwrap();
    let saved = package.join(&managed.path);
    assert!(saved.is_file(), "{}", saved.display());
    assert_eq!(
        crate::acquisition::sha256_file(&saved).unwrap(),
        managed.sha256
    );
    // Undo removes the layer; the next save drops the file.
    s.undo().unwrap();
    assert!(s.project.layers.is_empty());
    let again = dir.path().join("undone.bcarto");
    s.save_package(&again).unwrap();
    assert!(!again.join(&managed.path).exists());
    s.redo().unwrap();
    let third = dir.path().join("redone.bcarto");
    s.save_package(&third).unwrap();
    assert!(third.join(&managed.path).is_file(), "redo keeps the file");
    // Gone with the first session: its store, and so the copy it
    // registered, which the reopened document must not depend on.
    drop(s);
    assert!(
        !first_copy.exists(),
        "the first session's copy outlived it: {}",
        first_copy.display()
    );
    drop(server);
    let reopened = Session::open_package(&package).unwrap();
    let layers = reopened.list_layers();
    assert_eq!(layers.len(), 1);
    assert_eq!(layers[0].kind, "raster");
    let source = reopened.layer_source(&layers[0].id).unwrap().unwrap();
    assert_eq!(source.snapshot, outcome.snapshot);
    // The reopened document resolves its own copy: the one its store
    // imported from the package, or the package's file.
    let resolved = composite_path(&reopened, &layers[0].id);
    let own_copy = reopened
        .terrain_assets
        .require(std::slice::from_ref(&managed))
        .expect("the reopened store imported the composite")[0]
        .path()
        .to_path_buf();
    let package_copy = std::fs::canonicalize(&package).unwrap().join(&managed.path);
    assert!(
        resolved == own_copy || resolved == package_copy,
        "the reopened composite resolves to {}, not to the reopened store's copy ({}) or the \
         package's ({})",
        resolved.display(),
        own_copy.display(),
        package_copy.display()
    );
    let after = reopened.render_png(64, 64).unwrap();
    assert!(
        opaque(&after) > 100,
        "the composite renders after reopening"
    );
    assert!(reopened.offline_readiness(None).unwrap().ready);
}

fn layer_managed(layer: &carto_core::Layer) -> carto_core::terrain::ManagedTerrainFile {
    let LayerKind::Raster { source, .. } = &layer.kind else {
        panic!("a raster layer")
    };
    source.managed_file().cloned().expect("a managed raster")
}

// --- Conformance --------------------------------------------------------

/// The #335 suite over a real `Session` and the fixture STAC API.
struct Subject {
    session: Session,
    plan: Option<AcquisitionPlan>,
    base: Option<String>,
    prepared: Option<PreparedAcquisition>,
    reached: Arc<Mutex<Vec<String>>>,
}

impl Subject {
    fn new() -> Self {
        let session = session();
        // Every case carries FIXTURE_CREDENTIAL_REF: resolved to
        // fixture_secret, sent as a bearer token to the band host only.
        let store = crate::MemoryCredentialStore::default();
        store
            .set(
                crate::ConnectionProfile {
                    profile_id: conformance::FIXTURE_CREDENTIAL_REF.into(),
                    provider_profile: "fixture-stac".into(),
                },
                crate::Secret::new(conformance::fixture_secret(
                    conformance::FIXTURE_CREDENTIAL_REF,
                ))
                .unwrap(),
            )
            .unwrap();
        let mut session = session;
        session.set_credential_store(Some(Arc::new(store)));
        Subject {
            session,
            plan: None,
            base: None,
            prepared: None,
            reached: Arc::new(Mutex::new(Vec::new())),
        }
    }
}

/// The band routes of `s2-32632` the job downloads, in order.
const SUBJECT_BANDS: [&str; 3] = [
    "/stac/bands/s2-32632/B04.tif",
    "/stac/bands/s2-32632/B03.tif",
    "/stac/bands/s2-32632/B02.tif",
];

impl ConformanceSubject for Subject {
    // An approved band host may redirect within its own origin. A new
    // origin needs fresh review, even if the server presents it as a CDN.
    // The suite verifies the first hop, zero requests to the second
    // origin, and no publication after refusal.
    fn same_origin_redirects_only(&self) -> bool {
        true
    }

    fn stage_names(&self) -> Vec<String> {
        [
            "resolve_release",
            "download",
            "verify",
            "clip_write",
            "add_layer",
        ]
        .map(String::from)
        .to_vec()
    }

    fn install(&mut self, server: &FaultServer) -> InstalledRoutes {
        let base = serve_api(server);
        self.base = Some(base);
        InstalledRoutes {
            pages: Vec::new(),
            assets: SUBJECT_BANDS.iter().map(|r| r.to_string()).collect(),
            metadata: vec![
                "/stac/api".into(),
                "/stac/api/collections/s2-fixture".into(),
                "/stac/api/collections/s2-fixture/items/s2-32632".into(),
            ],
        }
    }

    fn prepare(&mut self, case: &Case) -> Result<PlanFacts, Refusal> {
        // The descriptor is the one describe made, replayed from the fixture
        // documents here (prepare must send nothing).
        let base = self.base.clone().expect("installed");
        let mut description = describe_from_fixtures(&base);
        let d = &mut description.datasets[0];
        d.detail = Some(case.requested_detail.clone());
        d.credential = carto_catalog::CredentialNeed::ApiKey {
            provider_profile: "fixture-stac".into(),
        };
        d.licence.status = match case.licence.as_str() {
            "check" => carto_catalog::LicenceStatus::Check,
            "varies" => carto_catalog::LicenceStatus::Varies,
            _ => carto_catalog::LicenceStatus::Known,
        };
        if case.licence == "known" {
            d.licence.name = Some("CC0-1.0".into());
            d.licence.attribution = Some("Fixture imagery".into());
        }
        let id = d.id.clone();
        self.session
            .catalog_add_service(description)
            .map_err(|e| Refusal {
                reason: e.to_string(),
            })?;
        let [w, south, e, n] = case.aoi.bounds;
        let plan = self
            .session
            .catalog_plan(PlanRequest {
                area_rule: Default::default(),
                dataset_id: id,
                area: AreaKind::CurrentView {
                    extent: Bbox::new(w, south, e, n),
                },
                clip: true,
                layer_name: Some("Imagery".into()),
                credential: CredentialRef::Profile {
                    profile_id: conformance::FIXTURE_CREDENTIAL_REF.into(),
                },
                zoom: None,
                service_options: imagery(scenes(&["s2-32632"])),
                ogc_imagery: None,
            })
            .map_err(|e| Refusal {
                reason: e.to_string(),
            })?;
        let b = plan.area.bounds;
        let estimate = |e: &carto_catalog::Estimate<u64>| match e.value {
            Some(n) => conformance::Estimate::Known(n),
            None => conformance::Estimate::Unknown {
                reason: e.reason.clone().unwrap_or_default(),
            },
        };
        let facts = PlanFacts {
            provider: plan.provider_id.clone(),
            product: "s2-fixture".into(),
            release: Some(plan.release.id.clone()),
            aoi: AoiFacts {
                crs: plan.area.crs.clone(),
                axis_order: plan.area.axis_order.clone(),
                bounds: [b.west, b.south, b.east, b.north],
                polygon_wkt: None,
            },
            requested_detail: plan.requested_detail.clone().unwrap_or_default(),
            destinations: vec![plan.destination.destination_host.clone()],
            sends: vec![plan.destination.sends.clone()],
            credential_ref: match &plan.credential {
                CredentialRef::Profile { profile_id } => Some(profile_id.clone()),
                _ => None,
            },
            download: estimate(&plan.estimates.download_bytes),
            disk: estimate(&plan.estimates.disk_bytes),
            licence: plan.licence.status.as_str().into(),
            attribution: plan.attribution.clone(),
            stages: plan.stages.iter().map(|s| s.as_str().into()).collect(),
        };
        self.plan = Some(plan);
        Ok(facts)
    }

    fn fetch(&mut self, _facts: &PlanFacts, control: &CaseControl) -> RunFacts {
        let plan = self.plan.take().expect("prepared");
        let job: Arc<OnceLock<String>> = Arc::new(OnceLock::new());
        let registry = self.session.jobs();
        let (hook_job, hook_control, reached) =
            (job.clone(), control.clone(), self.reached.clone());
        let options = AcquisitionOptions {
            aws_payer: None,
            natural_earth_cache: None,
            limits: AcquisitionLimits {
                request_timeout: control.request_timeout,
                ..AcquisitionLimits::default()
            },
            staging_dir: Some(control.staging.clone()),
            sleeper: Some(Arc::new(super::tests::ClockSleeper(control.clock.clone()))),
            stage_hook: Some(Arc::new(move |stage: Stage| {
                hook_control.mark_stage(stage.as_str());
                reached.lock().unwrap().push(stage.as_str().into());
                if hook_control.cancelled()
                    && let Some(id) = hook_job.get()
                {
                    let _ = registry.cancel(id);
                }
            })),
        };
        // The harness cancels a paused body through its flag: bridge it to
        // the job (as the app's Cancel reaches the registry).
        let bridge_done = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let bridge = {
            let (control, job, registry, done) = (
                control.clone(),
                job.clone(),
                self.session.jobs(),
                bridge_done.clone(),
            );
            std::thread::spawn(move || {
                while !done.load(std::sync::atomic::Ordering::Acquire) {
                    if control.cancelled()
                        && let Some(id) = job.get()
                    {
                        let _ = registry.cancel(id);
                        return;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }
            })
        };
        let begun = self
            .session
            .begin_acquisition(plan, JobRequest::default(), options);
        let result = begun.and_then(|started| {
            let snapshot = started.into_new()?;
            job.set(snapshot.job_id().to_string()).unwrap();
            snapshot.prepare()
        });
        bridge_done.store(true, std::sync::atomic::Ordering::Release);
        let _ = bridge.join();
        let mut run = RunFacts::ended(conformance::Completeness::Complete);
        run.stages_reached = self
            .reached
            .lock()
            .unwrap()
            .iter()
            .filter(|s| *s != "add_layer")
            .cloned()
            .collect();
        match result {
            Ok(prepared) => {
                for asset in &prepared.snapshot().resolved_assets {
                    let route = crate::catalog_service::tests::route(&asset.location);
                    if !SUBJECT_BANDS.contains(&route.as_str()) {
                        continue;
                    }
                    // A window read of a small band file reads it whole:
                    // its SHA-256 is computed from the bytes read.
                    let sha = asset.sha256.clone().expect("a small band is hashed");
                    run.asset_identities.push((
                        route,
                        asset
                            .etag
                            .clone()
                            .unwrap_or_else(|| format!("sha256:{sha}")),
                    ));
                    run.delivered_sha256.push(sha);
                    run.bytes += asset.bytes.unwrap_or(0);
                }
                run.delivered_detail = prepared.snapshot().delivered_detail.clone();
                self.prepared = Some(prepared);
            }
            Err(error) => {
                run.errors.push(error.to_string());
                run.status = match error {
                    SessionError::Cancelled => conformance::Completeness::Cancelled,
                    SessionError::Acquisition(AcquisitionFailure::Throttled { retry_after_s }) => {
                        conformance::Completeness::Throttled { retry_after_s }
                    }
                    SessionError::Acquisition(AcquisitionFailure::AuthRequired {
                        credential: CredentialRef::Profile { profile_id },
                        ..
                    }) => conformance::Completeness::AuthRequired {
                        credential_ref: Some(profile_id),
                    },
                    SessionError::Acquisition(AcquisitionFailure::AuthRequired { .. }) => {
                        conformance::Completeness::AuthRequired {
                            credential_ref: None,
                        }
                    }
                    SessionError::Acquisition(AcquisitionFailure::NotAcquirable { .. }) => {
                        conformance::Completeness::Refused {
                            reason: error.to_string(),
                        }
                    }
                    other => conformance::Completeness::Failed {
                        reason: other.to_string(),
                    },
                };
            }
        }
        run
    }

    fn commit(&mut self, _run: &RunFacts, control: &CaseControl) -> CommitFacts {
        let Some(prepared) = self.prepared.take() else {
            return CommitFacts::refused();
        };
        let label = self.session.undo_label().map(str::to_owned);
        let begin = control.seq.mark(conformance::COMMIT_BEGIN);
        let result = self.session.commit_acquisition(prepared);
        let end = control.seq.mark(conformance::COMMIT_END);
        match result {
            Ok(outcome) => {
                let one_step = self.session.undo_label() == Some("Add “Imagery”");
                let mut probe = None;
                if one_step {
                    self.session.undo().unwrap();
                    probe = self.session.undo_label().map(str::to_owned);
                    self.session.redo().unwrap();
                }
                CommitFacts {
                    committed: true,
                    undo_steps: u32::from(one_step && probe == label),
                    commit_begin_seq: Some(begin),
                    commit_end_seq: Some(end),
                    provenance: Some(serde_json::to_value(&outcome.snapshot).unwrap()),
                }
            }
            Err(_) => CommitFacts {
                committed: false,
                undo_steps: 0,
                commit_begin_seq: Some(begin),
                commit_end_seq: Some(end),
                provenance: None,
            },
        }
    }
}

/// What describing the fixture API gives, without a request.
fn describe_from_fixtures(base: &str) -> carto_catalog::ServiceDescription {
    let server_base = base.trim_end_matches("/stac/api");
    let doc = |name: &str| carto_testkit::catalog::fixtures::service_document(name, server_base);
    let collection = doc("stac/api/collection-s2.json");
    let documents: Vec<(String, Vec<u8>)> = vec![
        (base.to_string(), doc("stac/api/landing.json")),
        (format!("{base}/collections"), {
            format!(
                "{{\"collections\":[{}],\"links\":[]}}",
                String::from_utf8(collection.clone()).unwrap().trim()
            )
            .into_bytes()
        }),
        (format!("{base}/collections/s2-fixture"), collection),
        (
            format!("{base}/collections/s2-fixture/items?limit=1"),
            doc("stac/api/search-page-1.json"),
        ),
    ];
    let mut fetch =
        |url: &str, _limit: usize| -> Result<carto_data::http::HttpResponse, SessionError> {
            let bytes = documents
                .iter()
                .find(|(u, _)| u == url)
                .map(|(_, b)| b.clone())
                .ok_or_else(|| SessionError::Other(format!("no fixture for {url}")))?;
            let mut headers = std::collections::BTreeMap::new();
            headers.insert("etag".into(), vec!["\"fixture\"".into()]);
            Ok(carto_data::http::HttpResponse {
                request_bytes: 0,
                header_bytes: 0,
                status: 200,
                headers,
                bytes,
            })
        };
    crate::catalog_service::describe_with(base, None, &utc_today(), &mut fetch).unwrap()
}

#[test]
fn stac_imagery_conforms_to_the_harness() {
    let reports = conformance::run_suite(Subject::new);
    let names: Vec<&str> = reports.iter().map(|r| r.scenario.as_str()).collect();
    for expected in [
        "happy_path",
        "etag_change_mid_transfer[0]",
        "cancel_at_stage[resolve_release]",
        "cancel_at_stage[download]",
        "cancel_at_stage[verify]",
        "cancel_at_stage[clip_write]",
        "cancel_at_stage[add_layer]",
        "cancel_during_held_body",
        "rate_limited[30]",
        "auth_expired",
        "not_found",
        "truncated",
        "malformed",
        "timeout",
        "redirect",
        "licence_check",
        "licence_varies",
        "unknown_size",
    ] {
        assert!(names.contains(&expected), "{expected} not run: {names:?}");
    }
    conformance::assert_conforms(&reports);
}

// --- Live smoke (opt-in) ----------------------------------------------------

fn live() -> bool {
    if std::env::var("CARTO_LIVE_PROVIDERS").as_deref() == Ok("1") {
        return true;
    }
    eprintln!("skipped: set CARTO_LIVE_PROVIDERS=1 to contact the live service");
    false
}

/// Describe Earth Search, search a 0.1° Tetons box for the clearest scene
/// and composite it; the result goes to engine/target/catalog-live/stac.json
/// for the PR's evidence. Not a fixture pass.
fn live_composite(collection: &str) {
    const API: &str = "https://earth-search.aws.element84.com/v1";
    const TETONS: [f64; 4] = [-110.85, 43.70, -110.75, 43.80];
    let mut s = Session::new("Live STAC");
    s.set_crs("EPSG:4326").unwrap();
    s.set_view_extent(Bbox::new(TETONS[0], TETONS[1], TETONS[2], TETONS[3]))
        .unwrap();
    let d = s
        .catalog_describe_service(&format!("{API}/collections/{collection}"))
        .unwrap();
    let report = |result: serde_json::Value| {
        let dir =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/catalog-live");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("stac.json");
        let mut all: serde_json::Value = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_else(|| serde_json::json!({"environment": "live", "runs": {}}));
        all["runs"][collection] = result;
        std::fs::write(&path, serde_json::to_vec_pretty(&all).unwrap()).unwrap();
        eprintln!(
            "live {collection}: {}",
            serde_json::to_string_pretty(&all["runs"][collection]).unwrap()
        );
    };
    let Some(dataset) = d.datasets.first() else {
        report(serde_json::json!({
            "date": utc_today(),
            "described": false,
            "unsupported": d.unsupported,
        }));
        return;
    };
    let id = dataset.id.clone();
    let stac = dataset.service.as_ref().unwrap().stac.clone().unwrap();
    s.set_service_licence(
        &id,
        ServiceLicence {
            publication: None,
            name: "unreviewed (live smoke test only)".into(),
            attribution: format!("{API} {collection}"),
            url: None,
            note: Some("the provider's terms were not reviewed for this smoke run".into()),
            permits_storage: false,
        },
    )
    .unwrap();
    let search = s
        .catalog_stac_search(carto_catalog::SceneSearchRequest {
            dataset_id: id.clone(),
            area: AreaKind::MapExtent,
            datetime: Some("2026-06-01T00:00:00Z/2026-10-01T00:00:00Z".into()),
            max_cloud: Some(10.0),
            limit: Some(50),
        })
        .unwrap();
    let request = ImageryRequest {
        datetime: Some("2026-06-01T00:00:00Z/2026-10-01T00:00:00Z".into()),
        max_cloud: Some(10.0),
        max_scenes: Some(1),
        ..ImageryRequest::default()
    };
    let p = s
        .catalog_plan(PlanRequest {
            area_rule: Default::default(),
            dataset_id: id,
            area: AreaKind::MapExtent,
            clip: true,
            layer_name: Some(format!("Live {collection}")),
            credential: CredentialRef::None,
            zoom: None,
            service_options: imagery(request),
            ogc_imagery: None,
        })
        .unwrap();
    let result = run(&mut s, p);
    let mut value = serde_json::json!({
        "date": utc_today(),
        "described": true,
        "recipe": stac.recipe_id,
        "recipe_verified_on": stac.recipe_verified_on,
        "bands": [stac.red, stac.green, stac.blue],
        "asset_host": stac.asset_host,
        "searched": search.candidates.len(),
        "matched": search.matched,
        "first_candidates": search.candidates.iter().take(3).map(|c| serde_json::json!({
            "item": c.item_id, "datetime": c.datetime, "cloud": c.cloud_cover, "problem": c.problem,
        })).collect::<Vec<_>>(),
    });
    match result {
        Ok(outcome) => {
            let png = s.render_png(256, 256).unwrap();
            let png_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join(format!("../../target/catalog-live/stac-{collection}.png"));
            std::fs::write(&png_path, &png).unwrap();
            let imagery = outcome.snapshot.imagery.unwrap();
            value["outcome"] = serde_json::json!({
                "delivered_detail": outcome.snapshot.delivered_detail,
                "scenes": imagery.scenes,
                "stretch_applied": imagery.stretch_applied,
                "grid": imagery.grid,
                "bytes_read": outcome.snapshot.resolved_assets.iter().filter(|a| a.location.ends_with(".tif") || a.location.ends_with(".TIF")).map(|a| a.bytes.unwrap_or(0)).sum::<u64>(),
                "transformations": outcome.snapshot.transformations,
                "png": png_path,
            });
        }
        Err(error) => {
            value["error"] = serde_json::Value::String(error.to_string());
        }
    }
    report(value);
}

#[test]
#[ignore = "live: needs CARTO_LIVE_PROVIDERS=1 and the network"]
fn live_earth_search_sentinel2_composite() {
    if live() {
        live_composite("sentinel-2-l2a");
    }
}

#[test]
#[ignore = "live: needs CARTO_LIVE_PROVIDERS=1 and the network"]
fn live_earth_search_landsat_composite() {
    if live() {
        landsat::approved_live_pinned();
    }
}

/// An item whose declared `raster:bands` nodata is not the file's own is
/// refused at verify, naming both; nothing is added.
#[test]
fn stac_declared_nodata_must_match_the_file() {
    let server = FaultServer::start();
    let base = serve_api(&server);
    let mut s = session();
    let id = describe(&mut s, &base);
    let item = String::from_utf8(doc(&server, "stac/items/s2-32632.json")).unwrap();
    let red = "\"raster:bands\":[{\"data_type\":\"uint16\",\"nodata\":0,";
    let at = item.find("\"red\":").unwrap();
    let pos = at + item[at..].find(red).unwrap();
    let edited = format!(
        "{}\"raster:bands\":[{{\"data_type\":\"uint16\",\"nodata\":65535,{}",
        &item[..pos],
        &item[pos + red.len()..]
    );
    server.set_resource(
        "/stac/api/collections/s2-fixture/items/s2-32632",
        carto_testkit::catalog::server::Resource::new(
            edited.into_bytes(),
            "\"v2\"",
            "application/json",
        ),
    );
    let p = plan(&s, &id, scenes(&["s2-32632"]));
    let diagnostic = refused(&mut s, p, "verify", "nodata is 0");
    assert!(diagnostic.contains("65535"), "{diagnostic}");
}

/// A band asset whose bytes are a VRT naming a file on another host is
/// opened GTiff-only and refused at verify: GDAL never follows the VRT's
/// source, so nothing reaches the second host (outside the range shim's
/// budget, Cancel and destination host). Nothing is added.
#[test]
fn stac_band_served_as_vrt_is_refused_without_reading_its_sources() {
    let server = FaultServer::start();
    let other = FaultServer::start();
    other.set_resource("/elsewhere.tif", band("stac/bands/s2-32632/B04.tif"));
    let base = serve_api(&server);
    let mut s = session();
    let id = describe(&mut s, &base);
    let vrt = format!(
        "<VRTDataset rasterXSize=\"64\" rasterYSize=\"64\">\
         <SRS>EPSG:32632</SRS>\
         <GeoTransform>570000, 10, 0, 5540000, 0, -10</GeoTransform>\
         <VRTRasterBand dataType=\"UInt16\" band=\"1\"><SimpleSource>\
         <SourceFilename relativeToVRT=\"0\">/vsicurl/{}</SourceFilename>\
         <SourceBand>1</SourceBand></SimpleSource></VRTRasterBand></VRTDataset>",
        other.url("/elsewhere.tif")
    );
    server.set_resource(
        "/stac/bands/s2-32632/B04.tif",
        carto_testkit::catalog::server::Resource::new(vrt.into_bytes(), "\"vrt\"", "image/tiff"),
    );
    let p = plan(&s, &id, scenes(&["s2-32632"]));
    let diagnostic = refused(&mut s, p, "verify", "B04.tif");
    assert!(
        diagnostic.contains("not a readable GeoTIFF"),
        "{diagnostic}"
    );
    assert!(
        other.requests().is_empty(),
        "the VRT's source host was contacted: {:?}",
        other.requests()
    );
}

/// The agent's render row treats a managed composite as local (as offline
/// readiness does): `render.png.render` succeeds without network
/// authority, before and after save and reopen.
#[test]
fn stac_composite_renders_through_the_local_render_capability() {
    let server = FaultServer::start();
    let base = serve_api(&server);
    let mut s = session();
    let id = describe(&mut s, &base);
    add(&mut s, &id, scenes(&["s2-32632"])).unwrap();
    let render = |s: &mut Session| {
        let outcome = crate::capabilities::conformance::invoke_approved(
            s,
            crate::InvokeRequest::new(
                "render.png.render",
                serde_json::json!({"width": 32, "height": 32}),
            ),
        );
        assert!(
            matches!(outcome, crate::Outcome::Success { .. }),
            "{}",
            outcome.to_json()
        );
    };
    render(&mut s);
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("imagery.bcarto");
    s.save_package(&package).unwrap();
    drop(server);
    let mut reopened = Session::open_package(&package).unwrap();
    render(&mut reopened);
}

/// The pinned Sentinel-2 L2A scene of the Tetons smoke run (2026-10-23).
const LIVE_PINNED_SCENE: &str = "S2B_12TWP_20260605_0_L2A";

/// One composite of the pinned scene with a fixed reflectance stretch:
/// its recorded imagery and the composite file's SHA-256.
fn live_pinned_composite() -> (carto_catalog::ImageryDelivered, String) {
    const API: &str = "https://earth-search.aws.element84.com/v1";
    const TETONS: [f64; 4] = [-110.85, 43.70, -110.75, 43.80];
    let mut s = Session::new("Live STAC pinned");
    s.set_crs("EPSG:4326").unwrap();
    s.set_view_extent(Bbox::new(TETONS[0], TETONS[1], TETONS[2], TETONS[3]))
        .unwrap();
    let d = s
        .catalog_describe_service(&format!("{API}/collections/sentinel-2-l2a"))
        .unwrap();
    let id = d
        .datasets
        .first()
        .expect("Earth Search described")
        .id
        .clone();
    s.set_service_licence(
        &id,
        ServiceLicence {
            publication: None,
            name: "unreviewed (live smoke test only)".into(),
            attribution: format!("{API} sentinel-2-l2a"),
            url: None,
            note: Some("the provider's terms were not reviewed for this smoke run".into()),
            permits_storage: false,
        },
    )
    .unwrap();
    let request = ImageryRequest {
        scenes: vec![LIVE_PINNED_SCENE.into()],
        stretch: DisplayStretch::Fixed { min: 0.0, max: 0.3 },
        ..ImageryRequest::default()
    };
    let p = s
        .catalog_plan(PlanRequest {
            area_rule: Default::default(),
            dataset_id: id,
            area: AreaKind::MapExtent,
            clip: true,
            layer_name: Some("Live pinned".into()),
            credential: CredentialRef::None,
            zoom: None,
            service_options: imagery(request),
            ogc_imagery: None,
        })
        .unwrap();
    assert!(p.acquirable, "{:?}", p.blockers);
    let outcome = run(&mut s, p).unwrap();
    let layer = s.project.layer(outcome.layer.id.parse().unwrap()).unwrap();
    let sha = layer_managed(layer).sha256;
    (outcome.snapshot.imagery.unwrap(), sha)
}

/// The pinned scene composited twice gives the same grid, scene record,
/// applied stretch and composite bytes: a reproducible pinned example.
#[test]
#[ignore = "live: needs CARTO_LIVE_PROVIDERS=1 and the network"]
fn live_earth_search_sentinel2_pinned_composite_is_reproducible() {
    if !live() {
        return;
    }
    let (first, first_sha) = live_pinned_composite();
    let (second, second_sha) = live_pinned_composite();
    assert_eq!(first.scenes.len(), 1);
    assert_eq!(first.scenes[0].item_id, LIVE_PINNED_SCENE);
    assert_eq!(first.stretch_applied, [[0.0, 0.3]; 3]);
    assert_eq!(first.scenes, second.scenes);
    assert_eq!(first.grid, second.grid);
    assert_eq!(first.stretch_applied, second.stretch_applied);
    assert_eq!(first_sha, second_sha, "the composite bytes differ");
    eprintln!(
        "live pinned {LIVE_PINNED_SCENE}: sha256 {first_sha} grid {}",
        serde_json::to_string(&first.grid).unwrap()
    );
}

#[path = "stac_imagery_tests_landsat.rs"]
mod landsat;

#[path = "stac_imagery_tests_naip.rs"]
mod naip_tests;
