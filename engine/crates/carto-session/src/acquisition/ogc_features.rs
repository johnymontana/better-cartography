//! The runner of a WFS 2.0.0 or OGC API Features collection (#349):
//! `resolve_release → download → verify → clip_write → add_layer`, the
//! pinned-file stage list, chosen by provider id (`ogc-features`, `wfs`).
//!
//! - `resolve_release`: the capabilities (WFS) or landing page and
//!   conformance (OGC API) are read again. A collection or feature type
//!   that is gone, or whose advertised terms, column names or types changed, fails
//!   [`AcquisitionFailure::Changed`] ("describe the service again"). The
//!   document read is recorded as the snapshot's first asset: a live
//!   service has no release, so its identity is the document, its
//!   validators and the retrieval date.
//! - `download`: pages, written to `staging/page-<n>.json|gml` as they
//!   arrive. OGC API: `items?bbox=w,s,e,n&limit=<page size>`, then each
//!   `rel=next` link verbatim, which must parse, be http(s) and name the
//!   service's own authority; a redirect is followed only on the
//!   service's own origin. WFS: `GetFeature` with `COUNT` and
//!   `STARTINDEX`, `BBOX` in the service's axis order (below). The
//!   traversal is bounded by [`MAX_PAGES`], [`MAX_FEATURES`] and the
//!   job's download cap ([`AcquisitionFailure::SizeCap`]); a 429 waits
//!   once, 401/403 asks for sign-in (`pinned_files::Client::send`).
//! - `verify`: the pages merged into one RFC 7946 file,
//!   `staging/features.geojson`, feature by feature. The service's feature
//!   id (GeoJSON `id`, or `gml:id`) becomes the property `feature_id`;
//!   every other property is kept as delivered. Ids are checked: a feature
//!   without one while the descriptor declares a key fails. A repeated
//!   feature ID, even with changed content, fails verification without
//!   exposing the ID in the diagnostic.
//!
//! An incomplete traversal (a count differing from `numberMatched`, or fewer
//! distinct ones, a cap reached, a next-link cycle or an unusable next
//! link, a page the same as the one before, unstable paging)
//! is `Completeness::Partial` internally and is never returned as
//! complete: the runner fails `Verify { reason: "incomplete: <missing>" }`
//! itself, so its reason reaches the job's diagnostic, and nothing is
//! published. A declared count must match both the delivered and distinct totals.
//!
//! A capabilities digest identifies the service description, and a page
//! ETag identifies just that response. Neither pins a collection revision
//! across cursor or STARTINDEX requests. Charge every request and all
//! staging to the transfer, but persist no pages or cursors for reuse.
//! Start Over describes the source again and starts from the first page.
//!
//! # Axis order
//!
//! `urn:ogc:def:crs:EPSG::4326` and `http://www.opengis.net/def/crs/EPSG/0/4326`
//! are latitude first, so a WFS `BBOX` in them is
//! `south,west,north,east,urn:ogc:def:crs:EPSG::4326`. CRS84
//! (`http://www.opengis.net/def/crs/OGC/1.3/CRS84`) and OGC API's default
//! `bbox` are longitude first: `west,south,east,north`. A GML page in a
//! lat/lon urn is read longitude first by GDAL's GML driver
//! (`INVERT_AXIS_ORDER_IF_LAT_LONG` defaults to YES). GeoJSON is longitude
//! first by RFC 7946, but a WFS asked for JSON in the EPSG urn may send
//! either order (GeoServer sends lon/lat, others lat/lon), so the merged
//! coordinates are turned round only when the delivered features meet the
//! requested area in lat/lon order and not in lon/lat; the transformation
//! says so.
//!
//! Never GDAL's WFS or OAPIF drivers: they would bypass this job's cancel,
//! limits and credential rules. GML is read only from a staged local page,
//! through DuckDB spatial's GDAL ([`carto_data::gml`]).

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::PathBuf;

use carto_catalog::{
    AcquisitionPlan, Completeness, DatasetDescriptor, GeographicBounds, ResolvedAsset,
    ServiceAxisOrder, ServiceEndpoint, ServiceKind, Stage,
};
use carto_data::http::HttpResponse;

use super::pinned_files::Client;
use super::runner::{AcquisitionRunner, Delivered, StageContext, without_query};
use super::{AcquisitionFailure, utc_today};
use crate::SessionError;
use crate::catalog_service::{
    self as service, FEATURE_ID, SAMPLE_TYPE, ServiceFault, check_response, is_json_format,
    ogc_collection_path, ogc_url, path_segment, wfs_url,
};

/// Most pages one acquisition reads.
pub(crate) const MAX_PAGES: usize = 1000;
/// A live page is a complete response, never a range. Keep the response
/// buffer bounded even in a session without a durable job journal.
const PAGE_BODY_LIMIT: usize = 4 * 1024 * 1024;
/// Bound the continuation URLs retained for cycle detection and snapshots.
const MAX_NEXT_URL_BYTES: usize = 8 * 1024;
/// Most features one acquisition reads.
pub(crate) const MAX_FEATURES: u64 = 1_000_000;
// Features asked for per page: `catalog_service::PAGE_SIZE` (1000), or a
// WFS `CountDefault` below it, recorded on the descriptor as `page_size`.

pub(crate) struct OgcFeaturesRunner;

/// The bounds of one traversal.
#[derive(Debug, Clone)]
pub(crate) struct Paging {
    pub max_pages: usize,
    pub max_features: u64,
    /// Bytes downloaded in all; more is [`AcquisitionFailure::SizeCap`].
    pub max_bytes: u64,
    /// The service's authority (`host[:port]`): a next link to another is
    /// not followed.
    pub authority: String,
}

/// One page as fetched and staged.
#[derive(Debug, Clone)]
pub(crate) struct Page {
    pub url: String,
    pub path: PathBuf,
    pub bytes: u64,
    pub sha256: String,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    /// Features on the page.
    pub returned: u64,
    /// `numberMatched` when the page says.
    pub matched: Option<u64>,
    /// The next page's URL, as the service gave it (OGC API) or as the
    /// request computes it (WFS `STARTINDEX`).
    pub next: Option<String>,
    pub gml: bool,
}

