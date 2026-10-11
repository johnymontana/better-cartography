//! Packed RGB is physical data: offline literal pixels and optional pinned Alps
//! tiles catch imagery-style resampling and cross-edge acquisition mistakes.
mod terrain_support;
use carto_core::{
    Crs,
    terrain::{
        GridWindow, ProcessingGrid, TerrainDependencyState, TerrainEncoding, TerrainLocation,
        TerrainValues, VerticalUnit,
    },
};
use carto_data::terrain::{
    NativeElevationProvider, TerrainPrepareRequest, TerrainResolver, TerrainSourceRequest,
    TerrainTileSelection, prepare_elevation_sources,
};
use carto_terrain::{ElevationProvider, TerrainReadControl};
use carto_testkit::terrain::{
    http::{HttpResource, TerrainHttpServer},
    rgb_png,
};
use std::sync::Arc;
use terrain_support::*;

fn request(encoding: TerrainEncoding, tile_size: u32, two: bool) -> TerrainSourceRequest {
    let mut source = TerrainSourceRequest::linked("unused");
    source.location = TerrainLocation::TerrainTiles {
        template: "https://terrain.invalid/{z}/{x}/{y}.png".into(),
        encoding,
        min_zoom: 12,
        max_zoom: 12,
        tile_size,
    };
    source.tile_selection = Some(TerrainTileSelection {
        zoom: 12,
        min_x: 2133,
        max_x: if two { 2134 } else { 2133 },
        min_y: 1454,
        max_y: 1454,
    });
    source.vertical_unit = Some(VerticalUnit::Metres);
    source
}
fn resolver(server: &TerrainHttpServer) -> TerrainResolver {
    let base = server.url("");
    TerrainResolver {
        package_dir: None,
        url_resolver: Some(Arc::new(move |url| {
            Ok(url.replacen("https://terrain.invalid", &base, 1))
        })),
    }
}
fn grid(tile_size: u32) -> ProcessingGrid {
    ProcessingGrid {
        crs: Crs::Epsg { code: 3857 },
        origin: [831634.8677427173, 5811660.13457852],
        resolution_m: 9783.93962050256 / f64::from(tile_size),
        width: u64::from(tile_size) * 2,
        height: u64::from(tile_size),
    }
}
fn values(tile: &carto_core::terrain::TerrainTile) -> &[f32] {
    let TerrainValues::Elevation(v) = &tile.values else {
        panic!("expected elevation")
    };
    v
}

#[test]
fn literal_packed_zero_negative_and_fractional_heights_are_decoded_before_sampling() {
    for (encoding, pixel, expected) in [
        (TerrainEncoding::Terrarium, [128, 0, 0], 0.0),
        (TerrainEncoding::Terrarium, [127, 255, 128], -0.5),
        (TerrainEncoding::Terrarium, [128, 0, 1], 1.0 / 256.0),
        (TerrainEncoding::MapboxTerrainRgb, [1, 134, 160], 0.0),
        (TerrainEncoding::MapboxTerrainRgb, [1, 134, 155], -0.5),
    ] {
        let server = TerrainHttpServer::start();
        server.set(
            "/12/2133/1454.png",
            HttpResource::new(rgb_png(16, 16, &[pixel; 256]), "\"tile\"", "image/png"),
        );
        let control = TerrainReadControl::new(32 * 1024 * 1024).unwrap();
        let prepared = prepare_elevation_sources(
            &TerrainPrepareRequest {
                sources: vec![request(encoding, 16, false)],
                grid: grid(16),
                preprocessing: preprocessing(),
            },
            &resolver(&server),
            &control,
        )
        .unwrap();
        let mut provider = NativeElevationProvider::open(&prepared, &control).unwrap();
        let tile = provider
            .read(
                GridWindow {
                    x: 5,
                    y: 5,
                    width: 3,
                    height: 3,
                },
                &control,
            )
            .unwrap();
        assert!(tile.valid.iter().all(|v| *v));
        for height in values(&tile) {
            assert!(
                (height - expected).abs() < 1e-5,
                "{encoding:?} {pixel:?}: {height} vs {expected}"
            );
        }
    }
}

