//! A STAC true-colour composite (#347): `resolve_release → download →
//! verify → clip_write → add_layer`, committed through [`super::raster_commit`].
//!
//! - `resolve_release`: explicit scenes are read item by item
//!   (`/collections/{c}/items/{id}`) and, when the plan pinned their
//!   identity from a search, each band asset's href (without query),
//!   `file:checksum`, `file:size`, the item's `datetime` and `proj:epsg`
//!   must still be the pinned ones, else [`AcquisitionFailure::Changed`].
//!   Without scenes the plan's filters are searched again: items above
//!   `max_cloud`, or without a cloud cover when it is set, are dropped, the rest ordered by the plan's priority
//!   (`least_cloud`: cloud cover, then newest; `newest`: datetime) and the
//!   first `max_scenes` kept. No scene: [`AcquisitionFailure::NoFeatures`],
//!   nothing is added.
//! - `download`: each band asset is probed (a HEAD through the pinned-file
//!   client: its length and strong ETag, a 429 waited once, 401/403 sign-in)
//!   and then only the area's window of it is read, by byte range through
//!   the terrain range reader ([`carto_data::terrain::RemoteCog`]), revision
//!   pinned to the probed ETag, counted against the download cap and
//!   cancelled with the job. Each window is staged as raw Float32 values on
//!   the composite's grid (`staging/<n>-<item>/<band>.tif`). The full
//!   assets are never downloaded; their sizes are recorded as information.
//! - `verify`: each staged window is one band of the grid's size, the
//!   source file's CRS is the item's `proj:epsg`, its data type and nodata
//!   (when both the file and the item declare one) are the declared ones, and some window holds a valid sample.
//! - `clip_write`: values are `raw × scale + offset` (each item's declared
//!   `raster:bands`, else the collection's); per pixel, the first scene in
//!   scene order whose red, green and blue are all valid there supplies all
//!   three (a pixel never mixes scenes); the display stretch (2–98 percentiles of the
//!   composited values per band by default, or a fixed range) maps them to
//!   8 bits, written strip by strip as an RGBA GeoTIFF whose alpha is 0
//!   where a band has no value. Nothing else: no cloud masking, no
//!   reflectance conversion beyond scale and offset, info assets (`scl`)
//!   recorded and never read.
//!
//! The grid: the area's WGS 84 UTM zone (`terrain::processing_crs_for`) at
//! the collection's native resolution, origin snapped to a multiple of it,
//! the frozen lon/lat area mapped by its edges and grown outward to whole
//! pixels, at most `MAX_COMPOSITE_PIXELS`.

use std::path::{Path, PathBuf};

use carto_catalog::{
    AOI_WINDOW, AcquisitionPlan, BandRef, Completeness, CompositeGrid, DatasetDescriptor,
    DisplayStretch, FIRST_VALID_RULE, GeographicBounds, ImageryDelivered, ImageryRequest,
    MAX_COMPOSITE_PIXELS, MAX_MOSAIC_SCENES, MAX_STAGED_WINDOW_BYTES, ResolvedAsset, ScenePriority,
    SceneRecord, ServiceEndpoint, StacCollection, Stage,
};
use carto_core::{Bbox, RasterStyle, Resampling};
use carto_data::terrain::RemoteCog;
use carto_terrain::TerrainReadError;
use serde_json::{Map, Value};

use super::AcquisitionFailure;
use super::pinned_files::Client;
use super::raster_commit::{RasterDelivered, RasterRunner};
use super::runner::{StageContext, without_query};
use super::transfer::failure;
use crate::SessionError;
use crate::catalog_service::ServiceFault;
use crate::stac::{ItemSearch, StacClient, item_asset_href, scene_candidate};
use crate::terrain::TerrainReadControl;

pub(crate) mod review;
type Object = Map<String, Value>;

fn reflectance(raw: f32, scale: f64, offset: f64) -> f32 {
    (f64::from(raw) * scale + offset) as f32
}

fn display_channel(v: f32, [lo, hi]: [f64; 2]) -> u8 {
    let t = ((f64::from(v) - lo) / (hi - lo)).clamp(0., 1.);
    (t * 255.).round() as u8
}

/// Rows of the composite processed at once.
const STRIP_ROWS: usize = 256;

pub(crate) struct StacImageryRunner;

fn verify(reason: impl Into<String>) -> SessionError {
    AcquisitionFailure::Verify {
        reason: reason.into(),
    }
    .into()
}

/// A service fault during the job as the job reports it.
fn fault(error: ServiceFault, credential: &carto_catalog::CredentialRef) -> SessionError {
    match error {
        ServiceFault::Session(e) => e,
        ServiceFault::SignIn => AcquisitionFailure::AuthRequired {
            credential: credential.clone(),
            reason: super::AuthReason::Refused,
        }
        .into(),
        ServiceFault::Status { status, location } => AcquisitionFailure::Transport {
            status: Some(status),
            message: format!("{location}: unexpected response"),
        }
        .into(),
        ServiceFault::Exception { code, text, .. } => AcquisitionFailure::Transport {
            status: None,
            message: format!("service exception {code}: {text}"),
        }
        .into(),
        ServiceFault::Malformed { location, what } => verify(format!("{location}: {what}")),
        ServiceFault::Unsupported(message) => verify(message),
    }
}

/// One scene of the mosaic, with what the job reads of it.
struct Scene {
    record: SceneRecord,
    item: Object,
}

/// One band window, staged.
struct Window {
    path: PathBuf,
    scene: usize,
    channel: usize,
    scale: f64,
    offset: f64,
    nodata: Option<f64>,
    data_type: String,
}

/// The composite's grid.
#[derive(Debug, Clone)]
struct Grid {
    crs: String,
    resolution: f64,
    origin: [f64; 2],
    width: usize,
    height: usize,
    lonlat: GeographicBounds,
}

impl Grid {
    fn extent(&self) -> Bbox {
        Bbox::new(
            self.origin[0],
            self.origin[1] - self.height as f64 * self.resolution,
            self.origin[0] + self.width as f64 * self.resolution,
            self.origin[1],
        )
    }

    fn geo_transform(&self) -> [f64; 6] {
        [
            self.origin[0],
            self.resolution,
            0.0,
            self.origin[1],
            0.0,
            -self.resolution,
        ]
    }
}

