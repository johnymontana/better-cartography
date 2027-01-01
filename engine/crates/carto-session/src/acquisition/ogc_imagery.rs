//! The runners of WMS and WMTS imagery (#348).
//!
//! [`OgcImageryRunner`] stores the service's image for the plan's area:
//!
//! - `resolve_release`: the capabilities read again; the layer, style,
//!   CRS, format, dimension values and (WMTS) tile matrix set must still be
//!   offered, else [`AcquisitionFailure::Changed`] ("describe the service
//!   again"). The document is the snapshot's first asset.
//! - `list_tiles` (WMTS only): the plan's matrix and the tiles covering the
//!   area in it ([`carto_catalog::tile_range`]).
//! - `download`: one GetMap per chunk ([`carto_catalog::wms_chunks`] at
//!   min(MaxWidth, 2048) × min(MaxHeight, 2048)) or one GetTile per tile,
//!   in order, through the job's client: cancelled with the job, bounded by
//!   its limits, redirects followed only on the service's own origin, one
//!   429 waited out, 401/403 [`AcquisitionFailure::AuthRequired`] (never
//!   throttled, never a service exception). Each body goes to staging.
//! - `verify`: every body is checked before it is decoded: an XML
//!   `ServiceExceptionReport` or `ows:ExceptionReport` in a 200 fails
//!   `transport` ("service exception <code>: <text>"); the Content-Type
//!   must be an image of the requested FORMAT, the magic bytes (PNG
//!   `89 50 4E 47`, JPEG `FF D8 FF`) must match it, and the decoded size
//!   must be the chunk's or the tile's. An `INIMAGE` exception (the error
//!   drawn into a picture) cannot be told from imagery by its bytes; only a
//!   format or size mismatch is refused. A 404 or 204, or an exception, for
//!   one chunk or tile is a missing tile: it stays transparent and the
//!   result is `Completeness::Partial` naming it (at most ten names, then
//!   "and N more"); the job fails `verify` ("incomplete: …") unless the
//!   plan's `keep_partial` is set.
//! - `clip_write`: the chunks or tiles are mosaicked into
//!   `staging/imagery.tif` with [`carto_data::GeoTiffWriter`] (RGBA 8-bit,
//!   the service CRS, geotransform `x0 = minx, dx = pixel, y0 = maxy,
//!   dy = −pixel`), one chunk or tile row at a time: the whole image is
//!   never in memory. WMTS output is cropped to the area's pixels; WMS
//!   asks for exactly them. The GeoTIFF stays in the service CRS; the
//!   renderer reprojects.
//!
//! [`OgcImageryLiveRunner`] adds a live link instead (the plan's storage is
//! `live`): `resolve_release` as above, `verify` one 64×64 GetMap (or one
//! tile) at the area's centre through the same checks, then `add_layer`
//! with a [`carto_core::RasterSource::OgcService`], which the renderer
//! reads through GDAL's WMS/WMTS drivers without a package cache. The job
//! itself never uses those drivers.
//!
//! # Axis order
//!
//! Each rule is stated where the request is built, with a literal-URL test:
//! WMS 1.1.1 `BBOX` is always x,y (`minx,miny,maxx,maxy`, longitude first
//! for EPSG:4326); WMS 1.3.0 `BBOX` follows the CRS's axis order (EPSG:4326
//! is `minlat,minlon,maxlat,maxlon`, CRS:84 is lon/lat, EPSG:2056 E,N,
//! EPSG:31467 N,E); a WMTS `TopLeftCorner` follows its `SupportedCRS`
//! (normalised to x,y when the capabilities are read).

use carto_catalog::{
    AcquisitionPlan, Completeness, DatasetDescriptor, GeographicBounds, ImageryAxisOrder,
    OgcImageryDelivery, OgcImageryPlan, ResolvedAsset, ServiceKind, Stage, TileMatrix, tile_range,
    wms_chunks,
};

use carto_data::map_image::{MapImage, decode_map_image, sniff_image};

use super::pinned_files::Client;
use super::raster_commit::{RasterDelivered, RasterLinkDelivered, RasterLinkRunner, RasterRunner};
use super::runner::{StageContext, without_query};
use super::{AcquisitionFailure, utc_today};
use crate::SessionError;
use crate::catalog_imagery::{
    MAX_GETMAP_SIDE, format_family, imagery_capabilities_url, parse_wms_capabilities,
    parse_wmts_capabilities, same_authority, short,
};
use crate::catalog_service::{self as service, ServiceFault, service_exception};

/// The most bytes of one GetMap or GetTile answer read (a 2048² PNG of
/// noise is about 16 MiB).
pub(crate) const IMAGE_LIMIT: usize = 32 * 1024 * 1024;
/// The live link's probe image, either side.
const PROBE_PX: u32 = 64;
/// Missing tiles named in a partial result before "and N more".
const MAX_NAMED_MISSING: usize = 10;

pub(crate) struct OgcImageryRunner;
pub(crate) struct OgcImageryLiveRunner;

fn verify_failure(reason: impl Into<String>) -> SessionError {
    AcquisitionFailure::Verify {
        reason: reason.into(),
    }
    .into()
}

fn changed(url: &str, what: &str) -> SessionError {
    AcquisitionFailure::Changed {
        location: format!("{url} ({what}; describe the service again)"),
    }
    .into()
}