#[test]
fn missing404_body_is_recorded_but_empty_success_and204_do_not_silently_become_missing() {
    for status in [404, 204, 200] {
        let server = TerrainHttpServer::start();
        let png = rgb_png(16, 16, &[[128, 0, 0]; 256]);
        server.set(
            "/12/2133/1454.png",
            HttpResource::new(png.clone(), "\"west\"", "image/png"),
        );
        let mut east = HttpResource::new(
            if status == 404 { png } else { vec![] },
            "\"east\"",
            "image/png",
        );
        east.status_override = Some(status);
        east.send_error_body = status == 404;
        server.set("/12/2134/1454.png", east);
        let control = TerrainReadControl::new(32 * 1024 * 1024).unwrap();
        let prepared = prepare_elevation_sources(
            &TerrainPrepareRequest {
                sources: vec![request(TerrainEncoding::Terrarium, 16, true)],
                grid: grid(16),
                preprocessing: preprocessing(),
            },
            &resolver(&server),
            &control,
        );
        if status != 404 {
            assert!(
                prepared.is_err(),
                "HTTP{status} empty success cannot be mistaken for confirmed missing terrain"
            );
            continue;
        }
        let prepared = prepared.unwrap();
        assert!(
            prepared
                .manifests()
                .iter()
                .flat_map(|m| &m.members)
                .any(|m| matches!(
                    m.state,
                    TerrainDependencyState::Missing { http_status: 404 }
                ))
        );
        let mut provider = NativeElevationProvider::open(&prepared, &control).unwrap();
        let missing = provider
            .read(
                GridWindow {
                    x: 21,
                    y: 5,
                    width: 3,
                    height: 3,
                },
                &control,
            )
            .unwrap();
        assert!(
            missing.valid.iter().all(|v| !*v),
            "a TIFF/PNG body under404 cannot become valid terrain"
        );
    }
}

#[test]
fn fetched_pinned_alps_tiles_match_independent_known_heights_and_cross_edge_cubic() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../testdata/downloads/terrain/tiles");
    let west = root.join("12-2133-1454.png");
    let east = root.join("12-2134-1454.png");
    if !west.exists() || !east.exists() {
        eprintln!(
            "skipped pinned Alps terrain tiles: run python3 testdata/terrain/fetch_tiles.py --fetch"
        );
        return;
    }
    use sha2::{Digest, Sha256};
    let west = std::fs::read(west).unwrap();
    let east = std::fs::read(east).unwrap();
    assert_eq!(
        format!("{:x}", Sha256::digest(&west)),
        "ab2538660f9bb3877fce000af1c2b67588ba346047d79cc24a5fda23084eb29c",
        "pinned west fixture changed before provider decoding"
    );
    assert_eq!(
        format!("{:x}", Sha256::digest(&east)),
        "940d21832d632e5666de028c3537a1a4e0ea14366993095c3a8e319d43bc797e",
        "pinned east fixture changed before provider decoding"
    );
    let server = TerrainHttpServer::start();
    server.set(
        "/12/2133/1454.png",
        HttpResource::new(west, "\"west-pinned\"", "image/png"),
    );
    server.set(
        "/12/2134/1454.png",
        HttpResource::new(east, "\"east-pinned\"", "image/png"),
    );
    let control = TerrainReadControl::new(64 * 1024 * 1024).unwrap();
    let mut processing = grid(256);
    processing.resolution_m = 38.21851414258813;
    let prepared = prepare_elevation_sources(
        &TerrainPrepareRequest {
            sources: vec![request(TerrainEncoding::Terrarium, 256, true)],
            grid: processing.clone(),
            preprocessing: preprocessing(),
        },
        &resolver(&server),
        &control,
    )
    .unwrap();
    let hashes: Vec<_> = prepared
        .manifests()
        .iter()
        .flat_map(|m| &m.members)
        .filter_map(|m| match &m.state {
            TerrainDependencyState::Present {
                revision: carto_core::terrain::SourceRevision::Sha256 { value },
                ..
            } => Some(value.as_str()),
            _ => None,
        })
        .collect();
    assert!(hashes.contains(&"ab2538660f9bb3877fce000af1c2b67588ba346047d79cc24a5fda23084eb29c"));
    assert!(hashes.contains(&"940d21832d632e5666de028c3537a1a4e0ea14366993095c3a8e319d43bc797e"));
    let mut provider = NativeElevationProvider::open(&prepared, &control).unwrap();
    for (x, expected) in [(128, 762570.0_f32 / 256.0), (384, 482777.0_f32 / 256.0)] {
        let tile = provider
            .read(
                GridWindow {
                    x,
                    y: 128,
                    width: 1,
                    height: 1,
                },
                &control,
            )
            .unwrap();
        assert!(tile.valid[0]);
        assert!((values(&tile)[0] - expected).abs() < 0.001);
    }
    processing.origin[0] -= processing.resolution_m * 0.5;
    let half = prepare_elevation_sources(
        &TerrainPrepareRequest {
            sources: vec![request(TerrainEncoding::Terrarium, 256, true)],
            grid: processing,
            preprocessing: preprocessing(),
        },
        &resolver(&server),
        &control,
    )
    .unwrap();
    let mut provider = NativeElevationProvider::open(&half, &control).unwrap();
    let seam = provider
        .read(
            GridWindow {
                x: 256,
                y: 127,
                width: 1,
                height: 1,
            },
            &control,
        )
        .unwrap();
    assert!(seam.valid[0]);
    assert!(
        (values(&seam)[0] - 8329267.0 / 4096.0).abs() < 0.001,
        "independent[-1,9,9,-1]/16 seam oracle"
    );
}