/// The grid of `plan`'s area at `resolution` metres: see the module docs.
fn composite_grid(area: &GeographicBounds, resolution: f64) -> Result<Grid, SessionError> {
    let crs = super::terrain::processing_crs_for(area)
        .ok_or_else(|| verify("no projected metric CRS suits this area for a composite"))?;
    let extent = envelope(
        Bbox::new(area.west, area.south, area.east, area.north),
        carto_catalog::AREA_CRS,
        &crs,
    )
    .ok_or_else(|| verify(format!("the area could not be mapped into {crs}")))?;
    let min_x = (extent.min_x / resolution).floor() * resolution;
    let max_x = (extent.max_x / resolution).ceil() * resolution;
    let min_y = (extent.min_y / resolution).floor() * resolution;
    let max_y = (extent.max_y / resolution).ceil() * resolution;
    let width = ((max_x - min_x) / resolution).round() as usize;
    let height = ((max_y - min_y) / resolution).round() as usize;
    if width == 0 || height == 0 {
        return Err(verify("the area is smaller than one pixel"));
    }
    let pixels = (width as u64).saturating_mul(height as u64);
    if pixels > MAX_COMPOSITE_PIXELS {
        return Err(AcquisitionFailure::SizeCap {
            bytes: pixels.saturating_mul(4),
            cap: MAX_COMPOSITE_PIXELS * 4,
        }
        .into());
    }
    let snapped = Bbox::new(min_x, min_y, max_x, max_y);
    let lonlat = envelope(snapped, &crs, carto_catalog::AREA_CRS)
        .map(GeographicBounds::from_bbox)
        .unwrap_or(*area);
    Ok(Grid {
        crs,
        resolution,
        origin: [min_x, max_y],
        width,
        height,
        lonlat,
    })
}

/// The exact envelope of `rect` (in `from`) mapped into `to`: 33 points on
/// each edge, unpadded. `None` when a point does not map.
pub(super) fn envelope(rect: Bbox, from: &str, to: &str) -> Option<Bbox> {
    const N: usize = 32;
    let mut points = Vec::with_capacity(4 * (N + 1));
    for i in 0..=N {
        let t = i as f64 / N as f64;
        let x = rect.min_x + t * (rect.max_x - rect.min_x);
        let y = rect.min_y + t * (rect.max_y - rect.min_y);
        points.extend([
            [x, rect.min_y],
            [x, rect.max_y],
            [rect.min_x, y],
            [rect.max_x, y],
        ]);
    }
    let mapped = carto_data::transform_points(&points, from, to);
    let mut out = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    for p in mapped {
        let [x, y] = p?;
        out = [out[0].min(x), out[1].min(y), out[2].max(x), out[3].max(y)];
    }
    let bbox = Bbox::new(out[0], out[1], out[2], out[3]);
    bbox.is_valid().then_some(bbox)
}

