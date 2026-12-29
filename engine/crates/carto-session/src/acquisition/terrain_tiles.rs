//! The runner of AWS Terrain Tiles (#352): Terrarium PNG tiles by zoom,
//! `resolve_release → list_tiles → download → verify → clip_write →
//! add_layer`.
//!
//! - `resolve_release`: sends nothing. The tiles have no fixed release
//!   (`unpinned`); the snapshot records each tile's SHA-256, ETag and
//!   Last-Modified and the day they were read instead.
//! - `list_tiles`: the `z/x/y` tiles the plan's frozen lon/lat area touches
//!   at the plan's zoom ([`carto_catalog::xyz_range`], the plan's own tile
//!   maths); more than [`MAX_XYZ_TILES`] is refused before any request.
//! - `download`: one GET per tile, one after another, no credential sent,
//!   each body at most [`XYZ_TILE_BYTE_LIMIT`] and written straight to
//!   `staging/tiles/z/x/y.png`; the running total is held to
//!   `max_download_bytes`. A 429 waits `Retry-After` once. A 404, a 403 (S3
//!   answers 403 for a missing key; no credential was sent, so it is not a
//!   sign-in failure) or a 5xx ends the job at once, naming the tile, and
//!   nothing is published: a partial mosaic is never added.
//! - `verify`: every tile decoded by the terrain-tile decoder
//!   ([`carto_data::terrain::decode_terrarium_tile`]) and hashed; then the
//!   decoded tiles are mosaicked into one Float32 EPSG:3857 GeoTIFF,
//!   cropped (with `clip`) to the whole pixels the area touches. Nothing is
//!   resampled: the mosaic keeps the tiles' own pixel size.
//!
//! `clip_write` imports the mosaic as a managed copy on a processing grid
//! of exactly its pixels, and `add_layer` publishes the terrain layer with
//! its source record as one Undo step, through #353's terrain seam
//! ([`super::terrain::prepare_terrain_working_copy`] with
//! [`TerrainDelivered::mosaic`], [`super::terrain::commit_terrain_acquisition`]).
//! The layer is fully offline after Add.

use std::path::{Path, PathBuf};
use std::time::Duration;

use carto_catalog::{
    AcquisitionPlan, Blocker, Completeness, DatasetDescriptor, MAX_XYZ_TILES,
    MERCATOR_MAX_LATITUDE, ResolvedAsset, Stage, XYZ_TILE_BYTE_LIMIT, XyzTiles, xyz_range,
    xyz_tile_url,
};
use carto_data::http::{HttpRequest, HttpResponse};
use carto_data::terrain::{TerrariumTile, decode_terrarium_tile, write_terrarium_mosaic};

use super::runner::{StageContext, without_query};
use super::terrain::{StagedTerrainTile, TerrainDelivered, TerrainMosaic, TerrainRunner};
use super::{AcquisitionFailure, sha256_file};
use crate::SessionError;
use crate::terrain::TerrainReadControl;

/// The longest `Retry-After` the job waits for, as for pinned files.
const MAX_RETRY_WAIT: Duration = Duration::from_secs(120);

/// The decode and mosaic budget of one acquisition: a tile's decoder and
/// GDAL's block copies, never the whole mosaic in memory.
pub(super) const TERRAIN_TILES_BUDGET: u64 = 512 * 1024 * 1024;

/// Half the Web Mercator world, in metres.
const HALF_WORLD: f64 = 20_037_508.342_789_244;

pub(crate) struct TerrainTilesRunner;

/// One downloaded tile.
struct Fetched {
    x: u32,
    y: u32,
    png: PathBuf,
    asset: ResolvedAsset,
}