#[test]
fn packed_alpha_validity_does_not_erase_valid_zero_or_negative_height() {
    let server = TerrainHttpServer::start();
    let mut pixels = vec![[128, 0, 0, 255]; 256];
    pixels[6 * 16 + 6] = [128, 0, 0, 0];
    for y in 10..15 {
        for x in 10..15 {
            pixels[y * 16 + x] = [127, 255, 128, 255];
        }
    }
    server.set(
        "/12/2133/1454.png",
        HttpResource::new(
            carto_testkit::terrain::rgba_png(16, 16, &pixels),
            "\"rgba\"",
            "image/png",
        ),
    );
    let control = TerrainReadControl::new(32 * 1024 * 1024).unwrap();
    let prepared = prepare_elevation_sources(
        &TerrainPrepareRequest {
            sources: vec![request(TerrainEncoding::Terrarium, 16, false)],
            grid: grid(16),
            preprocessing: preprocessing(),
        },
        &resolver(&server),
        &control,
    )
    .unwrap();
    let mut provider = NativeElevationProvider::open(&prepared, &control).unwrap();
    // Read separated centres to avoid making a fractional reprojection's support
    // around the deliberately missing pixel an accidental exact-grid oracle.
    let zero = provider
        .read(
            GridWindow {
                x: 3,
                y: 3,
                width: 1,
                height: 1,
            },
            &control,
        )
        .unwrap();
    assert!(zero.valid[0]);
    assert_eq!(values(&zero)[0], 0.0);
    let negative = provider
        .read(
            GridWindow {
                x: 12,
                y: 12,
                width: 1,
                height: 1,
            },
            &control,
        )
        .unwrap();
    assert!(negative.valid[0]);
    assert_eq!(values(&negative)[0], -0.5);
    let missing = provider
        .read(
            GridWindow {
                x: 6,
                y: 6,
                width: 1,
                height: 1,
            },
            &control,
        )
        .unwrap();
    assert!(!missing.valid[0]);
}

#[test]
fn published_packed_tiles_restore_offline_with_original_identity_and_missing_members() {
    use carto_data::terrain::reopen_elevation_sources;
    let server = TerrainHttpServer::start();
    server.set(
        "/12/2133/1454.png",
        HttpResource::new(
            rgb_png(16, 16, &[[128, 7, 128]; 256]),
            "\"west\"",
            "image/png",
        ),
    );
    let mut missing = HttpResource::new(vec![], "\"missing\"", "image/png");
    missing.status_override = Some(404);
    server.set("/12/2134/1454.png", missing);
    let control = TerrainReadControl::new(32 * 1024 * 1024).unwrap();
    let prepared = prepare_elevation_sources(
        &TerrainPrepareRequest {
            sources: vec![request(TerrainEncoding::Terrarium, 16, true)],
            grid: grid(16),
            preprocessing: preprocessing(),
        },
        &resolver(&server),
        &control,
    )
    .unwrap();
    let source = prepared.sources()[0].source.clone();
    let manifest = prepared.manifests()[0].clone();
    let package = tempfile::tempdir().unwrap();
    let mut files = vec![
        source
            .preparation
            .as_ref()
            .unwrap()
            .dependency_manifest
            .clone(),
    ];
    files.extend(manifest.members.iter().filter_map(|m| match &m.state {
        TerrainDependencyState::Present { managed_file, .. } => managed_file.clone(),
        _ => None,
    }));
    for file in files {
        let target = package.path().join(&file.path);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::copy(prepared.managed_file_path(&file).unwrap(), target).unwrap();
    }
    drop(prepared);
    drop(server);
    let resolver = TerrainResolver {
        package_dir: Some(package.path().into()),
        url_resolver: Some(Arc::new(|_| {
            panic!("an acquired PNG or immutable missing tile must not fetch again")
        })),
    };
    let restored = reopen_elevation_sources(
        std::slice::from_ref(&source),
        &grid(16),
        &preprocessing(),
        &resolver,
        &control,
    )
    .unwrap();
    assert_eq!(restored.sources()[0].source, source);
    assert_eq!(restored.manifests()[0], manifest);
    let mut provider = NativeElevationProvider::open(&restored, &control).unwrap();
    let west = provider
        .read(
            GridWindow {
                x: 5,
                y: 5,
                width: 1,
                height: 1,
            },
            &control,
        )
        .unwrap();
    assert!(west.valid[0]);
    assert_eq!(values(&west), [7.5]);
    let east = provider
        .read(
            GridWindow {
                x: 21,
                y: 5,
                width: 1,
                height: 1,
            },
            &control,
        )
        .unwrap();
    assert!(!east.valid[0]);
}