fn text(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

/// The scene record of `item`: what the snapshot lists of it.
fn record_of(item: &Object, collection: &StacCollection) -> Result<SceneRecord, SessionError> {
    if item
        .get("collection")
        .is_some_and(|id| id.as_str() != Some(&collection.collection_id))
    {
        return Err(verify("the STAC item belongs to a different collection"));
    }
    let candidate = scene_candidate(item, collection).map_err(|e| verify(e.to_string()))?;
    if let Some(problem) = &candidate.problem {
        return Err(verify(format!("item {}: {problem}", candidate.item_id)));
    }
    let processing_level = item
        .get("properties")
        .and_then(|p| {
            text(p.get("processing:level"))
                .or_else(|| text(p.get("s2:processing_baseline")).map(|b| format!("baseline {b}")))
        })
        .or_else(|| collection.processing_level.clone());
    let processing_level = candidate
        .landsat
        .as_ref()
        .map(|l| l.level.clone())
        .or(processing_level);
    Ok(SceneRecord {
        landsat: candidate.landsat,
        item_id: candidate.item_id,
        collection: candidate.collection,
        datetime: candidate.datetime,
        cloud_cover: candidate.cloud_cover,
        processing_level,
        epsg: candidate.epsg,
        coverage: None,
        assets: candidate.assets,
    })
}

/// Why `now` differs from the `pinned` identity of the same item.
fn changed_from(pinned: &SceneRecord, now: &SceneRecord) -> Option<String> {
    if (pinned.landsat.is_some() || now.landsat.is_some())
        && (pinned.landsat != now.landsat || pinned.assets != now.assets)
    {
        return Some(
            "the reviewed Landsat edition, footprint, QA_PIXEL or band calibration changed".into(),
        );
    }
    if pinned.datetime != now.datetime {
        return Some(format!(
            "its datetime is {} (was {})",
            now.datetime.as_deref().unwrap_or("none"),
            pinned.datetime.as_deref().unwrap_or("none")
        ));
    }
    if pinned.epsg != now.epsg {
        return Some("its CRS (proj:epsg) changed".into());
    }
    if let Some(evidence) = &pinned.coverage {
        let prior = pinned
            .assets
            .iter()
            .find(|a| a.key == "scl" && a.role == "info");
        if evidence.scene_id != pinned.item_id
            || evidence.asset_key != "scl"
            || prior.is_none()
            || prior
                != now
                    .assets
                    .iter()
                    .find(|a| a.key == "scl" && a.role == "info")
        {
            return Some("the reviewed classification mask changed".into());
        }
    }
    for asset in pinned.assets.iter().filter(|a| a.role != "info") {
        let Some(current) = now.assets.iter().find(|a| a.role == asset.role) else {
            return Some(format!("its {} band is gone", asset.role));
        };
        if current.radiometry != asset.radiometry {
            return Some(format!(
                "its {} band scale, offset, data type or NoData value changed",
                asset.role
            ));
        }
        if current.href != asset.href {
            return Some(format!("its {} band moved to {}", asset.role, current.href));
        }
        if current.published_checksum != asset.published_checksum {
            return Some(format!("its {} band's file:checksum changed", asset.role));
        }
        if current.published_size != asset.published_size {
            return Some(format!("its {} band's file:size changed", asset.role));
        }
    }
    None
}

/// The plan's imagery request (a STAC plan always has one).
fn imagery(plan: &AcquisitionPlan) -> ImageryRequest {
    plan.service_options
        .as_ref()
        .and_then(|o| o.imagery.clone())
        .unwrap_or_default()
}

/// `resolve_release`: the scenes, in mosaic order, and the documents read.
fn resolve_scenes(
    plan: &AcquisitionPlan,
    endpoint: &ServiceEndpoint,
    collection: &StacCollection,
    cx: &mut StageContext<'_>,
) -> Result<(Vec<Scene>, Vec<ResolvedAsset>, String), SessionError> {
    let request = imagery(plan);
    let credential = plan.credential.clone();
    let client_rules = Client {
        credential: &plan.credential,
    };
    let job_cx: &StageContext<'_> = cx;
    let mut fetch =
        |url: &str, limit: usize| -> Result<carto_data::http::HttpResponse, SessionError> {
            let http = carto_data::http::HttpRequest {
                url,
                range: None,
                if_match: None,
                bearer: None,
                limit,
                timeout: job_cx.limits().request_timeout,
            };
            let response = client_rules.send_same_origin(job_cx, http)?;
            if let Some(cache) = job_cx.checkpoint {
                cache
                    .borrow_mut()
                    .metadata_payload(response.bytes.len() as u64)
                    .map_err(failure)?;
            }
            if response.status == 206 || response.headers.contains_key("content-range") {
                return Err(verify(
                    "a partial STAC document cannot identify the requested scenes",
                ));
            }
            Ok(response)
        };
    let mut client = StacClient::new(&endpoint.service_url, collection.mode, &mut fetch);
    // Described services use a collection digest. Bundled recipes carry a
    // separately reviewed release and require their pinned scene selection.
    if !plan.release.pinned && plan.release.id.starts_with("stac-") {
        let current = client
            .collection(&collection.collection_id)
            .map_err(|e| fault(e, &credential))?;
        if crate::stac::collection_release(&current) != plan.release.id {
            return Err(AcquisitionFailure::Changed {
                location: "the STAC collection changed, describe it and review its terms again"
                    .into(),
            }
            .into());
        }
    }
    let mut scenes = Vec::new();
    let rule;
    if request.scenes.is_empty() {
        let mut search = ItemSearch::new(&collection.collection_id, plan.area.bounds);
        search.datetime = request.datetime.clone();
        let traversal = client.search(&search).map_err(|e| fault(e, &credential))?;
        let mut found: Vec<Scene> = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        for item in traversal.items {
            let Ok(record) = record_of(&item, collection) else {
                continue;
            };
            // An item a search returns twice (on two pages) is one scene.
            if !seen.insert(record.item_id.clone()) {
                continue;
            }
            if let (Some(max), Some(cloud)) = (request.max_cloud, record.cloud_cover)
                && cloud > max
            {
                continue;
            }
            if request.max_cloud.is_some() && record.cloud_cover.is_none() {
                continue;
            }
            found.push(Scene { record, item });
        }
        let newest = |a: &Scene, b: &Scene| {
            let t = |s: &Scene| {
                s.record
                    .datetime
                    .as_deref()
                    .and_then(carto_catalog::rfc3339_seconds)
                    .unwrap_or(f64::MIN)
            };
            t(b).total_cmp(&t(a))
                .then_with(|| a.record.item_id.cmp(&b.record.item_id))
        };
        match request.priority {
            ScenePriority::Newest => found.sort_by(newest),
            ScenePriority::LeastCloud => found.sort_by(|a, b| {
                let c = |s: &Scene| s.record.cloud_cover.unwrap_or(f64::MAX);
                c(a).total_cmp(&c(b)).then_with(|| newest(a, b))
            }),
        }
        let keep = request.max_scenes.unwrap_or(1).clamp(1, MAX_MOSAIC_SCENES) as usize;
        found.truncate(keep);
        rule = format!(
            "searched {} over the area{}{}, ordered {} and kept the first {}",
            collection.collection_id,
            request
                .datetime
                .as_deref()
                .map(|d| format!(" for {d}"))
                .unwrap_or_default(),
            request
                .max_cloud
                .map(|c| format!(
                    " with at most {c}% cloud (scenes without a cloud cover left out)"
                ))
                .unwrap_or_default(),
            match request.priority {
                ScenePriority::LeastCloud => "least cloud first, then newest",
                ScenePriority::Newest => "newest first",
            },
            keep
        );
        scenes = found;
    } else {
        // One walk of a static catalog for all the scenes, bounded as a
        // search is; one request per scene from an API.
        let items = client
            .items(&collection.collection_id, &request.scenes)
            .map_err(|e| match e {
                ServiceFault::Status {
                    status: 404,
                    location,
                } => {
                    // Both modes' 404 locations end with the missing id.
                    let what = request
                        .scenes
                        .iter()
                        .find(|id| location.ends_with(id.as_str()))
                        .map_or(location.clone(), |id| format!("item {id}"));
                    AcquisitionFailure::Changed {
                        location: format!("{what} of {}", collection.collection_id),
                    }
                    .into()
                }
                other => fault(other, &credential),
            })?;
        for (i, (id, item)) in request.scenes.iter().zip(items).enumerate() {
            let mut record = record_of(&item, collection)?;
            if record.item_id != *id {
                return Err(verify(format!(
                    "asked for item {id}, the API answered {}",
                    record.item_id
                )));
            }
            if let Some(pinned) = request.selection.as_ref().and_then(|s| s.scenes.get(i))
                && let Some(why) = changed_from(pinned, &record)
            {
                return Err(AcquisitionFailure::Changed {
                    location: format!("item {id} ({why}); search again"),
                }
                .into());
            }
            record.coverage = request
                .selection
                .as_ref()
                .and_then(|s| s.scenes.get(i))
                .and_then(|p| p.coverage.clone())
                .filter(|c| c.area_key == crate::stac::area_key(&plan.area));
            scenes.push(Scene { record, item });
        }
        rule = format!(
            "the {} scene(s) chosen, in the order given",
            request.scenes.len()
        );
    }
    let documents = std::mem::take(&mut client.documents);
    drop(client);
    if scenes.is_empty() {
        return Err(AcquisitionFailure::NoFeatures.into());
    }
    Ok((scenes, documents, rule))
}

/// The band facts the job applies to `scene`'s `channel`: the item's own
/// `raster:bands` when it declares them, else the collection's.
fn band_facts(scene: &Scene, band: &BandRef) -> (f64, f64, Option<f64>, String) {
    let facts = crate::stac::effective_band(&scene.item, band);
    (facts.scale, facts.offset, facts.nodata, facts.data_type)
}

/// GDAL's name of a STAC `data_type`.
fn gdal_type(data_type: &str) -> Option<&'static str> {
    Some(match data_type {
        "uint8" => "Byte",
        "int8" => "Int8",
        "uint16" => "UInt16",
        "int16" => "Int16",
        "uint32" => "UInt32",
        "int32" => "Int32",
        "float32" => "Float32",
        "float64" => "Float64",
        _ => return None,
    })
}