/// `v` as a query number: Rust's shortest round-trip form.
fn num(v: f64) -> String {
    format!("{v}")
}

/// The WMS `BBOX` of `extent` (x/y, `[minx, miny, maxx, maxy]`) for the
/// plan's version and CRS.
pub(crate) fn wms_bbox(version: &str, axis: ImageryAxisOrder, extent: [f64; 4]) -> String {
    let [x0, y0, x1, y1] = extent;
    if version == "1.1.1" {
        // WMS 1.1.1 (§7.2.3.6): BBOX is always minx,miny,maxx,maxy in x,y
        // (easting/longitude first), whatever the SRS's definition says.
        return format!("{},{},{},{}", num(x0), num(y0), num(x1), num(y1));
    }
    match axis {
        // WMS 1.3.0 (§6.7.4): BBOX follows the CRS's axis order. A
        // north-first CRS (EPSG:4326, EPSG:31467) is miny,minx,maxy,maxx.
        ImageryAxisOrder::NorthEast => {
            format!("{},{},{},{}", num(y0), num(x0), num(y1), num(x1))
        }
        // An east-first CRS (CRS:84, EPSG:2056, EPSG:3857) is x,y.
        ImageryAxisOrder::EastNorth => {
            format!("{},{},{},{}", num(x0), num(y0), num(x1), num(y1))
        }
    }
}

/// `CRS:84` for CRS84 as WMS names it; otherwise the advertised identifier.
fn wms_crs_value(plan: &OgcImageryPlan) -> String {
    if plan.crs.code == "OGC:CRS84" && plan.version == "1.3.0" {
        "CRS:84".into()
    } else {
        plan.crs.identifier.clone()
    }
}

/// One GetMap request of `extent` at `width × height` pixels.
pub(crate) fn get_map_url(
    base: &str,
    plan: &OgcImageryPlan,
    extent: [f64; 4],
    width: u32,
    height: u32,
) -> String {
    let v13 = plan.version == "1.3.0";
    let q = service::query_value;
    let mut url = format!(
        "{base}?SERVICE=WMS&VERSION={}&REQUEST=GetMap&LAYERS={}&STYLES={}&{}={}&BBOX={}\
         &WIDTH={width}&HEIGHT={height}&FORMAT={}&TRANSPARENT={}&EXCEPTIONS={}",
        plan.version,
        q(&plan.layer),
        q(&plan.style),
        if v13 { "CRS" } else { "SRS" },
        q(&wms_crs_value(plan)),
        wms_bbox(&plan.version, plan.crs.axis_order, extent),
        q(&plan.format),
        if plan.transparent { "TRUE" } else { "FALSE" },
        // XML exceptions, never INIMAGE: an error must not look like a map.
        if v13 {
            "XML".to_string()
        } else {
            q("application/vnd.ogc.se_xml")
        },
    );
    // Dimensions only when the plan sets them.
    if let Some(time) = &plan.time {
        url.push_str(&format!("&TIME={}", q(time)));
    }
    if let Some(elevation) = &plan.elevation {
        url.push_str(&format!("&ELEVATION={}", q(elevation)));
    }
    url
}

/// One tile's URL: the ResourceURL template when there is one, else the
/// KVP GetTile.
pub(crate) fn get_tile_url(
    plan: &OgcImageryPlan,
    template: Option<&str>,
    kvp: Option<&str>,
    matrix: &str,
    row: u32,
    col: u32,
) -> Option<String> {
    let set = plan.tile_matrix_set.as_deref().unwrap_or_default();
    if let Some(t) = template {
        let mut url = t
            .replace("{TileMatrixSet}", &service::path_segment(set))
            .replace("{TileMatrix}", &service::path_segment(matrix))
            .replace("{TileRow}", &row.to_string())
            .replace("{TileCol}", &col.to_string())
            .replace("{Style}", &service::path_segment(&plan.style));
        for (name, value) in [("Time", &plan.time), ("Elevation", &plan.elevation)] {
            if let Some(v) = value {
                url = url.replace(&format!("{{{name}}}"), &service::path_segment(v));
            }
        }
        // Any other placeholder cannot be filled.
        return (!url.contains(['{', '}'])).then_some(url);
    }
    let q = service::query_value;
    let mut url = format!(
        "{}?SERVICE=WMTS&REQUEST=GetTile&VERSION=1.0.0&LAYER={}&STYLE={}&FORMAT={}\
         &TILEMATRIXSET={}&TILEMATRIX={}&TILEROW={row}&TILECOL={col}",
        kvp?,
        q(&plan.layer),
        q(&plan.style),
        q(&plan.format),
        q(set),
        q(matrix),
    );
    if let Some(time) = &plan.time {
        url.push_str(&format!("&TIME={}", q(time)));
    }
    if let Some(elevation) = &plan.elevation {
        url.push_str(&format!("&ELEVATION={}", q(elevation)));
    }
    Some(url)
}

/// What one image request gave.
enum Answer {
    Image(MapImage),
    /// A missing tile or chunk (404, 204), and why.
    Missing(String),
    /// An XML exception in the answer: `(code, text)`.
    Exception(String, String),
}