/// What a traversal read, and whether it is all the service matched.
#[derive(Debug)]
pub(crate) struct Traversal {
    pub pages: Vec<Page>,
    pub completeness: Completeness,
    /// A request that failed: the traversal stopped there.
    pub error: Option<SessionError>,
    /// Features received, duplicates included.
    pub received: u64,
    /// The first known `numberMatched`, checked against later pages.
    pub matched: Option<u64>,
}

/// Follow pages from `first` until there is no next one, a bound is
/// reached or a request fails. Pure: `fetch` makes and stages each
/// request, so the bounds are tested with small [`Paging`] values.
pub(crate) fn traverse(
    mut fetch: impl FnMut(&str) -> Result<Page, SessionError>,
    first: String,
    paging: Paging,
) -> Traversal {
    let mut pages: Vec<Page> = Vec::new();
    let mut visited: BTreeSet<String> = BTreeSet::new();
    let (mut received, mut bytes) = (0u64, 0u64);
    let mut next = Some(first);
    let mut partial: Option<String> = None;
    let mut matched = None;
    let mut error = None;
    while let Some(url) = next.take() {
        if !visited.insert(url.clone()) {
            let n = pages.iter().position(|p| p.url == url).map_or(0, |i| i + 1);
            partial = Some(format!(
                "the service's next link leads back to page {n} (a cycle) after {} pages",
                pages.len()
            ));
            break;
        }
        if pages.len() >= paging.max_pages {
            partial = Some(format!(
                "stopped at {} pages, the most this build reads; the service has more",
                paging.max_pages
            ));
            break;
        }
        if received >= paging.max_features {
            partial = Some(format!(
                "stopped at {received} features, the most this build reads; the service has more"
            ));
            break;
        }
        let page = match fetch(&url) {
            Ok(page) => page,
            Err(e) => {
                error = Some(e);
                break;
            }
        };
        received = received.saturating_add(page.returned);
        if let Some(total) = page.matched
            && *matched.get_or_insert(total) != total
        {
            partial = Some(
                "numberMatched changed while paging. Review the service and start over".into(),
            );
            pages.push(page);
            break;
        }
        // The last page can cross the cap even if it has no next link.
        if received > paging.max_features {
            partial = Some(format!(
                "stopped at {received} features, above the limit of {}",
                paging.max_features
            ));
            pages.push(page);
            break;
        }
        bytes = bytes.saturating_add(page.bytes);
        if bytes > paging.max_bytes {
            error = Some(
                AcquisitionFailure::SizeCap {
                    bytes,
                    cap: paging.max_bytes,
                }
                .into(),
            );
            pages.push(page);
            break;
        }
        // A non-empty page byte for byte the same as the one before: the
        // service ignored the offset (a WFS that advertises paging but not
        // STARTINDEX), so every next page would be this one again.
        if page.returned > 0
            && let Some(previous) = pages.last()
            && previous.sha256 == page.sha256
        {
            partial = Some(format!(
                "page {} is the same as page {} byte for byte: the service ignored the \
                 page offset",
                pages.len() + 1,
                pages.len()
            ));
            pages.push(page);
            break;
        }
        if let Some(m) = matched
            && received > m
        {
            partial = Some(format!(
                "received {received} features, more than the {m} the service matched"
            ));
            pages.push(page);
            break;
        }
        // A continuation on an empty page is not evidence of completion.
        if page.returned == 0 && page.next.is_some() {
            partial = Some("the service returned an empty page with a continuation".into());
            pages.push(page);
            break;
        }
        let link = page.next.clone();
        pages.push(page);
        if let Some(link) = link {
            if link.len() > MAX_NEXT_URL_BYTES {
                partial = Some("the service's next link exceeds the page URL limit".into());
                break;
            }
            let Ok(absolute) = url::Url::parse(&url).and_then(|base| base.join(&link)) else {
                partial = Some("the service's next link is not usable".into());
                break;
            };
            if link.is_empty()
                || link.chars().any(|ch| ch.is_whitespace() || ch.is_control())
                || absolute.as_str().len() > MAX_NEXT_URL_BYTES
            {
                partial = Some("the service's next link is not usable".into());
                break;
            }
            match usable_next(absolute.as_str(), &paging.authority) {
                Ok(link) => next = Some(link),
                Err(why) => {
                    partial = Some(format!("the service's next link is not usable: {why}"));
                    break;
                }
            }
        }
    }
    let completeness = match (partial, matched) {
        (Some(missing), _) => Completeness::Partial { missing },
        (None, Some(m)) if received != m && error.is_none() => Completeness::Partial {
            missing: format!(
                "received {received} of the {m} features the service matched in {} pages",
                pages.len()
            ),
        },
        _ => Completeness::Complete,
    };
    Traversal {
        pages,
        completeness,
        error,
        received,
        matched,
    }
}

/// `link` when it is an absolute URL on `authority`: https, or plain http
/// only to this Mac (describe's rule), so an https service's next link
/// cannot send the area's bbox in plaintext.
pub(crate) fn usable_next(link: &str, authority: &str) -> Result<String, String> {
    let parsed = url::Url::parse(link).map_err(|e| e.to_string())?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(format!("{} is not http(s)", parsed.scheme()));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("it carries user information".into());
    }
    if parsed.fragment().is_some()
        || !service::intake::public_path(parsed.path())
        || parsed
            .query_pairs()
            .any(|(key, _)| !service::intake::public_path(&key))
    {
        return Err("it carries private or ambiguous parameters".into());
    }
    let host = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
    let at = match parsed.port() {
        Some(port) => format!("{host}:{port}"),
        None => host,
    };
    if at != authority.to_ascii_lowercase() {
        return Err(format!("it leads to {at}, not the service's {authority}"));
    }
    if parsed.scheme() == "http" && !service::loopback(parsed.host_str().unwrap_or_default()) {
        return Err(format!(
            "it is plain http ({}); only https is followed off this Mac",
            without_query(link)
        ));
    }
    Ok(link.to_string())
}

/// `v` as a query number: Rust's shortest round-trip form.
fn num(v: f64) -> String {
    format!("{v}")
}