impl TerrainRunner for TerrainTilesRunner {
    fn stages(&self) -> &'static [Stage] {
        &[
            Stage::ResolveRelease,
            Stage::ListTiles,
            Stage::Download,
            Stage::Verify,
            Stage::ClipWrite,
            Stage::AddLayer,
        ]
    }

    fn run(
        &self,
        plan: &AcquisitionPlan,
        descriptor: &DatasetDescriptor,
        cx: &mut StageContext<'_>,
    ) -> Result<TerrainDelivered, SessionError> {
        let Some(xyz) = &descriptor.xyz else {
            return Err(AcquisitionFailure::ProviderUnavailable {
                owner: "#352".into(),
            }
            .into());
        };
        let zoom = plan.zoom.unwrap_or(xyz.default_zoom);

        // No release to resolve: the tiles are read as they are served.
        cx.enter(Stage::ResolveRelease)?;

        cx.enter(Stage::ListTiles)?;
        let range = xyz_range(&plan.area.bounds, zoom);
        let n = range.count();
        if n > MAX_XYZ_TILES {
            return Err(AcquisitionFailure::NotAcquirable {
                blockers: vec![Blocker::AreaUnsupported {
                    reason: format!(
                        "the area needs {n} tiles at z{zoom}; at most {MAX_XYZ_TILES} — choose a \
                         smaller area or a lower zoom"
                    ),
                }],
            }
            .into());
        }
        cx.bytes(0, Some(n))?;

        cx.enter(Stage::Download)?;
        let cap = cx.limits().max_download_bytes;
        let mut total: u64 = 0;
        let mut fetched = Vec::with_capacity(n as usize);
        cx.bytes(0, None)?;
        for (x, y) in range.tiles() {
            let url = xyz_tile_url(&xyz.template, zoom, x, y);
            let key = format!("{zoom}/{x}/{y}");
            let response = tile_payload(cx, &url, &key)?;
            total += response.bytes.len() as u64;
            if total > cap {
                return Err(AcquisitionFailure::SizeCap { bytes: total, cap }.into());
            }
            let png = cx
                .staging()
                .join("tiles")
                .join(zoom.to_string())
                .join(x.to_string())
                .join(format!("{y}.png"));
            write(&png, &response.bytes)?;
            fetched.push(Fetched {
                x,
                y,
                asset: ResolvedAsset {
                    location: without_query(&url),
                    bytes: Some(response.bytes.len() as u64),
                    sha256: None,
                    etag: response.etag,
                    last_modified: response.last_modified,
                    bbox: None,
                    pinned: None,
                    published_checksum: None,
                    item: None,
                },
                png,
            });
            cx.bytes(total, None)?;
        }

        cx.enter(Stage::Verify)?;
        let control =
            TerrainReadControl::with_cancellation(TERRAIN_TILES_BUDGET, cx.cancel_flag().clone())
                .map_err(SessionError::from)?;
        let size = xyz.tile_size;
        let mut decoded = Vec::with_capacity(fetched.len());
        for (i, tile) in fetched.iter_mut().enumerate() {
            let key = format!("{zoom}/{}/{}", tile.x, tile.y);
            let bytes = std::fs::read(&tile.png).map_err(|error| SessionError::Write {
                path: tile.png.clone(),
                error,
            })?;
            let tif = tile.png.with_extension("tif");
            if let Err(error) = decode_terrarium_tile(&bytes, size, &tif, &control) {
                if cx.cancelled() {
                    return Err(SessionError::Cancelled);
                }
                return Err(AcquisitionFailure::Verify {
                    reason: format!("tile {key} is not a {size}×{size} Terrarium PNG: {error}"),
                }
                .into());
            }
            tile.asset.sha256 =
                Some(
                    sha256_file(&tile.png).map_err(|e| AcquisitionFailure::Verify {
                        reason: format!("reading tile {key}: {e}"),
                    })?,
                );
            decoded.push(TerrariumTile {
                zoom,
                x: tile.x,
                y: tile.y,
                tif,
            });
            cx.bytes(i as u64 + 1, Some(n))?;
        }
        let crop = plan.clip.then(|| lonlat_to_3857(&plan.area.bounds));
        let file = cx.staging().join("terrain-tiles.tif");
        let mosaic =
            write_terrarium_mosaic(&decoded, size, crop, &file, &control).map_err(|error| {
                if cx.cancelled() {
                    SessionError::Cancelled
                } else {
                    AcquisitionFailure::Verify {
                        reason: format!("the tiles could not be mosaicked: {error}"),
                    }
                    .into()
                }
            })?;
        // The decoded tiles are in the mosaic now.
        for tile in &decoded {
            let _ = std::fs::remove_file(&tile.tif);
        }
        let mut transformations = vec![
            "decoded Terrarium RGB to metres (R·256 + G + B/256 − 32768)".to_string(),
            format!("mosaicked {n} tiles at z{zoom} into one EPSG:3857 grid"),
        ];
        if plan.clip {
            transformations.push("cropped to the area's pixels, not resampled".into());
        }
        let lonlat = bounds_3857_to_lonlat(mosaic.bounds_3857);
        Ok(TerrainDelivered {
            tiles: vec![StagedTerrainTile {
                cropped: false,
                path: file,
                cell_bounds: lonlat,
                // Terrain provenance holds https locations only; a loopback
                // test template is recorded on the snapshot's assets.
                location: xyz.template.clone(),
            }],
            assets: fetched.into_iter().map(|t| t.asset).collect(),
            delivered_detail: Some(delivered_detail(xyz, zoom)),
            no_tile: Vec::new(),
            no_tile_why: "",
            transformations,
            completeness: Completeness::Complete,
            // Decoded to metres above, so no packed encoding reaches the seam.
            encoding: None,
            mosaic: Some(TerrainMosaic {
                horizontal_crs: carto_core::Crs::Epsg { code: 3857 },
                resolution_m: mosaic.resolution_m,
                bounds: mosaic.bounds_3857,
                size: [mosaic.width, mosaic.height],
                lonlat,
            }),
        })
    }
}