/// An exception as the job's failure, or (keeping a partial result) a
/// missing tile.
fn exception_or_missing(
    keep_partial: bool,
    url: &str,
    code: String,
    text: String,
) -> Result<String, SessionError> {
    if keep_partial {
        return Ok(format!("service exception {code}: {text}"));
    }
    Err(AcquisitionFailure::Transport {
        status: Some(200),
        message: format!("{}: service exception {code}: {text}", without_query(url)),
    }
    .into())
}

/// Neither capabilities nor images are requested as byte ranges. Keeping
/// missing tiles does not authorize accepting a fragment as a whole tile.
fn require_whole_response(response: &carto_data::http::HttpResponse) -> Result<(), SessionError> {
    if response.status == 206 || response.headers.contains_key("content-range") {
        return Err(verify_failure(
            "the service returned a partial response for a complete document request",
        ));
    }
    Ok(())
}

/// One GET for an image, verified as the module documentation says. A
/// 401/403 is `AuthRequired`, a 429 throttled (both from the client); a
/// 404/204 or an exception is a missing tile.
fn fetch_image(
    cx: &StageContext<'_>,
    client: &Client<'_>,
    url: &str,
    format: &str,
    size: (u32, u32),
    bytes: &mut u64,
    assets: &mut Vec<ResolvedAsset>,
) -> Result<Answer, SessionError> {
    let cap = cx.limits().max_download_bytes;
    let remaining = cap.saturating_sub(*bytes);
    if remaining == 0 {
        return Err(AcquisitionFailure::SizeCap {
            bytes: bytes.saturating_add(1),
            cap,
        }
        .into());
    }
    let limit = remaining.min(IMAGE_LIMIT as u64) as usize;
    let response = client.send_same_origin(cx, client.request(cx, url, limit))?;
    require_whole_response(&response)?;
    *bytes += response.bytes.len() as u64;
    if *bytes > cx.limits().max_download_bytes {
        return Err(AcquisitionFailure::SizeCap {
            bytes: *bytes,
            cap: cx.limits().max_download_bytes,
        }
        .into());
    }
    if let Some((code, text)) = service_exception(&response.bytes) {
        return Ok(Answer::Exception(code, text));
    }
    match response.status {
        204 | 404 => return Ok(Answer::Missing(format!("HTTP {}", response.status))),
        200..=299 => {}
        _ => return Err(Client::failed(url, &response).into()),
    }
    let expected = format_family(format);
    let content_type = response
        .header("content-type")
        .unwrap_or_default()
        .to_ascii_lowercase();
    let location = without_query(url);
    if !content_type.starts_with("image/") || format_family(&content_type) != expected {
        return Err(verify_failure(format!(
            "{location}: the answer is {}, not the {expected} asked for",
            if content_type.is_empty() {
                "untyped"
            } else {
                content_type.as_str()
            }
        )));
    }
    if sniff_image(&response.bytes) != Some(expected) {
        return Err(verify_failure(format!(
            "{location}: the bytes are not {expected} (their signature does not match)"
        )));
    }
    assets.push(ResolvedAsset {
        location: location.clone(),
        bytes: Some(response.bytes.len() as u64),
        sha256: Some(service::sha256_hex(&response.bytes)),
        etag: response.header("etag").map(str::to_owned),
        last_modified: response.header("last-modified").map(str::to_owned),
        bbox: None,
        pinned: None,
        item: None,
        published_checksum: None,
    });
    let image =
        decode_map_image(response.bytes).map_err(|e| verify_failure(format!("{location}: {e}")))?;
    if (image.width, image.height) != size {
        return Err(verify_failure(format!(
            "{location}: the image is {}×{}, not the {}×{} asked for",
            image.width, image.height, size.0, size.1
        )));
    }
    Ok(Answer::Image(image))
}