/// The WFS `BBOX` value of `area` in `endpoint`'s CRS and axis order: see
/// the module documentation. `south,west,north,east,<urn>` for a lat/lon
/// urn; `west,south,east,north,<CRS84>` otherwise.
pub(crate) fn wfs_bbox(endpoint: &ServiceEndpoint, area: &GeographicBounds) -> String {
    let (w, s, e, n) = (
        num(area.west),
        num(area.south),
        num(area.east),
        num(area.north),
    );
    match endpoint.bbox_axis_order {
        ServiceAxisOrder::LatLon => format!("{s},{w},{n},{e},{}", endpoint.bbox_crs),
        ServiceAxisOrder::LonLat => format!("{w},{s},{e},{n},{}", endpoint.bbox_crs),
    }
}

/// The first request of a traversal.
pub(crate) fn first_request(endpoint: &ServiceEndpoint, area: &GeographicBounds) -> String {
    let base = &endpoint.service_url;
    match endpoint.kind {
        ServiceKind::OgcFeatures => format!(
            "{}?bbox={},{},{},{}&limit={}",
            ogc_url(
                base,
                &format!("{}/items", ogc_collection_path(&endpoint.collection))
            ),
            num(area.west),
            num(area.south),
            num(area.east),
            num(area.north),
            endpoint.page_size
        ),
        ServiceKind::Wfs => wfs_page_url(endpoint, area, 0),
        _ => unreachable!("not a features service"),
    }
}

/// Imagery services (#348) run on `ogc_imagery`'s runner, never this one:
/// `runner_for` dispatches by provider id and [`OgcFeaturesRunner::run`]
/// refuses them first.
const IMAGERY_ELSEWHERE: &str = "a WMS or WMTS layer runs on the imagery runner";

/// A WFS GetFeature page starting at `start`.
fn wfs_page_url(endpoint: &ServiceEndpoint, area: &GeographicBounds, start: u64) -> String {
    let mut params = vec![
        ("TYPENAMES", service::query_value(&endpoint.collection)),
        ("COUNT", endpoint.page_size.to_string()),
    ];
    if endpoint.paging {
        params.push(("STARTINDEX", start.to_string()));
    }
    params.push(("BBOX", wfs_bbox(endpoint, area)));
    if let Some(srs) = &endpoint.srs_name {
        params.push(("SRSNAME", service::query_value(srs)));
    }
    params.push((
        "OUTPUTFORMAT",
        service::query_value(&endpoint.output_format),
    ));
    wfs_url(&endpoint.service_url, "GetFeature", &params)
}

/// The exact request a snapshot records:
/// `requested GetFeature TYPENAMES=… BBOX=… COUNT=… (WFS 2.0.0) on <date>`.
fn request_text(endpoint: &ServiceEndpoint, area: &GeographicBounds, today: &str) -> String {
    match endpoint.kind {
        ServiceKind::OgcFeatures => format!(
            "requested items of {} bbox={},{},{},{} limit={} (OGC API Features {}) on {today}",
            endpoint.collection,
            num(area.west),
            num(area.south),
            num(area.east),
            num(area.north),
            endpoint.page_size,
            endpoint.version
        ),
        ServiceKind::Wfs => format!(
            "requested GetFeature TYPENAMES={} BBOX={} COUNT={}{}{} OUTPUTFORMAT={} (WFS {}) on \
             {today}",
            endpoint.collection,
            wfs_bbox(endpoint, area),
            endpoint.page_size,
            if endpoint.paging { " STARTINDEX=0" } else { "" },
            endpoint
                .srs_name
                .as_deref()
                .map(|s| format!(" SRSNAME={s}"))
                .unwrap_or_default(),
            endpoint.output_format,
            endpoint.version
        ),
        _ => unreachable!("not a features service"),
    }
}

/// A service fault during the job, as the job's failure.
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
            message: format!(
                "{location}: {}",
                match status {
                    404 | 410 => "not found",
                    500..=599 => "the server failed",
                    _ => "unexpected response",
                }
            ),
        }
        .into(),
        ServiceFault::Malformed { location, what } => AcquisitionFailure::Verify {
            reason: format!("{location}: {what}"),
        }
        .into(),
        ServiceFault::Unsupported(message) => AcquisitionFailure::Changed {
            location: format!("{message}; describe the service again"),
        }
        .into(),
        ServiceFault::Session(error) => error,
    }
}

/// `Changed` for the service at `url`: what was described is not there.
fn changed(url: &str, what: &str) -> SessionError {
    AcquisitionFailure::Changed {
        location: format!("{url} ({what}; describe the service again)"),
    }
    .into()
}