/// Freeze the ordered result of an otherwise mutable STAC search, including
/// effective pixel interpretation. The URL's query can select a different
/// object under the same path and validator. Only a digest leaves memory.
fn bind_scenes(
    cx: &StageContext<'_>,
    scenes: &[Scene],
    bands: [&BandRef; 3],
) -> Result<(), SessionError> {
    let Some(cache) = cx.checkpoint else {
        return Ok(());
    };
    let selection: Vec<_> = scenes
        .iter()
        .map(|scene| {
            let identity = bands.map(|band| {
                let href =
                    item_asset_href(&scene.item, &band.asset_key).map(super::checkpoint::digest);
                let (scale, offset, nodata, kind) = band_facts(scene, band);
                (
                    href,
                    scale.to_bits(),
                    offset.to_bits(),
                    nodata.map(f64::to_bits),
                    kind,
                )
            });
            (&scene.record, identity)
        })
        .collect();
    let digest = super::checkpoint::digest(serde_json::to_vec(&selection)?);
    cache
        .borrow_mut()
        .bind("stac:scenes", &digest, scenes.len() as u64)
        .map_err(failure)?;
    Ok(())
}

/// A single conditional range, including the one-byte length probe when
/// HEAD omitted Content-Length. Never retry as an unbounded GET.
fn fetch_range(
    cx: &StageContext<'_>,
    client: &Client<'_>,
    url: &str,
    etag: &str,
    start: u64,
    len: usize,
    total: Option<u64>,
) -> Result<(Vec<u8>, u64), SessionError> {
    let end = start
        .checked_add(len as u64)
        .and_then(|n| n.checked_sub(1))
        .filter(|&end| end >= start && total.is_none_or(|n| end < n))
        .ok_or_else(|| verify("invalid COG interval"))?;
    let request = carto_data::http::HttpRequest {
        range: Some((start, end)),
        if_match: Some(etag),
        ..client.request(cx, url, len)
    };
    let response = client.send_same_origin(cx, request)?;
    let changed = || AcquisitionFailure::Changed {
        location: without_query(url),
    };
    match response.status {
        404 | 410 | 412 | 416 => return Err(changed().into()),
        206 if response.header("etag") == Some(etag) => (),
        206 => return Err(changed().into()),
        _ => return Err(Client::failed(url, &response).into()),
    }
    let prefix = format!("bytes {start}-{end}/");
    let length = response
        .header("content-range")
        .and_then(|value| value.strip_prefix(&prefix))
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|&n| n > end)
        .ok_or_else(|| verify("the COG response did not match the requested interval"))?;
    if total.is_some_and(|n| length != n) {
        return Err(changed().into());
    }
    if response.bytes.len() != len
        || (response.headers.contains_key("content-length")
            && response
                .header("content-length")
                .and_then(|v| v.parse::<usize>().ok())
                != Some(len))
        || (response.headers.contains_key("content-encoding")
            && !response
                .header("content-encoding")
                .is_some_and(|v| v.eq_ignore_ascii_case("identity")))
    {
        return Err(verify("the COG range has an invalid size or encoding"));
    }
    Ok((response.bytes, length))
}

struct BandWindow {
    values: Vec<f32>,
    facts: carto_data::raster_crop::GridFacts,
    asset: ResolvedAsset,
    length: u64,
}

// The query can contain credentials. Only the public asset identity and
// the strong validator and length observed on the wire identify a preview.
pub(super) fn preview_key(href: &str, etag: &str, length: u64) -> String {
    crate::catalog_service::sha256_hex(
        format!("{}\n{etag}\n{length}", without_query(href)).as_bytes(),
    )
}

struct BandSource<'a> {
    url: &'a str,
    band: &'a BandRef,
    preview: Option<&'a str>,
}

/// All GDAL range requests pass the same ledger as the STAC search and HEAD.
/// Read the source facts while the same pinned, bounded VSI lease is alive.
fn band_window(
    cx: &mut StageContext<'_>,
    client: &Client<'_>,
    source: BandSource<'_>,
    grid: &Grid,
    control: &TerrainReadControl,
    read_bytes: &mut u64,
) -> Result<BandWindow, SessionError> {
    let BandSource { url, band, preview } = source;
    let location = without_query(url);
    let ((values, facts), asset, length) =
        pinned_window(cx, client, url, preview, control, read_bytes, |path| {
            // A VRT could cause GDAL to fetch arbitrary secondary sources.
            let reader = carto_data::RasterReader::open_geotiff(path)
                .map_err(|e| verify(format!("{location} is not a readable GeoTIFF: {e}")))?;
            let window = reader
                .read_window(
                    &grid.crs,
                    grid.extent(),
                    grid.width,
                    grid.height,
                    &[band.band_index],
                    Resampling::Nearest,
                    true,
                )
                .map_err(|e| verify(format!("{location}: the window could not be read: {e}")))?;
            let facts = carto_data::raster_crop::geotiff_grid_facts(path)
                .map_err(|e| verify(format!("{location}: {e}")))?;
            Ok((window.bands.into_iter().next().unwrap_or_default(), facts))
        })?;
    Ok(BandWindow {
        values,
        facts,
        asset,
        length,
    })
}