/// `resolve_release`: the capabilities read again, the plan's choices still
/// offered. Returns the document as an asset and, for WMTS, the matrix.
fn resolve(
    plan: &OgcImageryPlan,
    descriptor: &DatasetDescriptor,
    cx: &StageContext<'_>,
    client: &Client<'_>,
) -> Result<(ResolvedAsset, Option<TileMatrix>), SessionError> {
    let base = &plan.endpoint;
    let url = imagery_capabilities_url(base, plan.kind, Some(&plan.version));
    let response =
        client.send_same_origin(cx, client.request(cx, &url, service::CAPABILITIES_LIMIT))?;
    service::check_response(&url, &response).map_err(job_failure)?;
    require_whole_response(&response)?;
    let asset = service::document_asset(&url, &response);
    // A changed capabilities document may revoke storage, change fees,
    // remove a time or change the matrix origin. Re-inspect before a pixel
    // request, even for a live link.
    let prior = descriptor
        .service
        .as_ref()
        .and_then(|service| service.capabilities.sha256.as_ref());
    if prior.is_none() || prior != asset.sha256.as_ref() {
        // A fee change needs a specific refusal. Read only the service
        // metadata here and never echo billing text or follow its links.
        // Even malformed or fee-free replacements still fail the digest check.
        let review = std::str::from_utf8(&response.bytes)
            .ok()
            .and_then(|text| service::parse_xml(text).ok())
            .and_then(|doc| service::fee_notice(doc.root_element()))
            .unwrap_or("Check the layer and terms again");
        return Err(changed(
            base,
            &format!("the reviewed capabilities changed. {review}"),
        ));
    }
    let offered = |ok: bool, what: String| {
        if ok {
            Ok(())
        } else {
            Err(changed(base, &what))
        }
    };
    match plan.kind {
        ServiceKind::Wmts => {
            let caps = parse_wmts_capabilities(&response.bytes)
                .map_err(|e| verify_failure(format!("{base}: {e}")))?;
            if let Some(notice) = caps.fee_notice {
                return Err(changed(base, notice));
            }
            let layer = caps
                .layers
                .iter()
                .find(|l| l.identifier == plan.layer)
                .ok_or_else(|| changed(base, &format!("the layer {} is gone", plan.layer)))?;
            offered(
                layer.styles.iter().any(|s| s.name == plan.style) || layer.styles.is_empty(),
                format!("the style {} is gone", plan.style),
            )?;
            offered(
                layer
                    .formats
                    .iter()
                    .any(|f| f.eq_ignore_ascii_case(&plan.format)),
                format!("the format {} is gone", plan.format),
            )?;
            let set_id = plan.tile_matrix_set.as_deref().unwrap_or_default();
            offered(
                layer.links.iter().any(|(s, _)| s == set_id),
                format!("the tile matrix set {set_id} is gone"),
            )?;
            let set = caps
                .sets
                .iter()
                .find(|s| s.identifier == set_id)
                .ok_or_else(|| changed(base, &format!("the tile matrix set {set_id} is gone")))?;
            let matrix_id = plan.tile_matrix.as_deref().unwrap_or_default();
            let (_, scale, corner, tw, th, mw, mh) = set
                .matrices
                .iter()
                .find(|m| m.0 == matrix_id)
                .ok_or_else(|| changed(base, &format!("the tile matrix {matrix_id} is gone")))?;
            let cell = scale * 0.00028 / plan.crs.metres_per_unit;
            let top_left = match plan.crs.axis_order {
                ImageryAxisOrder::EastNorth => [corner[0], corner[1]],
                ImageryAxisOrder::NorthEast => [corner[1], corner[0]],
            };
            let matrix = TileMatrix {
                identifier: matrix_id.into(),
                scale_denominator: *scale,
                cell_size: cell,
                top_left,
                tile_width: *tw,
                tile_height: *th,
                matrix_width: *mw,
                matrix_height: *mh,
            };
            if (cell - plan.pixel_size).abs() > plan.pixel_size * 1e-9 {
                return Err(changed(
                    base,
                    &format!("the tile matrix {matrix_id} changed"),
                ));
            }
            Ok((asset, Some(matrix)))
        }
        _ => {
            let caps = parse_wms_capabilities(&response.bytes)
                .map_err(|e| verify_failure(format!("{base}: {e}")))?;
            if let Some(notice) = caps.fee_notice {
                return Err(changed(base, notice));
            }
            let layer = caps
                .layers
                .iter()
                .find(|l| l.name.as_deref() == Some(plan.layer.as_str()))
                .ok_or_else(|| changed(base, &format!("the layer {} is gone", plan.layer)))?;
            offered(
                plan.style.is_empty() || layer.styles.iter().any(|s| s.name == plan.style),
                format!("the style {} is gone", plan.style),
            )?;
            offered(
                layer.crs.iter().any(|c| c == &plan.crs.identifier),
                format!("the CRS {} is gone", plan.crs.identifier),
            )?;
            offered(
                caps.formats
                    .iter()
                    .any(|f| f.eq_ignore_ascii_case(&plan.format)),
                format!("the format {} is gone", plan.format),
            )?;
            Ok((asset, None))
        }
    }
}

/// A capabilities fault as the job reports it.
fn job_failure(fault: ServiceFault) -> SessionError {
    match fault {
        ServiceFault::Exception {
            status,
            location,
            code,
            text,
        } => AcquisitionFailure::Transport {
            status: Some(status),
            message: format!("{location}: service exception {code}: {text}"),
        }
        .into(),
        ServiceFault::SignIn => AcquisitionFailure::AuthRequired {
            credential: carto_catalog::CredentialRef::None,
            reason: super::AuthReason::Refused,
        }
        .into(),
        ServiceFault::Status { status, location } => AcquisitionFailure::Transport {
            status: Some(status),
            message: format!("{location}: unexpected response"),
        }
        .into(),
        ServiceFault::Malformed { location, what } => verify_failure(format!("{location}: {what}")),
        ServiceFault::Unsupported(message) => AcquisitionFailure::Changed {
            location: format!("{message}; describe the service again"),
        }
        .into(),
        ServiceFault::Session(error) => error,
    }
}

/// The URL the job's requests go to, on the service's own authority.
fn request_base(plan: &OgcImageryPlan, given: Option<&str>) -> Result<String, SessionError> {
    let given = given.unwrap_or(&plan.endpoint);
    same_authority(&plan.endpoint, given)
        .map(|u| without_query(&u))
        .ok_or_else(|| changed(&plan.endpoint, "its request address is on another host"))
}

/// The missing tiles as `Completeness::Partial` text.
fn missing_text(missing: &[String], total: usize) -> String {
    let mut named: Vec<String> = missing.iter().take(MAX_NAMED_MISSING).cloned().collect();
    if missing.len() > MAX_NAMED_MISSING {
        named.push(format!("and {} more", missing.len() - MAX_NAMED_MISSING));
    }
    format!("{} of {total} tiles: {}", missing.len(), named.join(", "))
}