impl AcquisitionRunner for OgcFeaturesRunner {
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
    ) -> Result<Delivered, SessionError> {
        let Some(endpoint) = descriptor.service.as_ref() else {
            return Err(AcquisitionFailure::Verify {
                reason: format!("{} is not a service dataset", plan.dataset_id),
            }
            .into());
        };
        if endpoint.kind.is_imagery() {
            return Err(AcquisitionFailure::Verify {
                reason: IMAGERY_ELSEWHERE.into(),
            }
            .into());
        }
        if cx.checkpoint.is_some_and(|c| c.borrow().resuming()) {
            // Defence in depth: even a stale ledger claiming reusable bytes
            // cannot authorize an automatic re-download or a cached cursor.
            return Err(AcquisitionFailure::Verify {
                reason: "this live service has no fixed collection revision. Review the plan and choose Start Over".into(),
            }.into());
        }
        let client = Client {
            credential: &plan.credential,
        };
        let today = utc_today();

        cx.enter(Stage::ResolveRelease)?;
        let (capabilities, optional) = resolve(endpoint, descriptor, cx, &client)?;

        cx.enter(Stage::Download)?;
        let area = plan.area.bounds;
        let first = first_request(endpoint, &area);
        let paging = Paging {
            max_pages: MAX_PAGES,
            max_features: MAX_FEATURES,
            max_bytes: cx.limits().max_download_bytes,
            authority: service::authority_of(&endpoint.service_url),
        };
        let traversal = {
            let cx = &mut *cx;
            let mut n = 0usize;
            let mut done = 0u64;
            // Features before this page: the next WFS STARTINDEX.
            let mut offset = 0u64;
            traverse(
                |url| {
                    n += 1;
                    let page = fetch_page(cx, &client, endpoint, &area, url, (n, offset))?;
                    offset += page.returned;
                    done += page.bytes;
                    cx.bytes(done, None)?;
                    Ok(page)
                },
                first,
                paging,
            )
        };
        if let Some(error) = traversal.error {
            return Err(error);
        }

        cx.enter(Stage::Verify)?;
        if let Completeness::Partial { missing } = &traversal.completeness {
            return Err(AcquisitionFailure::Verify {
                reason: format!("incomplete: {missing}"),
            }
            .into());
        }
        let merged = merge(cx, descriptor, endpoint, &area, &traversal.pages, &optional)?;
        if merged.count != traversal.received {
            return Err(AcquisitionFailure::Verify {
                reason: format!(
                    "incomplete: merged {} of {} received features",
                    merged.count, traversal.received
                ),
            }
            .into());
        }
        if let Some(unstable) = &merged.unstable {
            return Err(AcquisitionFailure::Verify {
                reason: format!("incomplete: {unstable}"),
            }
            .into());
        }
        // A repeated id must not count towards the number of distinct
        // matches. An edit while paging can hide a missing feature.
        if let Some(m) = traversal.matched
            && merged.distinct != m
        {
            return Err(AcquisitionFailure::Verify {
                reason: format!(
                    "incomplete: received {} distinct features of the {m} the service matched ({} with \
                     a repeated id)",
                    merged.distinct,
                    merged.count - merged.distinct
                ),
            }.into());
        }
        if merged.duplicates > 0 {
            return Err(AcquisitionFailure::Verify {
                reason: format!("incomplete: {} repeated feature IDs. The service changed while paging. Start over.", merged.duplicates),
            }.into());
        }
        if merged.count == 0 {
            return Err(AcquisitionFailure::NoFeatures.into());
        }
        let info =
            carto_data::vector_info(&merged.path).map_err(|e| AcquisitionFailure::Verify {
                reason: format!("the merged features are not readable vector data: {e}"),
            })?;
        if info.layers.first().map(|l| l.feature_count) != Some(merged.count) {
            return Err(AcquisitionFailure::Verify {
                reason: format!(
                    "the merged file holds {:?} features, {} were written",
                    info.layers.first().map(|l| l.feature_count),
                    merged.count
                ),
            }
            .into());
        }
        // Typed columns (queryables, DescribeFeatureType) must arrive; a
        // sample's are only what one feature carried.
        let missing: Vec<&str> = descriptor
            .columns
            .iter()
            .filter(|c| c.data_type != SAMPLE_TYPE && !merged.properties.contains(&c.name))
            .map(|c| c.name.as_str())
            .collect();
        if !missing.is_empty() {
            return Err(AcquisitionFailure::Verify {
                reason: format!(
                    "the delivered features lack the described column(s) {}; describe the \
                     service again",
                    missing.join(", ")
                ),
            }
            .into());
        }
        cx.bytes(merged.count, Some(merged.count))?;

        let mut transformations = vec![request_text(endpoint, &area, &today)];
        if traversal.pages.len() > 1 {
            transformations.push(match endpoint.kind {
                ServiceKind::OgcFeatures => format!(
                    "followed {} next link(s) to read {} pages",
                    traversal.pages.len() - 1,
                    traversal.pages.len()
                ),
                ServiceKind::Wfs => format!(
                    "paged with STARTINDEX through {} pages of {}",
                    traversal.pages.len(),
                    endpoint.page_size
                ),
                _ => unreachable!("not a features service"),
            });
        }
        if merged.swapped {
            transformations.push(
                "turned the service's latitude/longitude coordinates round to longitude/latitude"
                    .into(),
            );
        }
        if merged.gml {
            transformations.push("converted GML 3.2 pages to GeoJSON".into());
        }
        let mut assets = vec![capabilities];
        assets.extend(traversal.pages.iter().map(|p| ResolvedAsset {
            location: without_query(&p.url),
            bytes: Some(p.bytes),
            sha256: Some(p.sha256.clone()),
            etag: p.etag.clone(),
            last_modified: p.last_modified.clone(),
            bbox: None,
            pinned: None,
            published_checksum: None,
            item: None,
        }));
        Ok(Delivered {
            firms: None,
            lookout: None,
            file: merged.path,
            assets,
            delivered_detail: None,
            delivered_count: Some(merged.count),
            duplicate_ids: Vec::new(),
            transformations,
            completeness: Completeness::Complete,
        })
    }
}

/// One service request of the job: sent through the pinned-file client
/// (one 429 waited out, 401/403 sign-in; a redirect followed only on the
/// service's own origin, so the area's bbox never reaches another host),
/// then checked for an exception
/// body and a 2xx status.
pub(super) fn get(
    cx: &StageContext<'_>,
    client: &Client<'_>,
    url: &str,
    limit: usize,
) -> Result<HttpResponse, SessionError> {
    let response = client.send_same_origin(cx, client.request(cx, url, limit))?;
    if cx.stage == Stage::ResolveRelease
        && let Some(cache) = cx.checkpoint
    {
        // Capabilities, conformance, collection and schema bodies are also
        // subject to the metadata budget, including a format fallback.
        cache
            .borrow_mut()
            .metadata_payload(response.bytes.len() as u64)
            .map_err(super::transfer::failure)?;
    }
    check_response(url, &response).map_err(job_failure)?;
    if response.status == 206 || response.headers.contains_key("content-range") {
        return Err(AcquisitionFailure::Verify {
            reason: "the service returned a partial response for a complete document request"
                .into(),
        }
        .into());
    }
    Ok(response)
}

/// A JSON object read from `url` in the job, as describe reads it: a
/// server that answers HTML is asked once more with `f=json`.
fn get_json(
    cx: &StageContext<'_>,
    client: &Client<'_>,
    url: &str,
    limit: usize,
) -> Result<(serde_json::Map<String, serde_json::Value>, HttpResponse), SessionError> {
    let mut at = url.to_string();
    for attempt in 0..2 {
        let response = get(cx, client, &at, limit)?;
        if let Ok(serde_json::Value::Object(o)) = serde_json::from_slice(&response.bytes) {
            return Ok((o, response));
        }
        if attempt == 0 {
            at = service::with_param(url, "f", "json");
        }
    }
    Err(AcquisitionFailure::Verify {
        reason: format!("{}: not a JSON object", without_query(url)),
    }
    .into())
}