/// `z13 Terrarium tiles: 19.11 m per pixel at the equator (Web Mercator),
/// not resampled; source resolution varies by region`.
pub(crate) fn delivered_detail(xyz: &XyzTiles, zoom: u8) -> String {
    format!(
        "z{zoom} Terrarium tiles: {:.2} m per pixel at the equator (Web Mercator), not \
         resampled; source resolution varies by region",
        xyz.metres_per_pixel(zoom)
    )
}

fn write(path: &Path, bytes: &[u8]) -> Result<(), SessionError> {
    let fail = |error| SessionError::Write {
        path: path.to_path_buf(),
        error,
    };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(fail)?;
    }
    std::fs::write(path, bytes).map_err(fail)
}

/// `Retry-After` in whole seconds.
fn retry_after(response: &HttpResponse) -> Option<u64> {
    response.header("retry-after")?.parse().ok()
}

struct TilePayload {
    bytes: Vec<u8>,
    etag: Option<String>,
    last_modified: Option<String>,
}

/// One tile is already a bounded, whole request. A fresh Add still performs
/// exactly one GET per tile. Only explicit Resume probes previously saved
/// tiles and checks that their validators and sizes are unchanged.
fn tile_payload(cx: &StageContext<'_>, url: &str, key: &str) -> Result<TilePayload, SessionError> {
    use super::pinned_files::{Client, strong};
    use super::transfer::failure;
    let changed = || AcquisitionFailure::Changed {
        location: without_query(url),
    };
    let mut expected = None;
    if let Some(cache) = cx.checkpoint {
        super::checkpoint::require_space(cx.staging(), XYZ_TILE_BYTE_LIMIT).map_err(failure)?;
        if cache.borrow().recorded(url) {
            let client = Client {
                credential: &carto_catalog::CredentialRef::None,
            };
            let probe = client.probe_capped(cx, url, Some(XYZ_TILE_BYTE_LIMIT))?;
            let tag = strong(probe.etag.as_deref()).ok_or_else(changed)?;
            let size = probe.length.ok_or_else(changed)?;
            let asset = cache.borrow_mut().bind(url, tag, size).map_err(failure)?;
            if let Some(bytes) = cache.borrow_mut().reuse(&asset, 0, size).map_err(failure)? {
                return Ok(TilePayload {
                    bytes,
                    etag: probe.etag,
                    last_modified: probe.last_modified,
                });
            }
            // Missing or corrupt block: the replacement must match the
            // just-probed identity too.
            expected = Some((tag.to_string(), size));
        }
    }
    let response = send(cx, url, expected.as_ref().map(|(tag, _)| tag.as_str()))?;
    if response.status != 200 {
        return Err(failed(key, url, &response).into());
    }
    let etag = response.header("etag");
    let length = response.bytes.len() as u64;
    if expected.is_some_and(|(tag, size)| etag != Some(tag.as_str()) || length != size) {
        return Err(changed().into());
    }
    if let Some(cache) = cx.checkpoint {
        let mut cache = cache.borrow_mut();
        if let Some(tag) = strong(etag)
            && response
                .header("content-length")
                .and_then(|s| s.parse::<u64>().ok())
                == Some(length)
        {
            let asset = cache.bind(url, tag, length).map_err(failure)?;
            cache.store(&asset, 0, &response.bytes).map_err(failure)?;
        } else {
            cache.staged(length).map_err(failure)?;
        }
    }
    Ok(TilePayload {
        etag: etag.map(str::to_owned),
        last_modified: response.header("last-modified").map(str::to_owned),
        bytes: response.bytes,
    })
}