/// [`lonlat_of`], required: the raster seam records a delivered area.
fn delivered_lonlat(extent: [f64; 4], code: &str) -> Result<GeographicBounds, SessionError> {
    lonlat_of(extent, code).ok_or_else(|| {
        verify_failure(format!(
            "the delivered extent in {code} has no lon/lat bounds"
        ))
    })
}

/// The lon/lat bounds of `extent` in `crs`.
fn lonlat_of(extent: [f64; 4], code: &str) -> Option<GeographicBounds> {
    let definition = if code == "OGC:CRS84" {
        "EPSG:4326"
    } else {
        code
    };
    let [x0, y0, x1, y1] = extent;
    let mut points = Vec::with_capacity(64);
    for k in 0..=16 {
        let t = f64::from(k) / 16.0;
        let x = x0 + t * (x1 - x0);
        let y = y0 + t * (y1 - y0);
        points.extend([[x, y0], [x, y1], [x0, y], [x1, y]]);
    }
    let mut b = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    for p in carto_data::transform_points(&points, definition, carto_catalog::AREA_CRS) {
        let [x, y] = p?;
        b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
    }
    let bounds = GeographicBounds {
        west: b[0],
        south: b[1],
        east: b[2],
        north: b[3],
    };
    bounds.is_valid().then_some(bounds)
}

/// The GDAL definition of a plan's CRS.
fn crs_definition(plan: &OgcImageryPlan) -> &str {
    if plan.crs.code == "OGC:CRS84" {
        "OGC:CRS84"
    } else {
        &plan.crs.code
    }
}

/// Write `rows` of RGBA, each `width` pixels wide, as one strip.
fn write_strip(
    writer: &mut carto_data::GeoTiffWriter,
    y: u32,
    height: u32,
    rgba: &[u8],
) -> Result<(), SessionError> {
    writer
        .write_strip(y, height, rgba)
        .map_err(|e| verify_failure(format!("writing the image: {e}")))
}

fn image_writer(
    path: &std::path::Path,
    plan: &OgcImageryPlan,
    extent: [f64; 4],
    width: u32,
    height: u32,
    pixel: f64,
) -> Result<carto_data::GeoTiffWriter, SessionError> {
    let wkt = carto_data::crs_wkt(crs_definition(plan))
        .map_err(|e| verify_failure(format!("the service CRS {}: {e}", plan.crs.code)))?;
    carto_data::GeoTiffWriter::create(
        path,
        carto_data::GeoTiffLayout {
            width,
            height,
            alpha: true,
            bits: 8,
            compression: carto_data::TiffCompression::Deflate,
        },
        [extent[0], pixel, 0.0, extent[3], 0.0, -pixel],
        &wkt,
        72.0,
    )
    .map_err(|e| verify_failure(format!("writing the image: {e}")))
}

/// The WMTS runner: [`OgcImageryRunner`]'s work with `list_tiles` in its
/// stage list (`runner_for` matches a plan's stages exactly).
pub(crate) struct OgcImageryTilesRunner;

impl RasterRunner for OgcImageryTilesRunner {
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
    ) -> Result<RasterDelivered, SessionError> {
        run_stored(plan, descriptor, cx)
    }

    fn accepts_partial(&self, plan: &AcquisitionPlan) -> bool {
        keeps_partial(plan)
    }
}

impl RasterRunner for OgcImageryRunner {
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
        run_stored(plan, descriptor, cx)
    }

    fn accepts_partial(&self, plan: &AcquisitionPlan) -> bool {
        keeps_partial(plan)
    }
}

/// Whether the plan asked to keep a partial result (`keep_partial`): the
/// raster seam then publishes a `Partial` delivery instead of refusing it.
fn keeps_partial(plan: &AcquisitionPlan) -> bool {
    plan.ogc_imagery.as_ref().is_some_and(|i| i.keep_partial)
}

