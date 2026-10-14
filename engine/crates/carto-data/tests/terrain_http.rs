//! Network-free adversarial HTTP fixtures exercise the same public preparation
//! path as remote DEMs. Ordinary stored HTTP and credential URLs are not used.
mod terrain_support;
use carto_core::terrain::{SourceRevision, TerrainLocation, VerticalUnit};
use carto_data::terrain::{
    StatsMode, TerrainResolver, TerrainSourceRequest, inspect_elevation_source,
};
use carto_terrain::{TerrainReadControl, TerrainReadError};
use carto_testkit::terrain::http::{HttpResource, RangeBehavior, ResponseGate, TerrainHttpServer};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};
use terrain_support::*;

fn remote(server: &TerrainHttpServer, path: &str) -> (TerrainSourceRequest, TerrainResolver) {
    let mut request = TerrainSourceRequest::linked("unused");
    request.location = TerrainLocation::Https {
        url: "https://terrain.invalid/dem.tif".into(),
    };
    request.vertical_unit = Some(VerticalUnit::Metres);
    let url = server.url(path);
    let resolver = TerrainResolver {
        package_dir: None,
        url_resolver: Some(Arc::new(move |_| Ok(url.clone()))),
    };
    (request, resolver)
}
fn bytes(height: f32) -> Vec<u8> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("dem.tif");
    write_raster(&path, 16, 16, vec![height; 256], None);
    std::fs::read(path).unwrap()
}
fn inspect(
    request: &TerrainSourceRequest,
    resolver: &TerrainResolver,
) -> Result<carto_data::terrain::TerrainSourceInfo, TerrainReadError> {
    inspect_elevation_source(
        request,
        resolver,
        StatsMode::Full,
        &TerrainReadControl::new(32 * 1024 * 1024).unwrap(),
    )
}

#[test]
fn same_url_and_length_with_new_etag_never_reuses_old_revision_bytes() {
    let server = TerrainHttpServer::start();
    let one = bytes(12.0);
    let two = bytes(42.0);
    assert_eq!(one.len(), two.len());
    server.set(
        "/dem.tif",
        HttpResource::new(one, "\"first\"", "image/tiff"),
    );
    let (mut request, resolver) = remote(&server, "/dem.tif");
    let first = inspect(&request, &resolver).unwrap();
    assert_eq!(first.statistics.unwrap().mean_metres, Some(12.0));
    let revision = first.source.revision.unwrap();
    assert!(matches!(&revision,SourceRevision::Remote{etag,..} if etag=="\"first\""));
    server.set(
        "/dem.tif",
        HttpResource::new(two, "\"second\"", "image/tiff"),
    );
    let second = inspect(&request, &resolver).unwrap();
    assert_eq!(second.statistics.unwrap().mean_metres, Some(42.0));
    assert_ne!(Some(revision.clone()), second.source.revision);
    request.expected_revision = Some(revision);
    assert!(matches!(
        inspect(&request, &resolver),
        Err(TerrainReadError::SourceChanged(_))
    ));
    let records = server.requests();
    assert!(
        records
            .iter()
            .any(|r| r.headers.get("if-match").is_some_and(|v| v == "\"first\""))
    );
    assert!(
        records
            .iter()
            .any(|r| r.headers.get("if-match").is_some_and(|v| v == "\"second\""))
    );
    assert!(
        records
            .iter()
            .filter(|r| r.method == "GET")
            .all(|r| r.headers.contains_key("range")),
        "remote numeric source must stay range bounded"
    );
}