/// One tile's GET, waiting out one 429 on the job's sleeper. No credential
/// is ever sent. A body over [`XYZ_TILE_BYTE_LIMIT`] fails the job.
fn send(
    cx: &StageContext<'_>,
    url: &str,
    if_match: Option<&str>,
) -> Result<HttpResponse, SessionError> {
    let mut throttled = 0;
    loop {
        let request = HttpRequest {
            url,
            range: None,
            if_match,
            bearer: None,
            limit: XYZ_TILE_BYTE_LIMIT as usize,
            timeout: cx.limits().request_timeout,
        };
        let Some(response) = cx.fetch_within(request)? else {
            return Err(AcquisitionFailure::SizeCap {
                bytes: XYZ_TILE_BYTE_LIMIT + 1,
                cap: XYZ_TILE_BYTE_LIMIT,
            }
            .into());
        };
        if response.status != 429 {
            return Ok(response);
        }
        let wait = retry_after(&response);
        let retry = throttled < cx.limits().max_retries_after_429
            && wait.is_some_and(|s| Duration::from_secs(s) <= MAX_RETRY_WAIT);
        if !retry {
            return Err(AcquisitionFailure::Throttled {
                retry_after_s: wait,
            }
            .into());
        }
        throttled += 1;
        cx.sleep(Duration::from_secs(wait.unwrap_or(0)));
        if cx.cancelled() {
            return Err(SessionError::Cancelled);
        }
    }
}

/// A tile the server did not deliver: a transport failure naming it.
fn failed(key: &str, url: &str, response: &HttpResponse) -> AcquisitionFailure {
    let what = match response.status {
        404 | 410 => "not found",
        // S3 answers 403 for a key it does not have when listing is denied.
        403 => "refused (S3 answers 403 for a missing tile)",
        500..=599 => "the server failed",
        _ => "unexpected response",
    };
    AcquisitionFailure::Transport {
        status: Some(response.status),
        message: format!("tile {key} ({}): {what}", without_query(url)),
    }
}

/// Web Mercator `[min_x, min_y, max_x, max_y]` of lon/lat bounds, latitudes
/// clamped to the square world.
fn lonlat_to_3857(b: &carto_catalog::GeographicBounds) -> [f64; 4] {
    let x = |lon: f64| lon.clamp(-180.0, 180.0) / 180.0 * HALF_WORLD;
    let y = |lat: f64| {
        let phi = lat
            .clamp(-MERCATOR_MAX_LATITUDE, MERCATOR_MAX_LATITUDE)
            .to_radians();
        (std::f64::consts::FRAC_PI_4 + phi / 2.0).tan().ln() / std::f64::consts::PI * HALF_WORLD
    };
    [x(b.west), y(b.south), x(b.east), y(b.north)]
}

/// The lon/lat bounds of Web Mercator `[min_x, min_y, max_x, max_y]`.
fn bounds_3857_to_lonlat(b: [f64; 4]) -> carto_catalog::GeographicBounds {
    let lon = |x: f64| (x / HALF_WORLD * 180.0).clamp(-180.0, 180.0);
    let lat = |y: f64| {
        (2.0 * (y / HALF_WORLD * std::f64::consts::PI).exp().atan() - std::f64::consts::FRAC_PI_2)
            .to_degrees()
    };
    carto_catalog::GeographicBounds {
        west: lon(b[0]),
        south: lat(b[1]),
        east: lon(b[2]),
        north: lat(b[3]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lonlat_and_web_mercator_bounds_round_trip() {
        let b = carto_catalog::GeographicBounds {
            west: -170.0,
            south: 5.0,
            east: -10.0,
            north: 80.0,
        };
        let m = lonlat_to_3857(&b);
        assert!((m[0] + 18_924_313.434_856_508).abs() < 1e-6);
        let back = bounds_3857_to_lonlat(m);
        for (a, b) in [
            (back.west, b.west),
            (back.south, b.south),
            (back.east, b.east),
            (back.north, b.north),
        ] {
            assert!((a - b).abs() < 1e-9, "{a} {b}");
        }
        let world = lonlat_to_3857(&carto_catalog::GeographicBounds {
            west: -180.0,
            south: -90.0,
            east: 180.0,
            north: 90.0,
        });
        assert!((world[3] - HALF_WORLD).abs() < 1e-3);
    }
}