/// The stored-image run of both kinds; see the module documentation.
fn run_stored(
    plan: &AcquisitionPlan,
    descriptor: &DatasetDescriptor,
    cx: &mut StageContext<'_>,
) -> Result<RasterDelivered, SessionError> {
    {
        let imagery = plan
            .ogc_imagery
            .as_ref()
            .ok_or_else(|| verify_failure(format!("{} has no imagery request", plan.dataset_id)))?;
        let layer = descriptor
            .service
            .as_ref()
            .and_then(|s| s.ogc_imagery.as_ref())
            .ok_or_else(|| {
                verify_failure(format!("{} is not a WMS or WMTS dataset", plan.dataset_id))
            })?;
        let client = Client {
            credential: &plan.credential,
        };
        cx.enter(Stage::ResolveRelease)?;
        let (capabilities, matrix) = resolve(imagery, descriptor, cx, &client)?;
        let mut assets = vec![capabilities];
        let mut bytes = 0u64;
        let mut requests = 1u64;
        let mut missing = Vec::new();
        let staged = cx.staging().join("imagery.tif");
        let pixel = imagery.pixel_size;
        let extent = imagery.extent;
        let (width, height) = (imagery.width, imagery.height);
        let total;
        let mut transformations = vec![format!(
            "requested {} {} {} layer {} style {} in {} ({}), format {}{}{}{} on {}",
            imagery.kind.title(),
            imagery.version,
            if imagery.kind == ServiceKind::Wmts {
                "GetTile"
            } else {
                "GetMap"
            },
            imagery.layer,
            if imagery.style.is_empty() {
                "(default)"
            } else {
                imagery.style.as_str()
            },
            imagery.crs.identifier,
            match imagery.crs.axis_order {
                ImageryAxisOrder::EastNorth => "east, north",
                ImageryAxisOrder::NorthEast => "north, east",
            },
            imagery.format,
            if imagery.transparent {
                ", transparent"
            } else {
                ""
            },
            imagery
                .time
                .as_ref()
                .map(|t| format!(", TIME={t}"))
                .unwrap_or_default(),
            imagery
                .elevation
                .as_ref()
                .map(|e| format!(", ELEVATION={e}"))
                .unwrap_or_default(),
            utc_today(),
        )];
        match matrix {
            None => {
                // WMS: GetMap chunks covering exactly the plan's pixels.
                let base = request_base(imagery, layer.get_map_url.as_deref())?;
                let max_w = layer
                    .max_width
                    .unwrap_or(MAX_GETMAP_SIDE)
                    .min(MAX_GETMAP_SIDE);
                let max_h = layer
                    .max_height
                    .unwrap_or(MAX_GETMAP_SIDE)
                    .min(MAX_GETMAP_SIDE);
                let chunks = wms_chunks(width, height, max_w, max_h);
                total = chunks.len();
                cx.enter(Stage::Download)?;
                let mut writer = image_writer(&staged, imagery, extent, width, height, pixel)?;
                // One row of chunks at a time: fetched, verified, written.
                let mut i = 0;
                while i < chunks.len() {
                    let y = chunks[i].1;
                    let h = chunks[i].3;
                    let mut strip = vec![0u8; width as usize * h as usize * 4];
                    while i < chunks.len() && chunks[i].1 == y {
                        let (x, _, w, _) = chunks[i];
                        let e = [
                            extent[0] + f64::from(x) * pixel,
                            extent[3] - f64::from(y + h) * pixel,
                            extent[0] + f64::from(x + w) * pixel,
                            extent[3] - f64::from(y) * pixel,
                        ];
                        let url = get_map_url(&base, imagery, e, w, h);
                        requests += 1;
                        match fetch_image(
                            cx,
                            &client,
                            &url,
                            &imagery.format,
                            (w, h),
                            &mut bytes,
                            &mut assets,
                        )? {
                            Answer::Image(image) => {
                                for row in 0..h as usize {
                                    let src = &image.rgba
                                        [row * w as usize * 4..(row + 1) * w as usize * 4];
                                    let at = (row * width as usize + x as usize) * 4;
                                    strip[at..at + w as usize * 4].copy_from_slice(src);
                                }
                            }
                            Answer::Missing(why) => {
                                missing.push(format!("GetMap chunk x {x} y {y} ({why})"))
                            }
                            Answer::Exception(code, text) => {
                                let why =
                                    exception_or_missing(imagery.keep_partial, &url, code, text)?;
                                missing.push(format!("GetMap chunk x {x} y {y} ({why})"))
                            }
                        }
                        cx.bytes(bytes, None)?;
                        i += 1;
                    }
                    write_strip(&mut writer, y, h, &strip)?;
                }
                cx.enter(Stage::Verify)?;
                writer
                    .finish()
                    .map_err(|e| verify_failure(format!("writing the image: {e}")))?;
                if chunks.len() > 1 {
                    transformations.push(format!(
                        "requested the image as {} GetMap chunks of at most {max_w}×{max_h} pixels \
                         (the service's MaxWidth/MaxHeight, at most 2048)",
                        chunks.len()
                    ));
                }
            }
            Some(matrix) => {
                cx.enter(Stage::ListTiles)?;
                let set_id = imagery.tile_matrix_set.as_deref().unwrap_or_default();
                let limits = layer
                    .tile_matrix_sets
                    .iter()
                    .find(|s| s.identifier == set_id)
                    .and_then(|s| s.limits.iter().find(|l| l.tile_matrix == matrix.identifier));
                let (c0, r0, c1, r1) = tile_range(&matrix, extent, limits).ok_or_else(|| {
                    verify_failure(format!(
                        "no tile of matrix {} covers the area",
                        matrix.identifier
                    ))
                })?;
                total = ((c1 - c0 + 1) as usize) * ((r1 - r0 + 1) as usize);
                cx.bytes(total as u64, Some(total as u64))?;
                let template = layer
                    .tile_template(&imagery.format)
                    .map(|t| request_base(imagery, Some(t)).map(|_| t.to_string()))
                    .transpose()?;
                let kvp = match (&template, layer.get_tile_url.as_deref()) {
                    (None, Some(k)) => Some(request_base(imagery, Some(k))?),
                    _ => None,
                };
                cx.enter(Stage::Download)?;
                let (tw, th) = (matrix.tile_width, matrix.tile_height);
                let cell = matrix.cell_size;
                let [tlx, tly] = matrix.top_left;
                // The output window in matrix pixels.
                let px0 = ((extent[0] - tlx) / cell).round() as i64;
                let py0 = ((tly - extent[3]) / cell).round() as i64;
                let mut writer = image_writer(&staged, imagery, extent, width, height, pixel)?;
                // Every tile row and column the output window touches;
                // those outside the layer's limits stay transparent and are
                // not requested.
                let (tw64, th64) = (i64::from(tw), i64::from(th));
                let first_row = py0.div_euclid(th64);
                let last_row = (py0 + i64::from(height) - 1).div_euclid(th64);
                let first_col = px0.div_euclid(tw64);
                let last_col = (px0 + i64::from(width) - 1).div_euclid(tw64);
                let band_cols = (last_col - first_col + 1) as usize;
                let band_w = band_cols * tw as usize;
                for row in first_row..=last_row {
                    let mut band = vec![0u8; band_w * th as usize * 4];
                    let fetch_row = row >= i64::from(r0) && row <= i64::from(r1);
                    for col in first_col..=last_col {
                        if !fetch_row || col < i64::from(c0) || col > i64::from(c1) {
                            continue;
                        }
                        let (row, col) = (row as u32, col as u32);
                        let url = get_tile_url(
                            imagery,
                            template.as_deref(),
                            kvp.as_deref(),
                            &matrix.identifier,
                            row,
                            col,
                        )
                        .ok_or_else(|| {
                            verify_failure(
                                "the tile template has a placeholder this build cannot fill",
                            )
                        })?;
                        requests += 1;
                        let name =
                            || format!("TileMatrix {} row {row} col {col}", matrix.identifier);
                        match fetch_image(
                            cx,
                            &client,
                            &url,
                            &imagery.format,
                            (tw, th),
                            &mut bytes,
                            &mut assets,
                        )? {
                            Answer::Image(image) => {
                                let ox = (i64::from(col) - first_col) as usize * tw as usize;
                                for y in 0..th as usize {
                                    let src =
                                        &image.rgba[y * tw as usize * 4..(y + 1) * tw as usize * 4];
                                    let at = (y * band_w + ox) * 4;
                                    band[at..at + tw as usize * 4].copy_from_slice(src);
                                }
                            }
                            Answer::Missing(why) => missing.push(format!("{} ({why})", name())),
                            Answer::Exception(code, text) => {
                                let why =
                                    exception_or_missing(imagery.keep_partial, &url, code, text)?;
                                missing.push(format!("{} ({why})", name()));
                            }
                        }
                        cx.bytes(bytes, None)?;
                    }
                    // This band of tiles, cropped to the output window.
                    let tile_top = row * th64;
                    let y_from = (tile_top - py0).max(0);
                    let y_to = (tile_top + th64 - py0).min(i64::from(height));
                    let rows = (y_to - y_from) as u32;
                    let src_x = (px0 - first_col * tw64) as usize;
                    let mut strip = vec![0u8; width as usize * rows as usize * 4];
                    for k in 0..rows as usize {
                        let src_y = (y_from + py0 - tile_top) as usize + k;
                        let src = &band[(src_y * band_w + src_x) * 4..][..width as usize * 4];
                        strip[k * width as usize * 4..][..width as usize * 4].copy_from_slice(src);
                    }
                    write_strip(&mut writer, y_from as u32, rows, &strip)?;
                }
                cx.enter(Stage::Verify)?;
                writer
                    .finish()
                    .map_err(|e| verify_failure(format!("writing the image: {e}")))?;
                transformations.push(format!(
                    "mosaicked {total} tile(s) of TileMatrix {} (TileMatrixSet {set_id}) and cropped \
                     them to the area's whole pixels",
                    matrix.identifier
                ));
            }
        }
        let completeness = if missing.is_empty() {
            Completeness::Complete
        } else {
            let text = missing_text(&missing, total);
            if missing.len() >= total {
                // Nothing arrived: an empty image is never a kept partial.
                return Err(verify_failure(format!(
                    "the service returned no image for the area ({text}); nothing is added"
                )));
            }
            if !imagery.keep_partial {
                return Err(verify_failure(format!("incomplete: {text}")));
            }
            transformations.push(format!("kept a partial result: {text} left transparent"));
            Completeness::Partial { missing: text }
        };
        cx.enter(Stage::ClipWrite)?;
        let detail = format!(
            "{}×{} {}/px in {}, the service's pixel size, not an authoritative ground resolution",
            short(pixel),
            short(pixel),
            imagery.crs.unit,
            imagery.crs.code
        );
        Ok(RasterDelivered {
            geotiff: staged,
            bands: 4,
            assets,
            delivered_detail: Some(detail),
            delivered_area: delivered_lonlat(extent, &imagery.crs.code)?,
            transformations,
            completeness,
            style: carto_core::RasterStyle::default_for(4, Some(4)),
            imagery: None,
            ogc_imagery: Some(OgcImageryDelivery {
                plan: imagery.clone(),
                request_count: requests,
                bytes,
                delivered_pixel_size: [pixel, pixel],
                width,
                height,
                missing_tiles: missing,
                attribution: layer.attribution.clone(),
                access_constraints: layer.access_constraints.clone(),
                fees: layer.fees.clone(),
            }),
        })
    }
}