#[test]
fn ambiguous_headers_unbounded_ranges_and_http_failures_are_never_valid_elevation() {
    let source = bytes(12.0);
    for case in [
        "ignored-range",
        "malformed-range",
        "duplicate-etag",
        "duplicate-range",
        "header-name-space",
        "header-name-trailing-space",
        "folded-header-name",
        "no-etag",
        "weak-etag",
        "encoded",
        "empty200",
        "204",
        "404-body",
        "403",
        "500",
    ] {
        let server = TerrainHttpServer::start();
        let mut resource = HttpResource::new(source.clone(), "\"good\"", "image/tiff");
        match case {
            "ignored-range" => resource.range_behavior = RangeBehavior::Ignore,
            "malformed-range" => resource.range_behavior = RangeBehavior::MalformedContentRange,
            "duplicate-etag" => resource
                .extra_headers
                .push(("ETag".into(), "\"other\"".into())),
            "duplicate-range" => resource
                .extra_headers
                .push(("Content-Range".into(), "bytes 0-0/999999".into())),
            "header-name-space" => resource
                .extra_headers
                .push(("X Invalid".into(), "ignored".into())),
            "header-name-trailing-space" => resource
                .extra_headers
                .push(("ETag ".into(), "\"other\"".into())),
            "folded-header-name" => resource
                .extra_headers
                .push(("\tETag".into(), "\"other\"".into())),
            "no-etag" => resource.omit_etag = true,
            "weak-etag" => resource.etag = "W/\"weak\"".into(),
            "encoded" => resource
                .extra_headers
                .push(("Content-Encoding".into(), "gzip".into())),
            "empty200" => {
                resource.bytes = Arc::new(vec![]);
                resource.range_behavior = RangeBehavior::Ignore;
            }
            "204" => resource.status_override = Some(204),
            "404-body" => {
                resource.status_override = Some(404);
                resource.send_error_body = true;
            }
            "403" => resource.status_override = Some(403),
            "500" => resource.status_override = Some(500),
            _ => unreachable!(),
        }
        server.set("/dem.tif?token=TEST_SECRET", resource);
        let (request, resolver) = remote(&server, "/dem.tif?token=TEST_SECRET");
        let error = inspect(&request, &resolver)
            .err()
            .unwrap_or_else(|| panic!("{case} was accepted as elevation"));
        assert!(
            !error.to_string().contains("TEST_SECRET"),
            "resolved credential escaped in {case}: {error}"
        );
        assert!(
            !server.requests().is_empty(),
            "{case} did not reach intended transport path"
        );
    }
}

#[test]
fn redirects_discard_previous_status_headers_but_preserve_final_response_duplicates() {
    let server = TerrainHttpServer::start();
    let mut redirect = HttpResource::new(vec![], "\"redirect-only\"", "text/plain");
    redirect.status_override = Some(302);
    redirect.extra_headers = vec![
        ("Location".into(), server.url("/final.tif")),
        ("ETag".into(), "\"another-redirect-tag\"".into()),
        ("Content-Range".into(), "bytes 0-0/999999".into()),
    ];
    server.set("/redirect.tif", redirect);
    let final_source = HttpResource::new(bytes(-12.0), "\"final-tag\"", "image/tiff");
    server.set("/final.tif", final_source.clone());
    let (request, resolver) = remote(&server, "/redirect.tif");
    let info = inspect(&request, &resolver).unwrap();
    assert_eq!(info.statistics.unwrap().mean_metres, Some(-12.0));
    assert!(
        matches!(info.source.revision, Some(SourceRevision::Remote { etag, .. }) if etag == "\"final-tag\"")
    );
    let records = server.requests();
    assert!(
        records
            .iter()
            .any(|r| r.path == "/redirect.tif" && r.status == 302)
    );
    assert!(records.iter().any(|r| {
        r.path == "/final.tif"
            && r.headers
                .get("if-match")
                .is_some_and(|tag| tag == "\"final-tag\"")
    }));

    let mut ambiguous_final = final_source;
    ambiguous_final
        .extra_headers
        .push(("ETag".into(), "\"wrong-final-tag\"".into()));
    server.set("/final.tif", ambiguous_final);
    assert!(
        inspect(&request, &resolver).is_err(),
        "final duplicate validator must not be cleared as though it were a redirect header block"
    );
}

#[test]
fn cancellation_interrupts_blocked_headers_and_body_without_publishing_source_info() {
    for block_headers in [true, false] {
        let server = TerrainHttpServer::start();
        let gate = ResponseGate::default();
        let mut resource = HttpResource::new(bytes(12.0), "\"blocked\"", "image/tiff");
        if block_headers {
            resource.before_headers = Some(gate.clone());
        } else {
            resource.before_body = Some(gate.clone());
        }
        server.set("/blocked.tif", resource);
        let (request, resolver) = remote(&server, "/blocked.tif");
        let control = TerrainReadControl::new(32 * 1024 * 1024).unwrap();
        let worker_control = control.clone();
        let (sender, receiver) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            sender
                .send(inspect_elevation_source(
                    &request,
                    &resolver,
                    StatsMode::None,
                    &worker_control,
                ))
                .unwrap();
        });
        // Bounds only how long the worker may take to start under load; the
        // responsiveness assertion below starts its clock after this (#567).
        assert!(
            server.wait_for_requests(1, Duration::from_secs(30)),
            "metadata did not begin"
        );
        let start = Instant::now();
        control.cancel();
        let interrupted = receiver.recv_timeout(Duration::from_secs(3));
        // Always release and join even if the bounded responsiveness assertion fails.
        gate.release();
        let result = match interrupted {
            Ok(result) => result,
            Err(_) => receiver
                .recv_timeout(Duration::from_secs(5))
                .expect("released worker failed to stop"),
        };
        worker.join().unwrap();
        assert!(
            start.elapsed() < Duration::from_secs(3),
            "cancel waited for the test to release network I/O; headers={block_headers}"
        );
        assert!(
            matches!(result, Err(TerrainReadError::Cancelled)),
            "cancelled read published a source/error of the wrong class"
        );
        assert_eq!(control.used_bytes(), 0, "cancelled transfer retains memory");
    }
}