/// `resolve_release`: the service's document again, the collection still
/// there with the columns described. Returns the document as an asset.
fn resolve(
    endpoint: &ServiceEndpoint,
    descriptor: &DatasetDescriptor,
    cx: &StageContext<'_>,
    client: &Client<'_>,
) -> Result<(ResolvedAsset, BTreeSet<String>), SessionError> {
    let base = &endpoint.service_url;
    // A restored descriptor can be stale even though its kind and service
    // URL match. Never let a stored asset select an unreviewed destination.
    let product = carto_catalog::service_product_id(base, &endpoint.collection);
    let document = match endpoint.kind {
        ServiceKind::OgcFeatures => ogc_url(base, ""),
        ServiceKind::Wfs => service::wfs_capabilities_url(base),
        _ => return Err(changed(base, "the service kind changed")),
    };
    let Some(digest) = endpoint
        .capabilities
        .sha256
        .as_deref()
        .filter(|s| super::checkpoint::valid_digest(s))
    else {
        return Err(changed(
            base,
            "the capabilities digest is missing or invalid",
        ));
    };
    let original = service::feature_release_id(digest, None);
    if descriptor.id != format!("{}.{product}", endpoint.kind.provider_id())
        || descriptor.source_location != *base
        || descriptor.network.destination_host != service::authority_of(base)
        || endpoint.capabilities.location != without_query(&document)
        || !descriptor.release.id.starts_with(&original)
    {
        return Err(changed(base, "the service identity changed"));
    }
    // Recompute the edition with the original document digest and the
    // freshly advertised terms. Volatile timestamps and HTTP headers can
    // change without changing permission. Record the actual document below.
    let check_terms = |terms: Option<&str>| {
        if service::feature_release_id(digest, terms) != descriptor.release.id {
            return Err(changed(base, "the advertised terms changed"));
        }
        Ok(())
    };
    let limit = service::CAPABILITIES_LIMIT;
    let typed = |columns: &[carto_catalog::Column]| -> BTreeMap<String, String> {
        columns
            .iter()
            .map(|c| (c.name.clone(), c.data_type.clone()))
            .collect()
    };
    match endpoint.kind {
        ServiceKind::OgcFeatures => {
            let (object, landing) = get_json(cx, client, &document, limit)?;
            let advertised = service::licence_links(object.get("links"));
            drop(object);
            let asset = service::document_asset(&document, &landing);
            drop(landing);
            let conformance_url = ogc_url(base, "/conformance");
            let (conformance, _) = get_json(cx, client, &conformance_url, limit)?;
            service::ogc_conformance_check(&service::ogc_conformance(&conformance))
                .map_err(|e| changed(base, &e))?;
            let collection_url = ogc_url(base, &ogc_collection_path(&endpoint.collection));
            match get_json(cx, client, &collection_url, limit) {
                Ok((object, _)) => {
                    // Some services return the list at both routes. A 200
                    // for a replacement collection is still a changed source.
                    let collection = match object.get("id") {
                        Some(id) => {
                            (id.as_str() == Some(endpoint.collection.as_str())).then_some(&object)
                        }
                        None => object
                            .get("collections")
                            .and_then(|v| v.as_array())
                            .and_then(|list| list.iter().find(|c| c["id"] == endpoint.collection))
                            .and_then(|c| c.as_object()),
                    };
                    let Some(collection) = collection else {
                        return Err(changed(base, "the collection ID changed"));
                    };
                    if collection.get("itemType").is_some_and(|v| v != "feature") {
                        return Err(changed(base, "the collection no longer contains features"));
                    }
                    let local = service::licence_links(collection.get("links"));
                    let terms = service::ogc_terms(advertised.as_deref(), local.as_deref());
                    check_terms(terms.as_deref())?;
                }
                Err(SessionError::Acquisition(AcquisitionFailure::Transport {
                    status: Some(404 | 410),
                    ..
                })) => {
                    return Err(changed(
                        base,
                        &format!("the collection {} is gone", endpoint.collection),
                    ));
                }
                Err(e) => return Err(e),
            }
            let described = typed(&descriptor.columns);
            let mut optional = BTreeSet::new();
            if !descriptor.columns.is_empty()
                && descriptor
                    .columns
                    .iter()
                    .all(|c| c.data_type != SAMPLE_TYPE)
            {
                let url = ogc_url(
                    base,
                    &format!(
                        "/collections/{}/queryables",
                        path_segment(&endpoint.collection)
                    ),
                );
                let (queryables, _) = get_json(cx, client, &url, service::SCHEMA_LIMIT)?;
                let now = service::ogc_queryables(&queryables).unwrap_or_default();
                // JSON Schema lists mandatory names in "required". Queryable
                // properties need not appear on each feature, or even in a
                // narrow subset. The column contract is rechecked above Add.
                let required: BTreeSet<_> = queryables
                    .get("required")
                    .and_then(|v| v.as_array())
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v.as_str())
                    .collect();
                optional.extend(
                    now.iter()
                        .filter(|c| !required.contains(c.name.as_str()))
                        .map(|c| c.name.clone()),
                );
                if typed(&now) != described {
                    return Err(changed(
                        base,
                        &format!("the columns of {} changed", endpoint.collection),
                    ));
                }
            }
            Ok((asset, optional))
        }
        ServiceKind::Wfs => {
            let response = get(cx, client, &document, limit)?;
            let caps = service::wfs_capabilities(&response.bytes).map_err(|e| {
                SessionError::from(AcquisitionFailure::Verify {
                    reason: format!("{base}: {e}"),
                })
            })?;
            if let Some(notice) = caps.fee_notice {
                return Err(changed(
                    base,
                    &format!("the advertised terms changed. {notice}"),
                ));
            }
            if !caps
                .feature_types
                .iter()
                .any(|t| t.name == endpoint.collection)
            {
                return Err(changed(
                    base,
                    &format!("the feature type {} is gone", endpoint.collection),
                ));
            }
            check_terms(caps.licence_text.as_deref())?;
            let asset = service::document_asset(&document, &response);
            drop(response);
            let describe_url = wfs_url(
                base,
                "DescribeFeatureType",
                &[("TYPENAMES", service::query_value(&endpoint.collection))],
            );
            let schema = get(cx, client, &describe_url, service::SCHEMA_LIMIT)?;
            let schema = service::wfs_schema(&schema.bytes, &endpoint.collection).map_err(|e| {
                SessionError::from(AcquisitionFailure::Verify {
                    reason: format!("{base}: {e}"),
                })
            })?;
            if typed(&schema.columns) != typed(&descriptor.columns) {
                return Err(changed(
                    base,
                    &format!("the columns of {} changed", endpoint.collection),
                ));
            }
            Ok((asset, schema.optional))
        }
        _ => unreachable!("not a features service"),
    }
}