impl RasterLinkRunner for OgcImageryLiveRunner {
    fn stages(&self) -> &'static [Stage] {
        &[Stage::ResolveRelease, Stage::Verify, Stage::AddLayer]
    }

    fn run(
        &self,
        plan: &AcquisitionPlan,
        descriptor: &DatasetDescriptor,
        cx: &mut StageContext<'_>,
    ) -> Result<RasterLinkDelivered, SessionError> {
        let imagery = plan
            .ogc_imagery
            .as_ref()
            .ok_or_else(|| verify_failure(format!("{} has no imagery request", plan.dataset_id)))?;
        let layer = descriptor
            .service
            .as_ref()
            .and_then(|s| s.ogc_imagery.as_ref())
            .ok_or_else(|| {
                verify_failure(format!("{} is not a WMS or WMTS dataset", plan.dataset_id))
            })?;
        let client = Client {
            credential: &plan.credential,
        };
        cx.enter(Stage::ResolveRelease)?;
        let (capabilities, matrix) = resolve(imagery, descriptor, cx, &client)?;
        let mut assets = vec![capabilities];
        let mut bytes = 0u64;
        cx.enter(Stage::Verify)?;
        // One probe at the area's centre, through the same checks.
        let [x0, y0, x1, y1] = imagery.extent;
        let (cx_, cy_) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
        let answer = match &matrix {
            None => {
                let base = request_base(imagery, layer.get_map_url.as_deref())?;
                let half = imagery.pixel_size * f64::from(PROBE_PX) / 2.0;
                let e = [cx_ - half, cy_ - half, cx_ + half, cy_ + half];
                let url = get_map_url(&base, imagery, e, PROBE_PX, PROBE_PX);
                fetch_image(
                    cx,
                    &client,
                    &url,
                    &imagery.format,
                    (PROBE_PX, PROBE_PX),
                    &mut bytes,
                    &mut assets,
                )?
            }
            Some(m) => {
                let template = layer.tile_template(&imagery.format).map(str::to_string);
                let kvp = match (&template, layer.get_tile_url.as_deref()) {
                    (None, Some(k)) => Some(request_base(imagery, Some(k))?),
                    _ => None,
                };
                let col = ((cx_ - m.top_left[0]) / (f64::from(m.tile_width) * m.cell_size))
                    .floor()
                    .max(0.0) as u32;
                let row = ((m.top_left[1] - cy_) / (f64::from(m.tile_height) * m.cell_size))
                    .floor()
                    .max(0.0) as u32;
                let url = get_tile_url(
                    imagery,
                    template.as_deref(),
                    kvp.as_deref(),
                    &m.identifier,
                    row,
                    col,
                )
                .ok_or_else(|| {
                    verify_failure("the tile template has a placeholder this build cannot fill")
                })?;
                fetch_image(
                    cx,
                    &client,
                    &url,
                    &imagery.format,
                    (m.tile_width, m.tile_height),
                    &mut bytes,
                    &mut assets,
                )?
            }
        };
        match answer {
            Answer::Image(_) => {}
            Answer::Missing(why) => {
                return Err(verify_failure(format!(
                    "the service gave no image at the area's centre ({why})"
                )));
            }
            Answer::Exception(code, text) => {
                return Err(AcquisitionFailure::Transport {
                    status: Some(200),
                    message: format!("{}: service exception {code}: {text}", imagery.endpoint),
                }
                .into());
            }
        }
        let source = carto_core::RasterSource::OgcService {
            ogc_service: Box::new(carto_core::OgcServiceLink {
                kind: imagery.kind.provider_id().into(),
                url: imagery.endpoint.clone(),
                version: imagery.version.clone(),
                layer: imagery.layer.clone(),
                style: imagery.style.clone(),
                crs: imagery.crs.code.clone(),
                axis_order: match imagery.crs.axis_order {
                    ImageryAxisOrder::EastNorth => "east_north",
                    ImageryAxisOrder::NorthEast => "north_east",
                }
                .into(),
                format: imagery.format.clone(),
                transparent: imagery.transparent,
                time: imagery.time.clone(),
                elevation: imagery.elevation.clone(),
                tile_matrix_set: imagery.tile_matrix_set.clone(),
                extent: imagery.extent,
                cache_key: imagery.cache_key.clone(),
            }),
            attribution: layer.attribution.as_ref().and_then(|a| a.title.clone()),
        };
        Ok(RasterLinkDelivered {
            source,
            assets,
            delivered_area: delivered_lonlat(imagery.extent, &imagery.crs.code)?,
            delivered_detail: Some(format!(
                "a live link: the service draws {} {}/px in {} as the map is viewed, the \
                 service's pixel size, not an authoritative ground resolution",
                short(imagery.pixel_size),
                imagery.crs.unit,
                imagery.crs.code
            )),
            transformations: vec![format!(
                "linked {} {} layer {} live ({}); no image or tile cache is stored",
                imagery.kind.title(),
                imagery.version,
                imagery.layer,
                imagery.storage.basis
            )],
            // A live link is RGBA, as GDAL's WMS/WMTS datasets of
            // `<BandsCount>4`.
            style: carto_core::RasterStyle::default_for(4, Some(4)),
            ogc_imagery: Some(OgcImageryDelivery {
                plan: imagery.clone(),
                request_count: 2,
                bytes,
                delivered_pixel_size: [imagery.pixel_size, imagery.pixel_size],
                width: imagery.width,
                height: imagery.height,
                missing_tiles: Vec::new(),
                attribution: layer.attribution.clone(),
                access_constraints: layer.access_constraints.clone(),
                fees: layer.fees.clone(),
            }),
        })
    }
}