#[test]
fn revision_change_between_probe_and_first_dataset_range_refuses_mixed_bytes() {
    let server = TerrainHttpServer::start();
    let gate = ResponseGate::default();
    let mut resource = HttpResource::new(bytes(12.0), "\"old\"", "image/tiff");
    resource.before_body = Some(gate.clone());
    server.set("/dem.tif", resource);
    let (request, resolver) = remote(&server, "/dem.tif");
    let worker = std::thread::spawn(move || inspect(&request, &resolver));
    // Startup bound only (#567): the worker is a fresh thread under test load.
    assert!(server.wait_for_requests(1, Duration::from_secs(30)));
    server.set(
        "/dem.tif",
        HttpResource::new(bytes(42.0), "\"new\"", "image/tiff"),
    );
    gate.release();
    assert!(matches!(
        worker.join().unwrap(),
        Err(TerrainReadError::SourceChanged(_))
    ));
    assert!(
        server
            .requests()
            .iter()
            .any(|r| r.status == 412 && r.headers.get("if-match").is_some_and(|v| v == "\"old\""))
    );
}

#[test]
fn remote_prepared_snapshot_rebinds_byte_cache_and_cancellation_to_the_current_job() {
    use carto_core::terrain::GridWindow;
    use carto_data::terrain::{
        NativeElevationProvider, TerrainPrepareRequest, prepare_elevation_sources,
    };
    use carto_terrain::ElevationProvider;
    let server = TerrainHttpServer::start();
    server.set(
        "/dem.tif",
        HttpResource::new(bytes(12.0), "\"immutable\"", "image/tiff"),
    );
    let (request, resolver) = remote(&server, "/dem.tif");
    let preparation_control = TerrainReadControl::new(32 * 1024 * 1024).unwrap();
    let prepared = prepare_elevation_sources(
        &TerrainPrepareRequest {
            sources: vec![request],
            grid: grid(16, 16),
            preprocessing: preprocessing(),
        },
        &resolver,
        &preparation_control,
    )
    .unwrap();
    preparation_control.cancel();
    let current = TerrainReadControl::new(32 * 1024 * 1024).unwrap();
    let mut provider = NativeElevationProvider::open(&prepared, &current)
        .expect("a cancelled completed preparation must not cancel a new execution job");
    let tile = provider
        .read(
            GridWindow {
                x: 6,
                y: 6,
                width: 2,
                height: 2,
            },
            &current,
        )
        .unwrap();
    assert!(tile.valid.iter().all(|v| *v));
    assert!(current.used_bytes() >= tile.reserved_bytes());
    drop(tile);
    current.cancel();
    assert!(matches!(
        provider.read(
            GridWindow {
                x: 6,
                y: 6,
                width: 2,
                height: 2
            },
            &current
        ),
        Err(TerrainReadError::Cancelled)
    ));
    drop(provider);
    assert_eq!(current.used_bytes(), 0);
}

#[test]
fn exact_interval_validator_and_lengths_define_success_even_with_status200() {
    // CPLHTTPFetchEx exposes curl success, not the successful HTTP status code.
    // A200 with the exact requested body and unambiguous range/strong validator
    // has the same immutable byte semantics; never claim verified206 status.
    let server = TerrainHttpServer::start();
    let mut resource = HttpResource::new(bytes(12.0), "\"exact-range\"", "image/tiff");
    resource.range_behavior = RangeBehavior::Status200WithRange;
    server.set("/dem.tif", resource);
    let (request, resolver) = remote(&server, "/dem.tif");
    let info = inspect(&request, &resolver).unwrap();
    assert_eq!(info.statistics.unwrap().mean_metres, Some(12.0));
    assert!(server.requests().iter().all(|r| r.status == 200));
    assert!(
        server
            .requests()
            .iter()
            .any(|r| r.headers.contains_key("if-match"))
    );
}