/// Share the approved transfer ledger, strong revision pin, and bounded range
/// reader across imagery and categorical windows. Callers open only GeoTIFF.
pub(super) fn pinned_window<T: Send>(
    cx: &mut StageContext<'_>,
    client: &Client<'_>,
    url: &str,
    preview: Option<&str>,
    control: &TerrainReadControl,
    read_bytes: &mut u64,
    read: impl FnOnce(&Path) -> Result<T, SessionError> + Send,
) -> Result<(T, ResolvedAsset, u64), SessionError> {
    let location = without_query(url);
    let probe = client.probe_capped(cx, url, None)?;
    let etag = super::pinned_files::strong(probe.etag.as_deref()).ok_or_else(|| {
        if preview.is_some() {
            AcquisitionFailure::PreviewChanged.into()
        } else if cx
            .checkpoint
            .is_some_and(|cache| cache.borrow().recorded(url))
        {
            AcquisitionFailure::Changed {
                location: location.clone(),
            }
            .into()
        } else {
            verify(format!(
                "{location} has no strong ETag, so a window of it cannot be read consistently"
            ))
        }
    })?;
    let length = match probe.length {
        Some(n) => n,
        None => fetch_range(cx, client, url, etag, 0, 1, None)?.1,
    };
    // Check before reusing a checkpoint or requesting any window. Every
    // subsequent range must match this same strong validator.
    if preview.is_some_and(|key| key != preview_key(url, etag, length)) {
        return Err(AcquisitionFailure::PreviewChanged.into());
    }
    let checkpoint = cx
        .checkpoint
        .map(|cache| {
            let key = cache.borrow_mut().bind(url, etag, length)?;
            Ok::<_, std::io::Error>((cache, key))
        })
        .transpose()
        .map_err(failure)?;
    let before = *read_bytes;
    let mut sha256 = None;
    let window = RemoteCog::with_range_reader(
        etag,
        length,
        control,
        |start, len| {
            let done = read_bytes.saturating_add(len as u64);
            if done > cx.limits().max_download_bytes {
                return Err(AcquisitionFailure::SizeCap {
                    bytes: done,
                    cap: cx.limits().max_download_bytes,
                }
                .into());
            }
            let reused = match &checkpoint {
                Some((cache, key)) => cache
                    .borrow_mut()
                    .reuse(key, start, len as u64)
                    .map_err(failure)?,
                None => None,
            };
            let bytes = if let Some(bytes) = reused {
                bytes
            } else {
                let (bytes, _) = fetch_range(cx, client, url, etag, start, len, Some(length))?;
                if let Some((cache, key)) = &checkpoint {
                    cache
                        .borrow_mut()
                        .store(key, start, &bytes)
                        .map_err(failure)?;
                }
                bytes
            };
            // A tiny GeoTIFF may fit in the first interval. Hash only bytes
            // already in hand. Revisiting evicted blocks never proves coverage.
            if start == 0 && len as u64 == length {
                sha256 = Some(crate::catalog_service::sha256_hex(&bytes));
            }
            *read_bytes = done;
            cx.bytes(done, None)?;
            Ok(bytes)
        },
        |cog| read(Path::new(&cog.vsi_path)),
    );
    let result = window.map_err(|error| match error {
        SessionError::Terrain(TerrainReadError::Cancelled) => SessionError::Cancelled,
        SessionError::Terrain(TerrainReadError::BudgetExceeded { requested, .. }) => {
            AcquisitionFailure::SizeCap {
                bytes: requested,
                cap: cx.limits().max_download_bytes,
            }
            .into()
        }
        SessionError::Terrain(e) => verify(format!("{location}: {e}")),
        other => other,
    })?;
    let asset = ResolvedAsset {
        location,
        bytes: Some(*read_bytes - before),
        sha256,
        etag: probe.etag,
        last_modified: probe.last_modified,
        bbox: None,
        pinned: None,
        item: None,
        published_checksum: None,
    };
    Ok((result, asset, length))
}