/// Fetch page `n` from `url`, stage it and read its counts and next link.
fn fetch_page(
    cx: &StageContext<'_>,
    client: &Client<'_>,
    endpoint: &ServiceEndpoint,
    area: &GeographicBounds,
    url: &str,
    (n, start): (usize, u64),
) -> Result<Page, SessionError> {
    let limit = cx.limits().max_download_bytes.min(PAGE_BODY_LIMIT as u64) as usize;
    let mut response = get(cx, client, url, limit)?;
    let gml = endpoint.kind == ServiceKind::Wfs && !is_json_format(&endpoint.output_format);
    let path = cx
        .staging()
        .join(format!("page-{n}.{}", if gml { "gml" } else { "json" }));
    let malformed = |what: String| -> SessionError {
        AcquisitionFailure::Verify {
            reason: format!("page {n} ({}): {what}", without_query(url)),
        }
        .into()
    };
    // A GML page's `next` attribute: the service says more follow.
    let mut said_next = false;
    let (returned, matched, next) = if gml {
        let counts = service::wfs_page_counts(&response.bytes).map_err(malformed)?;
        said_next = counts.next.is_some();
        (counts.members, counts.matched, None)
    } else {
        // An OGC API server that answered HTML is asked once more for
        // JSON. Keep only one response and decode the normal case once.
        let mut decoded = serde_json::from_slice::<serde_json::Value>(&response.bytes);
        if endpoint.kind == ServiceKind::OgcFeatures
            && !matches!(decoded, Ok(serde_json::Value::Object(_)))
            && !url.contains("f=")
        {
            drop(decoded);
            drop(response);
            response = get(cx, client, &service::with_param(url, "f", "json"), limit)?;
            decoded = serde_json::from_slice(&response.bytes);
        }
        let object = match decoded {
            Ok(serde_json::Value::Object(o)) => o,
            Ok(_) => return Err(malformed("not a JSON object".into())),
            Err(e) => return Err(malformed(format!("not JSON ({e})"))),
        };
        let Some(features) = object.get("features").and_then(|f| f.as_array()) else {
            return Err(malformed("not a GeoJSON feature collection".into()));
        };
        if features.iter().any(|f| !f.is_object()) {
            return Err(malformed("a GeoJSON feature is not an object".into()));
        }
        // A malformed count cannot turn a counted traversal into an
        // uncounted one. Some services encode integers as decimal strings.
        let count = |field: &str| {
            let Some(value) = object.get(field) else {
                return Ok(None);
            };
            if endpoint.kind == ServiceKind::Wfs && field == "numberMatched" && value == "unknown" {
                return Ok(None);
            }
            value
                .as_u64()
                .or_else(|| value.as_str()?.trim().parse().ok())
                .map(Some)
                .ok_or_else(|| malformed(format!("incomplete: invalid {field}")))
        };
        if count("numberReturned")?.is_some_and(|n| n != features.len() as u64) {
            return Err(malformed(
                "incomplete: the feature count differs from numberReturned".into(),
            ));
        }
        let links = match object.get("links") {
            None => &[][..],
            Some(serde_json::Value::Array(list)) if list.iter().all(|l| l.is_object()) => {
                list.as_slice()
            }
            Some(_) => return Err(malformed("incomplete: invalid page links".into())),
        };
        let mut links = links.iter().filter(|l| l["rel"].as_str() == Some("next"));
        let next = links
            .clone()
            .find(|l| l["type"].as_str().is_none_or(|t| t.contains("json")))
            .or_else(|| links.next())
            .map(|l| {
                l["href"]
                    .as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| malformed("incomplete: the next link lacks a URL".into()))
            })
            .transpose()?;
        (features.len() as u64, count("numberMatched")?, next)
    };
    let next = match endpoint.kind {
        ServiceKind::OgcFeatures => next,
        ServiceKind::Wfs => wfs_next(
            endpoint,
            area,
            start,
            returned,
            matched,
            said_next || next.is_some(),
        )?,
        _ => unreachable!("not a features service"),
    };
    if cx.checkpoint.is_some() {
        super::checkpoint::require_space(cx.staging(), response.bytes.len() as u64)
            .map_err(super::transfer::failure)?;
    }
    let mut file = std::fs::File::create(&path).map_err(|error| SessionError::Write {
        path: path.clone(),
        error,
    })?;
    file.write_all(&response.bytes)
        .and_then(|()| file.sync_all())
        .map_err(|error| SessionError::Write {
            path: path.clone(),
            error,
        })?;
    if let Some(cache) = cx.checkpoint {
        cache
            .borrow_mut()
            .staged(response.bytes.len() as u64)
            .map_err(super::transfer::failure)?;
    }
    Ok(Page {
        url: url.to_string(),
        path,
        bytes: response.bytes.len() as u64,
        sha256: crate::catalog_service::sha256_hex(&response.bytes),
        etag: response.header("etag").map(str::to_owned),
        last_modified: response.header("last-modified").map(str::to_owned),
        returned,
        matched,
        next,
        gml,
    })
}

/// The WFS page after one that started at `start` and held `returned`
/// features, by STARTINDEX.
///
/// A server may cap a page below COUNT (a server-side maximum, an
/// unadvertised CountDefault), so a short page is not taken as the last:
/// when the service counted the matches the next page is asked for while
/// fewer have arrived (the traversal then compares the count with what
/// arrived); when it did not (`numberMatched` unknown or absent) the next
/// page is asked for after every non-empty page, and only an empty page
/// ends the traversal. A GML `next` attribute always asks for it.
///
/// Without paging only one page can be read: it is incomplete when the
/// service says there is more (a count above it, `next`, a full page), or
/// when it did not count and the page is short, unless describe's
/// whole-collection count shows the page holds all of them.
pub(crate) fn wfs_next(
    endpoint: &ServiceEndpoint,
    area: &GeographicBounds,
    start: u64,
    returned: u64,
    matched: Option<u64>,
    said_next: bool,
) -> Result<Option<String>, SessionError> {
    let page_size = u64::from(endpoint.page_size);
    if endpoint.paging {
        let more = said_next
            || match matched {
                Some(m) => start + returned < m,
                None => returned > 0,
            };
        return Ok(more.then(|| wfs_page_url(endpoint, area, start + returned)));
    }
    let incomplete = |why: String| -> SessionError {
        AcquisitionFailure::Verify {
            reason: format!("incomplete: {why}"),
        }
        .into()
    };
    let no_paging = "the service does not page (ImplementsResultPaging is false)";
    if said_next {
        return Err(incomplete(format!(
            "{no_paging} but advertised a next page"
        )));
    }
    match matched {
        Some(m) if returned < m => Err(incomplete(format!(
            "{no_paging} and returned {returned} of the {m} features it matched"
        ))),
        Some(_) => Ok(None),
        None if returned >= page_size => Err(incomplete(format!(
            "{no_paging} and stopped at {returned} features"
        ))),
        None if endpoint.number_matched == Some(returned) => Ok(None),
        None => Err(incomplete(format!(
            "{no_paging} and did not count the features (numberMatched unknown); it returned \
             {returned}, fewer than the {page_size} asked for, which may be its own cap"
        ))),
    }
}

/// The merged file and what merging found.
struct Merged {
    path: PathBuf,
    count: u64,
    /// Distinct features: one per id, plus every feature without one. What
    /// is compared with `numberMatched`, so a repeated id never makes up
    /// for a feature that did not arrive.
    distinct: u64,
    duplicates: usize,
    /// Unstable paging: the reason, when a feature repeats across pages.
    unstable: Option<String>,
    /// Every property name delivered.
    properties: BTreeSet<String>,
    swapped: bool,
    gml: bool,
}

/// A GeoJSON id as text: a string as is, a number in its JSON form.
fn id_text(id: &serde_json::Value) -> Option<String> {
    match id {
        serde_json::Value::String(s) => Some(s.clone()),
        serde_json::Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// Every coordinate pair of a GeoJSON geometry.
fn each_position(geometry: &serde_json::Value, f: &mut impl FnMut(f64, f64)) {
    match geometry.get("coordinates") {
        Some(c) => positions(c, f),
        None => {
            for g in geometry["geometries"].as_array().into_iter().flatten() {
                each_position(g, f);
            }
        }
    }
}

fn positions(value: &serde_json::Value, f: &mut impl FnMut(f64, f64)) {
    let Some(items) = value.as_array() else {
        return;
    };
    if let [x, y, ..] = items.as_slice()
        && let (Some(x), Some(y)) = (x.as_f64(), y.as_f64())
    {
        f(x, y);
        return;
    }
    for item in items {
        positions(item, f);
    }
}

fn swap_positions(value: &mut serde_json::Value) {
    let Some(items) = value.as_array_mut() else {
        return;
    };
    if items.len() >= 2 && items[0].is_number() && items[1].is_number() {
        items.swap(0, 1);
        return;
    }
    for item in items {
        swap_positions(item);
    }
}

fn swap_geometry(geometry: &mut serde_json::Value) {
    if let Some(c) = geometry.get_mut("coordinates") {
        swap_positions(c);
    } else if let Some(gs) = geometry
        .get_mut("geometries")
        .and_then(|g| g.as_array_mut())
    {
        for g in gs {
            swap_geometry(g);
        }
    }
}

/// Whether a geometry's envelope, read `(x, y)` or `(y, x)`, meets `area`.
fn meets(geometry: &serde_json::Value, area: &GeographicBounds, swapped: bool) -> bool {
    let mut env: Option<(f64, f64, f64, f64)> = None;
    each_position(geometry, &mut |x, y| {
        let (lon, lat) = if swapped { (y, x) } else { (x, y) };
        env = Some(match env {
            None => (lon, lat, lon, lat),
            Some((w, s, e, n)) => (w.min(lon), s.min(lat), e.max(lon), n.max(lat)),
        });
    });
    env.is_some_and(|(w, s, e, n)| {
        w <= area.east && e >= area.west && s <= area.north && n >= area.south
    })
}

/// The features of a staged page.
fn page_features(
    cx: &StageContext<'_>,
    page: &Page,
) -> Result<Vec<serde_json::Value>, SessionError> {
    if cx.cancelled() {
        return Err(SessionError::Cancelled);
    }
    if page.gml {
        if !carto_data::gml::gml_supported().unwrap_or(false) {
            return Err(AcquisitionFailure::Verify {
                reason: "this build cannot read GML; the service offers no GeoJSON output".into(),
            }
            .into());
        }
        return carto_data::gml::gml_to_geojson_features(&page.path, FEATURE_ID, cx.cancel_flag())
            .map_err(|e| {
                if cx.cancelled() {
                    SessionError::Cancelled
                } else {
                    AcquisitionFailure::Verify {
                        reason: format!("a GML page could not be read: {e}"),
                    }
                    .into()
                }
            });
    }
    let bytes = std::fs::read(&page.path).map_err(|e| AcquisitionFailure::Verify {
        reason: format!("reading a staged page: {e}"),
    })?;
    #[derive(serde::Deserialize)]
    struct Features {
        features: Vec<serde_json::Value>,
    }
    let value: Features =
        serde_json::from_slice(&bytes).map_err(|e| AcquisitionFailure::Verify {
            reason: format!("a staged page is not GeoJSON: {e}"),
        })?;
    Ok(value.features)
}

/// Conversion can expand GML or GeoJSON. Enforce the remaining scratch
/// allowance before each buffered write, independently of wire bytes.
pub(super) struct MergedOutput<'job> {
    file: std::fs::File,
    staging: &'job std::path::Path,
    checkpoint: Option<&'job std::cell::RefCell<super::checkpoint::Checkpoint>>,
    remaining: u64,
}

impl<'job> MergedOutput<'job> {
    /// Keep the job's staging handles separate from progress and network
    /// state, so ID batches can stream directly to this bounded output.
    pub(super) fn buffered(
        file: std::fs::File,
        cx: &StageContext<'job>,
        raw_bytes: u64,
    ) -> std::io::BufWriter<Self> {
        let budget = carto_catalog::TransferBudget::for_limits(
            cx.limits().max_download_bytes,
            cx.limits().chunk_bytes as u64,
        );
        std::io::BufWriter::with_capacity(
            carto_catalog::DOWNLOAD_CHUNK_BYTES as usize,
            Self {
                file,
                staging: cx.staging,
                checkpoint: cx.checkpoint,
                remaining: budget.scratch_bytes.saturating_sub(raw_bytes),
            },
        )
    }
}

impl Write for MergedOutput<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let size = bytes.len() as u64;
        if size > self.remaining {
            return Err(std::io::Error::other(
                "service transfer staging budget exhausted",
            ));
        }
        if self.checkpoint.is_some() {
            super::checkpoint::require_space(self.staging, size)?;
        }
        let written = self.file.write(bytes)?;
        self.remaining -= written as u64;
        if let Some(cache) = self.checkpoint {
            cache.borrow_mut().staged(written as u64)?;
        }
        Ok(written)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}