impl RasterRunner for StacImageryRunner {
    fn stages(&self) -> &'static [Stage] {
        &[
            Stage::ResolveRelease,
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
    ) -> Result<RasterDelivered, SessionError> {
        let endpoint = descriptor
            .service
            .as_ref()
            .ok_or_else(|| verify("not a service dataset"))?;
        let collection = endpoint
            .stac
            .as_ref()
            .ok_or_else(|| verify("not a STAC imagery dataset"))?;
        let request = imagery(plan);
        let paid = plan.dataset_id == carto_catalog::LANDSAT_DATASET;
        if paid != cx.aws.is_some()
            || paid
                && (collection.asset_host != carto_catalog::LANDSAT_HOST
                    || endpoint.service_url != carto_catalog::EARTH_SEARCH_API)
        {
            return Err(verify(
                "Use a separate reviewed Landsat Add and approve its AWS account.",
            ));
        }

        cx.enter(Stage::ResolveRelease)?;
        let (scenes, mut assets, rule) = resolve_scenes(plan, endpoint, collection, cx)?;
        cx.bytes(assets.len() as u64, None)?;
        let grid = composite_grid(&plan.area.bounds, collection.resolution_m)?;

        cx.enter(Stage::Download)?;
        let client = Client {
            credential: &plan.credential,
        };
        let rgb = [&collection.red, &collection.green, &collection.blue];
        bind_scenes(cx, &scenes, rgb)?;
        let quality = crate::stac::landsat::quality_band();
        let mut bands = rgb.to_vec();
        if paid {
            for scene in &scenes {
                let lineage = scene
                    .record
                    .landsat
                    .as_ref()
                    .ok_or_else(|| verify("Unverified Landsat distribution."))?;
                if !crate::stac::landsat::overlaps(lineage, &plan.area.bounds) {
                    return Err(verify(
                        "The Landsat scene footprint misses the requested area. Choose another scene. No paid requests sent.",
                    ));
                }
            }
            bands.push(&quality);
        }
        let total_assets = (scenes.len() * bands.len()) as u64;
        // Byte budget of the range reader: the job's download cap.
        let budget = cx
            .limits()
            .max_download_bytes
            .clamp(1, 2 * 1024 * 1024 * 1024);
        let control = TerrainReadControl::with_cancellation(budget, cx.cancel_flag().clone())?;
        let mut windows: Vec<Window> = Vec::new();
        let mut full_bytes: Option<u64> = Some(0);
        let mut read_bytes = 0u64;
        let mut staged_bytes = 0u64;
        let mut sources: Vec<(usize, usize, carto_data::raster_crop::GridFacts)> = Vec::new();
        let (w, h) = (grid.width, grid.height);
        let crs_wkt = carto_data::crs_wkt(&grid.crs)?;
        for (s, scene) in scenes.iter().enumerate() {
            let dir = cx
                .staging()
                .join(format!("{s:02}-{}", safe(&scene.record.item_id)));
            std::fs::create_dir_all(&dir).map_err(|error| SessionError::Write {
                path: dir.clone(),
                error,
            })?;
            for (c, band) in bands.iter().enumerate() {
                if cx.cancelled() {
                    return Err(SessionError::Cancelled);
                }
                let href = if paid {
                    scene
                        .record
                        .assets
                        .iter()
                        .find(|a| a.key == band.asset_key)
                        .map(|a| a.href.clone())
                } else {
                    item_asset_href(&scene.item, &band.asset_key)
                }
                .ok_or_else(|| {
                    verify(format!(
                        "item {} has no {} asset",
                        scene.record.item_id, band.asset_key
                    ))
                })?;
                if cx.checkpoint.is_some() {
                    // Reserve headroom for the next uncompressed Float32 grid.
                    super::checkpoint::require_space(cx.staging(), (w * h) as u64 * 4)
                        .map_err(failure)?;
                }
                let source = BandSource {
                    url: &href,
                    band,
                    preview: request
                        .selection
                        .as_ref()
                        .and_then(|s| s.preview_keys.get(&scene.record.item_id))
                        .map(|keys| keys[c].as_str()),
                };
                let BandWindow {
                    values,
                    facts,
                    mut asset,
                    length,
                } = band_window(cx, &client, source, &grid, &control, &mut read_bytes)?;
                full_bytes = full_bytes.and_then(|t| t.checked_add(length));
                // Different channels can refer to different bands of one asset.
                let path = dir.join(format!("{c}-{}.tif", safe(&band.asset_key)));
                carto_data::write_float32_geotiff(
                    &path,
                    w,
                    h,
                    grid.geo_transform(),
                    &crs_wkt,
                    &values,
                    f32::NAN,
                )?;
                let window_bytes = std::fs::metadata(&path)
                    .map_err(|error| SessionError::Write {
                        path: path.clone(),
                        error,
                    })?
                    .len();
                if let Some(cache) = cx.checkpoint {
                    cache.borrow_mut().staged(window_bytes).map_err(failure)?;
                }
                staged_bytes = staged_bytes.saturating_add(window_bytes);
                if staged_bytes > MAX_STAGED_WINDOW_BYTES {
                    return Err(AcquisitionFailure::SizeCap {
                        bytes: staged_bytes,
                        cap: MAX_STAGED_WINDOW_BYTES,
                    }
                    .into());
                }
                let (scale, offset, nodata, data_type) = band_facts(scene, band);
                sources.push((s, c, facts));
                asset.published_checksum = scene
                    .record
                    .assets
                    .iter()
                    .find(|a| a.key == band.asset_key)
                    .and_then(|a| a.published_checksum.clone());
                assets.push(asset);
                windows.push(Window {
                    path,
                    scene: s,
                    channel: c,
                    scale,
                    offset,
                    nodata,
                    data_type,
                });
            }
        }

        cx.enter(Stage::Verify)?;
        cx.bytes(0, Some(total_assets))?;
        let mut any_valid = false;
        for (i, (window, (s, c, facts))) in windows.iter().zip(&sources).enumerate() {
            let scene = &scenes[*s];
            let band = bands[*c];
            let name = format!("item {} band {}", scene.record.item_id, band.asset_key);
            let staged = carto_data::raster_crop::grid_facts(&window.path)
                .map_err(|e| verify(format!("{name}: the staged window is unreadable: {e}")))?;
            let info = carto_data::raster_info(&window.path)
                .map_err(|e| verify(format!("{name}: {e}")))?;
            if staged.bands != 1 || info.width != w || info.height != h {
                return Err(verify(format!(
                    "{name}: the staged window is not one band of {w} × {h}"
                )));
            }
            if facts.epsg.is_none() || facts.epsg != scene.record.epsg {
                return Err(verify(format!(
                    "{name}: the file's CRS ({}) is not the item's proj:epsg ({})",
                    facts
                        .epsg
                        .map_or_else(|| "unknown".to_string(), |e| format!("EPSG:{e}")),
                    scene
                        .record
                        .epsg
                        .map_or_else(|| "unknown".to_string(), |e| format!("EPSG:{e}"))
                )));
            }
            if let Some(expected) = gdal_type(&window.data_type)
                && facts.band_type.as_deref() != Some(expected)
            {
                return Err(verify(format!(
                    "{name}: the file is {} but the item declares {}",
                    facts.band_type.as_deref().unwrap_or("unknown"),
                    window.data_type
                )));
            }
            // The file's nodata must be the declared one (when both are
            // known): a different one would count fill as data, or data
            // as fill.
            if let (Some(declared), Some(file)) = (window.nodata, facts.nodata)
                && declared != file
                && !(declared.is_nan() && file.is_nan())
            {
                return Err(verify(format!(
                    "{name}: the file's nodata is {file} but the item declares {declared}"
                )));
            }
            let reader = carto_data::RasterReader::open(&window.path)?;
            let read = reader.read_window(
                &grid.crs,
                grid.extent(),
                w,
                h,
                &[1],
                Resampling::Nearest,
                true,
            )?;
            let values = &read.bands[0];
            let valid = values
                .iter()
                .any(|v| v.is_finite() && window.nodata.is_none_or(|n| f64::from(*v) != n));
            any_valid |= valid;
            cx.bytes(i as u64 + 1, Some(total_assets))?;
        }
        if !any_valid {
            return Err(verify(
                "no scene has a valid sample in the area (every window is nodata)",
            ));
        }

        cx.enter(Stage::ClipWrite)?;
        let out = cx.staging().join("composite.tif");
        let mut records: Vec<SceneRecord> = scenes.iter().map(|s| s.record.clone()).collect();
        let applied = composite(&grid, &windows, &mut records, &request.stretch, &out, cx)?;
        let stretch_text = match request.stretch {
            DisplayStretch::Percentile { low, high } => format!(
                "stretched each band from percentile {low} to percentile {high} of the composited \
                 values: red {:.4}–{:.4}, green {:.4}–{:.4}, blue {:.4}–{:.4}",
                applied[0][0],
                applied[0][1],
                applied[1][0],
                applied[1][1],
                applied[2][0],
                applied[2][1]
            ),
            DisplayStretch::Fixed { min, max } => {
                format!("stretched every band from {min} to {max}")
            }
        };
        let scale_text = windows
            .iter()
            .filter(|w| w.channel == 0)
            .map(|w| {
                format!(
                    "{} × {} + {}",
                    scenes[w.scene].record.item_id, w.scale, w.offset
                )
            })
            .collect::<Vec<_>>()
            .join("; ");
        let full = match full_bytes {
            Some(n) => format!("{n} bytes"),
            None => "an unknown number of bytes".into(),
        };
        let transformations = vec![
            format!(
                "{rule}: {}",
                records
                    .iter()
                    .map(|r| r.item_id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            format!(
                "AOI-local windows of each band; full assets were not downloaded separately \
                 ({read_bytes} window bytes processed, full assets {full})"
            ),
            if paid {
                "Landsat Collection 2 OLI. Applied each asset's scale and offset. QA_PIXEL bits 0–5 exclude fill, dilated cloud, cirrus, cloud, shadow and snow. Alpha also excludes missing RGB. USGS AWS S3 Requester Pays.".into()
            } else {
                format!(
                    "values are raw × scale + offset as each item declares ({scale_text}); no cloud \
                 masking and no reflectance conversion beyond that"
                )
            },
            if records.len() > 1 {
                format!(
                    "a composite of {} scenes, not one observation: {FIRST_VALID_RULE}",
                    records.len()
                )
            } else {
                "one scene".to_string()
            },
            stretch_text,
            format!(
                "resampled (nearest) onto {} at {} m from ({}, {}), {} × {} pixels; alpha 0 \
                 where a band has no value",
                grid.crs, grid.resolution, grid.origin[0], grid.origin[1], w, h
            ),
        ];
        let delivered_detail = format!(
            "{} m pixels in {}, {}×{}",
            grid.resolution, grid.crs, grid.width, grid.height
        );
        Ok(RasterDelivered {
            geotiff: out,
            bands: 4,
            assets,
            delivered_detail: Some(delivered_detail),
            delivered_area: grid.lonlat,
            transformations,
            completeness: Completeness::Complete,
            style: RasterStyle::default_for(4, Some(4)),
            ogc_imagery: None,
            imagery: Some(ImageryDelivered {
                scenes: records,
                priority: request.priority,
                rule: FIRST_VALID_RULE.into(),
                stretch: request.stretch,
                stretch_applied: applied,
                grid: CompositeGrid {
                    crs: grid.crs.clone(),
                    resolution_m: grid.resolution,
                    origin: grid.origin,
                    width: grid.width as u64,
                    height: grid.height as u64,
                    lonlat: grid.lonlat,
                },
                materialisation: AOI_WINDOW.into(),
            }),
        })
    }
}

/// `name` reduced to `[A-Za-z0-9._-]`, for a staging path.
fn safe(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .take(80)
        .collect();
    let s = s.trim_start_matches('.').to_string();
    if s.is_empty() { "x".into() } else { s }
}

/// Read rows `y..y + rows` of a staged window, physical values (NaN where
/// no data).
fn window_rows(
    window: &Window,
    grid: &Grid,
    y: usize,
    rows: usize,
) -> Result<Vec<f32>, SessionError> {
    let reader = carto_data::RasterReader::open(&window.path)?;
    let top = grid.origin[1] - y as f64 * grid.resolution;
    let extent = Bbox::new(
        grid.origin[0],
        top - rows as f64 * grid.resolution,
        grid.origin[0] + grid.width as f64 * grid.resolution,
        top,
    );
    let read = reader.read_window(
        &grid.crs,
        extent,
        grid.width,
        rows,
        &[1],
        Resampling::Nearest,
        true,
    )?;
    let mut values = read.bands.into_iter().next().unwrap_or_default();
    for v in &mut values {
        if !v.is_finite() || window.nodata.is_some_and(|n| f64::from(*v) == n) {
            *v = f32::NAN;
        } else {
            *v = reflectance(*v, window.scale, window.offset);
        }
    }
    Ok(values)
}

/// Rows `y..y + rows` of the mosaic: at each pixel, all three channels of
/// the first scene (in scene order) whose red, green and blue are all
/// valid there. A pixel never mixes bands from different scenes (a
/// scene's bands can have different nodata footprints, at swath edges
/// say), so every opaque pixel is one observation.
fn mosaic_rows(
    grid: &Grid,
    windows: &[Window],
    scenes: usize,
    y: usize,
    rows: usize,
    mut counts: Option<&mut [u64]>,
) -> Result<[Vec<f32>; 3], SessionError> {
    let cells = grid.width * rows;
    let mut out = [
        vec![f32::NAN; cells],
        vec![f32::NAN; cells],
        vec![f32::NAN; cells],
    ];
    let mut filled = vec![false; cells];
    for scene in 0..scenes {
        let mut channels: Vec<Vec<f32>> = Vec::with_capacity(3);
        for c in 0..3 {
            let Some(window) = windows.iter().find(|w| w.scene == scene && w.channel == c) else {
                break;
            };
            channels.push(window_rows(window, grid, y, rows)?);
        }
        // A scene missing a channel's window contributes nothing.
        if channels.len() != 3 {
            continue;
        }
        let quality = windows
            .iter()
            .find(|w| w.scene == scene && w.channel == 3)
            .map(|w| window_rows(w, grid, y, rows))
            .transpose()?;
        for i in 0..cells {
            if filled[i]
                || quality
                    .as_ref()
                    .is_some_and(|q| !q[i].is_finite() || (q[i] as u16 & 0x3f) != 0)
            {
                continue;
            }
            let (r, g, b) = (channels[0][i], channels[1][i], channels[2][i]);
            if r.is_finite() && g.is_finite() && b.is_finite() {
                out[0][i] = r;
                out[1][i] = g;
                out[2][i] = b;
                filled[i] = true;
                if let Some(ref mut n) = counts {
                    n[scene] += 1;
                }
            }
        }
    }
    Ok(out)
}

/// The value at percentile `p` (0–100) of a histogram of `bins` buckets
/// over `[lo, hi]` holding `count` values.
fn percentile(hist: &[u64], lo: f64, hi: f64, count: u64, p: f64) -> f64 {
    if count == 0 || hi <= lo {
        return lo;
    }
    let target = ((p / 100.0) * count as f64).clamp(0.0, count as f64);
    let width = (hi - lo) / hist.len() as f64;
    let mut seen = 0u64;
    for (i, n) in hist.iter().enumerate() {
        if *n > 0 && (seen + n) as f64 >= target {
            let within = if *n == 0 {
                0.0
            } else {
                (target - seen as f64) / *n as f64
            };
            return lo + (i as f64 + within.clamp(0.0, 1.0)) * width;
        }
        seen += n;
    }
    hi
}

/// Write the RGBA composite to `out`; returns the per-band range used.
fn composite(
    grid: &Grid,
    windows: &[Window],
    records: &mut [SceneRecord],
    stretch: &DisplayStretch,
    out: &Path,
    cx: &mut StageContext<'_>,
) -> Result<[[f64; 2]; 3], SessionError> {
    let scenes = records.len();
    let mut counts = vec![0; scenes];
    let strips = grid.height.div_ceil(STRIP_ROWS);
    // The range per band: fixed, or two passes over the strips (min/max,
    // then a histogram), never the whole raster in memory.
    let applied: [[f64; 2]; 3] = match *stretch {
        DisplayStretch::Fixed { min, max } => [[min, max]; 3],
        DisplayStretch::Percentile { low, high } => {
            let mut range = [[f64::INFINITY, f64::NEG_INFINITY]; 3];
            for strip in 0..strips {
                let y = strip * STRIP_ROWS;
                let rows = STRIP_ROWS.min(grid.height - y);
                let m = mosaic_rows(grid, windows, scenes, y, rows, None)?;
                for (c, values) in m.iter().enumerate() {
                    for v in values.iter().filter(|v| v.is_finite()) {
                        range[c][0] = range[c][0].min(f64::from(*v));
                        range[c][1] = range[c][1].max(f64::from(*v));
                    }
                }
                if cx.cancelled() {
                    return Err(SessionError::Cancelled);
                }
            }
            const BINS: usize = 4096;
            let mut hist = [vec![0u64; BINS], vec![0u64; BINS], vec![0u64; BINS]];
            let mut counts = [0u64; 3];
            for strip in 0..strips {
                let y = strip * STRIP_ROWS;
                let rows = STRIP_ROWS.min(grid.height - y);
                let m = mosaic_rows(grid, windows, scenes, y, rows, None)?;
                for (c, values) in m.iter().enumerate() {
                    let [lo, hi] = range[c];
                    for v in values.iter().filter(|v| v.is_finite()) {
                        let t = if hi > lo {
                            ((f64::from(*v) - lo) / (hi - lo) * BINS as f64) as usize
                        } else {
                            0
                        };
                        hist[c][t.min(BINS - 1)] += 1;
                        counts[c] += 1;
                    }
                }
                if cx.cancelled() {
                    return Err(SessionError::Cancelled);
                }
            }
            let mut applied = [[0.0; 2]; 3];
            for c in 0..3 {
                let [lo, hi] = range[c];
                if counts[c] == 0 {
                    applied[c] = [0.0, 1.0];
                    continue;
                }
                let a = percentile(&hist[c], lo, hi, counts[c], low);
                let b = percentile(&hist[c], lo, hi, counts[c], high);
                applied[c] = if b > a {
                    [a, b]
                } else {
                    [lo, hi.max(lo + 1e-9)]
                };
            }
            applied
        }
    };
    let crs_wkt = carto_data::crs_wkt(&grid.crs)?;
    let layout = carto_data::GeoTiffLayout {
        width: grid.width as u32,
        height: grid.height as u32,
        alpha: true,
        bits: 8,
        compression: carto_data::TiffCompression::Deflate,
    };
    let mut writer =
        carto_data::GeoTiffWriter::create(out, layout, grid.geo_transform(), &crs_wkt, 72.0)?;
    cx.bytes(0, Some(strips as u64))?;
    for strip in 0..strips {
        let y = strip * STRIP_ROWS;
        let rows = STRIP_ROWS.min(grid.height - y);
        let m = mosaic_rows(grid, windows, scenes, y, rows, Some(&mut counts))?;
        let mut rgba = vec![0u8; grid.width * rows * 4];
        for i in 0..grid.width * rows {
            let mut all = true;
            for c in 0..3 {
                let v = m[c][i];
                if !v.is_finite() {
                    all = false;
                    continue;
                }
                rgba[i * 4 + c] = display_channel(v, applied[c]);
            }
            rgba[i * 4 + 3] = if all { 255 } else { 0 };
            if !all {
                rgba[i * 4] = 0;
                rgba[i * 4 + 1] = 0;
                rgba[i * 4 + 2] = 0;
            }
        }
        writer.write_strip(y as u32, rows as u32, &rgba)?;
        cx.bytes(strip as u64 + 1, Some(strips as u64))?;
    }
    writer.finish()?;
    if records.iter().any(|r| r.landsat.is_some()) && counts.iter().all(|n| *n == 0) {
        return Err(verify(
            "No valid Landsat pixels in the requested window after QA_PIXEL and RGB nodata filtering.",
        ));
    }
    for (record, n) in records.iter_mut().zip(counts) {
        if let Some(l) = &mut record.landsat {
            l.valid_pixels = Some(n);
        }
    }
    Ok(applied)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(dir: &Path, grid: &Grid, scene: usize, channel: usize, values: &[f32]) -> Window {
        let path = dir.join(format!("{scene}-{channel}.tif"));
        let wkt = carto_data::crs_wkt(&grid.crs).unwrap();
        carto_data::write_float32_geotiff(
            &path,
            grid.width,
            grid.height,
            grid.geo_transform(),
            &wkt,
            values,
            f32::NAN,
        )
        .unwrap();
        Window {
            path,
            scene,
            channel,
            scale: 1.0,
            offset: 0.0,
            nodata: Some(0.0),
            data_type: "uint16".into(),
        }
    }

    /// Scene 0's blue is nodata at pixel 0 while its red and green are
    /// valid; scene 1 covers pixel 0 in every band. Pixel 0 must be all
    /// scene 1 (never scene 0's red with scene 1's blue), pixel 1 all
    /// scene 0.
    #[test]
    fn mosaic_never_mixes_bands_from_different_scenes() {
        let dir = tempfile::tempdir().unwrap();
        let grid = Grid {
            crs: "EPSG:32632".into(),
            resolution: 10.0,
            origin: [500_000.0, 5_000_020.0],
            width: 2,
            height: 2,
            lonlat: GeographicBounds {
                west: 9.0,
                south: 45.0,
                east: 9.001,
                north: 45.001,
            },
        };
        let windows = vec![
            window(dir.path(), &grid, 0, 0, &[100.0, 101.0, 0.0, 0.0]),
            window(dir.path(), &grid, 0, 1, &[110.0, 111.0, 0.0, 0.0]),
            window(dir.path(), &grid, 0, 2, &[0.0, 121.0, 0.0, 0.0]),
            window(dir.path(), &grid, 1, 0, &[200.0, 201.0, 202.0, 0.0]),
            window(dir.path(), &grid, 1, 1, &[210.0, 211.0, 212.0, 0.0]),
            window(dir.path(), &grid, 1, 2, &[220.0, 221.0, 222.0, 0.0]),
        ];
        let [r, g, b] = mosaic_rows(&grid, &windows, 2, 0, 2, None).unwrap();
        assert_eq!([r[0], g[0], b[0]], [200.0, 210.0, 220.0]);
        assert_eq!([r[1], g[1], b[1]], [101.0, 111.0, 121.0]);
        assert_eq!([r[2], g[2], b[2]], [202.0, 212.0, 222.0]);
        assert!(r[3].is_nan() && g[3].is_nan() && b[3].is_nan());
    }
}