/// `verify`'s merge: the pages into `staging/features.geojson`, ids
/// checked, coordinates turned round when the service sent lat/lon.
fn merge(
    cx: &mut StageContext<'_>,
    descriptor: &DatasetDescriptor,
    endpoint: &ServiceEndpoint,
    area: &GeographicBounds,
    pages: &[Page],
    optional: &BTreeSet<String>,
) -> Result<Merged, SessionError> {
    let keyed = descriptor.feature_key.is_some();
    // A JSON WFS answer in a lat/lon urn: which order did the service use?
    let maybe_lat_lon = endpoint.kind == ServiceKind::Wfs
        && is_json_format(&endpoint.output_format)
        && endpoint.bbox_axis_order == ServiceAxisOrder::LatLon;
    let mut swapped = false;
    if maybe_lat_lon {
        // A first coordinate beyond ±90 can only be a longitude, a second
        // one only a latitude in the other order; otherwise the order whose
        // features meet the requested area more often wins (a tie, as for a
        // whole-world area, keeps RFC 7946's lon/lat).
        let (mut as_is, mut turned) = (0u64, 0u64);
        let (mut x_beyond, mut y_beyond) = (false, false);
        for page in pages {
            for f in page_features(cx, page)? {
                as_is += u64::from(meets(&f["geometry"], area, false));
                turned += u64::from(meets(&f["geometry"], area, true));
                each_position(&f["geometry"], &mut |x, y| {
                    x_beyond |= x.abs() > 90.0;
                    y_beyond |= y.abs() > 90.0;
                });
            }
        }
        swapped = match (x_beyond, y_beyond) {
            (true, false) => false,
            (false, true) => true,
            _ => turned > as_is,
        };
    }
    let path = cx.staging().join("features.geojson");
    let file = std::fs::File::create(&path).map_err(|error| SessionError::Write {
        path: path.clone(),
        error,
    })?;
    let raw_bytes: u64 = pages.iter().map(|p| p.bytes).sum();
    let mut out = MergedOutput::buffered(file, cx, raw_bytes);
    let write_error = |error: std::io::Error| SessionError::Write {
        path: PathBuf::from(&path),
        error,
    };
    out.write_all(b"{\"type\":\"FeatureCollection\",\"features\":[\n")
        .map_err(write_error)?;
    let mut count = 0u64;
    // Keep the duplicate flag in the index so many duplicate IDs cannot
    // turn a bounded traversal into a quadratic scan of all reported IDs.
    let mut seen: BTreeMap<String, (usize, String, bool)> = BTreeMap::new();
    let mut duplicates = 0;
    let mut without_id = 0u64;
    let mut unstable: Option<String> = None;
    let mut properties: BTreeSet<String> = BTreeSet::new();
    let mut gml = false;
    for (p, page) in pages.iter().enumerate() {
        gml |= page.gml;
        for (i, mut feature) in page_features(cx, page)?.into_iter().enumerate() {
            if count.is_multiple_of(1000) && cx.cancelled() {
                return Err(SessionError::Cancelled);
            }
            let id = feature.get("id").and_then(id_text);
            match &id {
                None if keyed => {
                    return Err(AcquisitionFailure::Verify {
                        reason: format!("feature {} on page {} has no id", i + 1, p + 1),
                    }
                    .into());
                }
                None => without_id += 1,
                Some(id) => {
                    let digest = crate::catalog_service::sha256_hex(
                        serde_json::to_string(&feature)
                            .unwrap_or_default()
                            .as_bytes(),
                    );
                    match seen.get_mut(id) {
                        Some((first, d, _)) if *d == digest && *first != p => {
                            unstable.get_or_insert_with(|| {
                                format!(
                                    "unstable paging: the same feature on pages {} and {}",
                                    *first + 1,
                                    p + 1
                                )
                            });
                        }
                        Some((_, _, reported)) => {
                            if !*reported {
                                duplicates += 1;
                                *reported = true;
                            }
                        }
                        None => {
                            seen.insert(id.clone(), (p, digest, false));
                        }
                    }
                }
            }
            let raw_id = feature
                .as_object_mut()
                .and_then(|f| f.remove("id"))
                .filter(|v| !v.is_null());
            if !feature["properties"].is_object() {
                feature["properties"] = serde_json::Value::Object(Default::default());
            }
            if let Some(raw_id) = raw_id {
                feature["properties"][FEATURE_ID] = raw_id;
            }
            if count == 0
                && let Some(props) = feature["properties"].as_object_mut()
            {
                // Seed the first row once, never replace a value. GDAL can
                // then project all optional columns across the merged stream
                // and represent absences on later rows as database NULLs.
                for field in optional {
                    props
                        .entry(field.clone())
                        .or_insert(serde_json::Value::Null);
                }
            }
            if let Some(props) = feature["properties"].as_object() {
                properties.extend(props.keys().cloned());
            }
            if swapped && let Some(g) = feature.get_mut("geometry") {
                swap_geometry(g);
            }
            if count > 0 {
                out.write_all(b",\n").map_err(write_error)?;
            }
            serde_json::to_writer(&mut out, &feature).map_err(|e| SessionError::Write {
                path: PathBuf::from(&path),
                error: std::io::Error::other(e),
            })?;
            count += 1;
        }
    }
    out.write_all(b"\n]}\n").map_err(write_error)?;
    let file = out
        .into_inner()
        .map_err(|e| write_error(e.into_error()))?
        .file;
    file.sync_all().map_err(write_error)?;
    let distinct = seen.len() as u64 + without_id;
    Ok(Merged {
        path,
        count,
        distinct,
        duplicates,
        unstable,
        properties,
        swapped,
        gml,
    })
}
