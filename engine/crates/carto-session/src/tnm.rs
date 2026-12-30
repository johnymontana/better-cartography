//! Find 3DEP products for an area in The National Map (#354).
//!
//! The authorized USGS search before Add: TNM Access's products
//! search, `GET <api>?datasets=<name>&bbox=<minX>,<minY>,<maxX>,<maxY>
//! &prodFormats=GeoTIFF&max=50&offset=<n>` (unauthenticated; the bbox is the
//! frozen EPSG:4326 lon/lat area). 1 m also checks FGDC tile records.
//! Three steps, as Connect a Service
//! (#349) does, so no lock is held across the network:
//!
//! 1. [`Session::prepare_elevation_query`], under the lock: the dataset is a
//!    searchable 3DEP product and the area is frozen now.
//! 2. [`query_elevation_products`], off the lock: pages of at most 50 until
//!    `total` (at most [`MAX_TNM_PAGES`]), each body capped at 4 MiB, one
//!    429 waited out (its `Retry-After` up to a minute, or a second when it
//!    gives none; the inline search, which holds the lock, waits at most
//!    [`INLINE_MAX_RETRY_WAIT_S`]); then every item is classified.
//! 3. [`Session::catalog_add_elevation_products`], under the lock: the
//!    selection becomes the dataset's release and files, only when every
//!    blocking conflict is accepted. Nothing reaches the document.
//!
//! Classification never treats one product as another: an item is the
//! dataset's product only when its download path is
//! `StagedProducts/Elevation/<segment>/` of that product, a GeoTIFF on the
//! dataset's declared host. Anything else is listed under `excluded` with
//! the reason (mixed resolution, another host, no bounding box, not a
//! `.tif`). For arc-second products the newest `publicationDate` of each 1°
//! cell is selected; older versions stay listed, superseded. `lastUpdated`
//! is shown but never ranks: it changes on metadata-only edits.

#[path = "tnm_project.rs"]
pub(crate) mod project;
#[path = "tnm_s1m.rs"]
pub(crate) mod s1m;

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use carto_catalog::{
    ACCEPTABLE_CONFLICTS, Area, AreaKind, AssetItem, ElevationCandidate, ElevationProductSearch,
    ExcludedProduct, GeographicBounds, Release, ResolvedAsset, SelectionConflict,
    THREE_DEP_PRODUCTS, TNM_PRODUCTS_URL, ThreeDepProduct, TnmSelection, UNSUPPORTED_PRODUCTS,
    USGS_PROVIDER_ID, selection_note, three_dep_product, tnm_release_id, uncovered_cells,
    uncovered_text,
};
use carto_data::http::{HttpError, HttpRequest, HttpResponse};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::acquisition::{AcquisitionFailure, AcquisitionLimits, authority_matches, utc_today};
use crate::catalog::Frozen;
use crate::catalog_service::{
    CAPABILITIES_LIMIT, Fetch, ServiceFault, check_response, document_asset, invalid, query_value,
    without_query,
};
use crate::{Session, SessionError};

/// Items asked for per page.
pub(crate) const TNM_PAGE_SIZE: u64 = 50;
/// The most pages read; a search that needs more is refused.
pub(crate) const MAX_TNM_PAGES: u64 = 10;
/// The longest `Retry-After` waited out once, off the lock (the app).
pub(crate) const MAX_RETRY_WAIT_S: u64 = 60;
/// The longest `Retry-After` waited out once by the inline search
/// (`carto catalog 3dep`, `catalog.elevation_products.query`), which holds
/// the engine lock: a longer one is refused at once as throttled.
pub(crate) const INLINE_MAX_RETRY_WAIT_S: u64 = 10;
/// The wait before the one retry of a 429 without `Retry-After`.
pub(crate) const DEFAULT_RETRY_WAIT_S: u64 = 1;

/// A search request, as `Session::catalog_query_elevation_products`,
/// `Engine.catalog_query_elevation_products` and
/// `catalog.elevation_products.query` take it.
#[derive(Debug, Clone, PartialEq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ElevationProductQuery {
    /// `usgs.3dep-1as`, `usgs.3dep-13as` `usgs.3dep-1m` or `usgs.3dep-s1m`.
    pub dataset_id: String,
    pub area: AreaKind,
    /// Blocking conflict codes the user accepts: `metadata_missing`,
    /// `vertical_reference_outside_conus`.
    #[serde(default)]
    pub accept: Vec<String>,
    /// Exact project id returned by the survey search. Never a title, tile or date.
    pub project_id: Option<String>,
    /// Required to disambiguate a project published in more than one zone.
    pub utm_zone: Option<u8>,
}

/// A search, frozen under the lock: what [`query_elevation_products`] reads.
#[derive(Debug, Clone)]
pub struct PreparedElevationQuery {
    dataset_id: String,
    product: &'static ThreeDepProduct,
    area: Area,
    api_url: String,
    destination_host: String,
    prefix: String,
    project_id: Option<String>,
    utm_zone: Option<u8>,
    accept: Vec<String>,
}

/// The products-search URL of `offset` for `dataset` and `bounds`: the one
/// builder the client and its tests share (a fault-server route is the
/// exact path and query). `f64` display is the shortest exact form.
pub fn tnm_products_url(
    api_url: &str,
    tnm_dataset: &str,
    bounds: &GeographicBounds,
    offset: u64,
) -> String {
    format!(
        "{api_url}?datasets={}&bbox={},{},{},{}&prodFormats=GeoTIFF&max={TNM_PAGE_SIZE}\
         &offset={offset}",
        query_value(tnm_dataset),
        bounds.west,
        bounds.south,
        bounds.east,
        bounds.north
    )
}

impl Session {
    /// Check `q` and freeze its area, under the lock and without a request:
    /// the dataset is a searchable USGS product (not the pinned benchmark),
    /// the accepted codes are acceptable ones, and the area is one lon/lat
    /// rectangle now.
    pub fn prepare_elevation_query(
        &self,
        q: ElevationProductQuery,
    ) -> Result<PreparedElevationQuery, SessionError> {
        let Some(descriptor) = self.catalog().describe(&q.dataset_id) else {
            return Err(invalid(
                "/dataset_id",
                "missing_target",
                format!("no catalog dataset {}", q.dataset_id),
            ));
        };
        let product = (descriptor.provider_id == USGS_PROVIDER_ID)
            .then(|| three_dep_product(&descriptor.product))
            .flatten()
            .ok_or_else(|| {
                invalid(
                    "/dataset_id",
                    "unsupported",
                    format!("{} is not a USGS 3DEP dataset", q.dataset_id),
                )
            })?;
        if descriptor.product != product.product {
            return Err(invalid(
                "/dataset_id",
                "unsupported",
                format!(
                    "{} is a pinned publication; it is added without a search",
                    q.dataset_id
                ),
            ));
        }
        if let Some(code) = q
            .accept
            .iter()
            .find(|c| !ACCEPTABLE_CONFLICTS.contains(&c.as_str()))
        {
            return Err(invalid(
                "/accept",
                "enum",
                format!(
                    "{code} cannot be accepted; accept one of {}",
                    ACCEPTABLE_CONFLICTS.join(", ")
                ),
            ));
        }
        if q.project_id
            .as_ref()
            .is_some_and(|s| !carto_catalog::valid_project_id(s))
            || q.utm_zone
                .is_some_and(|zone| !(1..=23).contains(&zone) || q.project_id.is_none())
            || (q.project_id.is_some() && q.dataset_id != carto_catalog::PROJECT_1M)
            || (!q.accept.is_empty() && carto_catalog::is_usgs_window(&q.dataset_id))
        {
            return Err(invalid(
                "/project_id",
                "range",
                "Choose a listed 1 m project ID and NAD83 UTM zone. Survey conflicts cannot be accepted.",
            ));
        }
        let area = match self.freeze_area(q.area)? {
            Frozen::Area(area) => area,
            Frozen::Unsupported { reason, .. } => return Err(invalid("/area", "range", reason)),
        };
        let mut accept = q.accept;
        accept.sort();
        accept.dedup();
        Ok(PreparedElevationQuery {
            dataset_id: q.dataset_id,
            product,
            area,
            api_url: self
                .tnm_api_url
                .clone()
                .unwrap_or_else(|| TNM_PRODUCTS_URL.to_string()),
            destination_host: descriptor.network.destination_host.clone(),
            prefix: descriptor.source_location.clone(),
            project_id: q.project_id,
            utm_zone: q.utm_zone,
            accept,
        })
    }

    /// Make `search`'s selection the dataset's release and files in this
    /// session's catalog (a newer search replaces an older one), under the
    /// lock. Refused when a blocking conflict is not accepted or the search
    /// is not one of this catalog's datasets. A search without a selection
    /// stores nothing. Nothing reaches the document (no Undo step).
    pub fn catalog_add_elevation_products(
        &mut self,
        mut search: ElevationProductSearch,
    ) -> Result<ElevationProductSearch, SessionError> {
        search.stored = false;
        if search.selection.is_none() && !carto_catalog::is_usgs_window(&search.dataset_id) {
            return Ok(search);
        }
        // A fresh project search must not silently leave an older overlapping
        // survey acquirable while the user is choosing again.
        let provider = self
            .catalog()
            .provider(USGS_PROVIDER_ID)
            .and_then(|p| p.as_usgs())
            .ok_or_else(|| SessionError::Other("this catalog has no USGS provider".into()))?;
        let usgs = if let Some(selection) = search.selection.clone() {
            if let Some(c) = search.conflicts.iter().find(|c| c.blocking && !c.accepted) {
                return Err(invalid(
                    "/accept",
                    "conflict",
                    format!("{}: {}; nothing is stored", c.code, c.reason),
                ));
            }
            if selection.dataset_id != search.dataset_id {
                return Err(invalid(
                    "/selection",
                    "mismatch",
                    "the selection is for another dataset",
                ));
            }
            provider
                .with_selection(selection)
                .map_err(|e| invalid("/selection", "range", e.to_string()))?
        } else {
            provider.without_selection(&search.dataset_id)
        };
        let base = match &self.acquisition_catalog {
            Some(catalog) => catalog.clone(),
            None => std::sync::Arc::new(
                carto_catalog::Catalog::from_json(carto_catalog::BUNDLED_DESCRIPTORS)
                    .map_err(|e| SessionError::Other(e.to_string()))?,
            ),
        };
        let catalog = carto_catalog::Catalog::with_replaced_provider(&base, Box::new(usgs))
            .map_err(|e| SessionError::Other(e.to_string()))?;
        self.acquisition_catalog = Some(std::sync::Arc::new(catalog));
        search.stored = search.selection.is_some();
        Ok(search)
    }

    /// Prepare, search and store inline: what `carto catalog 3dep` and
    /// `catalog.elevation_products.query` run. The engine lock is held
    /// across the requests (at most [`MAX_TNM_PAGES`]), so a 429 is waited
    /// out only when it asks for at most [`INLINE_MAX_RETRY_WAIT_S`]; a
    /// longer `Retry-After` is refused at once as throttled. The app
    /// searches off the lock instead ([`query_elevation_products`]).
    pub fn catalog_query_elevation_products(
        &mut self,
        q: ElevationProductQuery,
    ) -> Result<ElevationProductSearch, SessionError> {
        let prepared = self.prepare_elevation_query(q)?;
        let search = query_elevation_products_waiting(
            &prepared,
            &AcquisitionLimits::default(),
            &AtomicBool::new(false),
            INLINE_MAX_RETRY_WAIT_S,
        )?;
        self.catalog_add_elevation_products(search)
    }

    /// Search The National Map at `<base_url>/api/v1/products` and read
    /// every USGS file from `base_url` (`http://127.0.0.1:PORT`) instead of
    /// tnmaccess.nationalmap.gov and prd-tnm.s3.amazonaws.com, through
    /// [`carto_catalog::usgs_rebased`]; the pinned benchmark keeps its
    /// path, size and digest. `None` restores both. Tests and the CLI's
    /// hidden `--tnm-base-url` only; never a default. Like the other
    /// overrides it rebuilds from the bundled catalog, so the last call
    /// wins.
    pub fn set_catalog_usgs_base_url(
        &mut self,
        base_url: Option<&str>,
    ) -> Result<(), SessionError> {
        let Some(base_url) = base_url else {
            self.acquisition_catalog = None;
            self.tnm_api_url = None;
            return Ok(());
        };
        if !(base_url.starts_with("http://") || base_url.starts_with("https://")) {
            return Err(SessionError::Other(
                "the USGS base URL must be http(s)".into(),
            ));
        }
        let rebased = carto_catalog::usgs_rebased(base_url)
            .map_err(|e| SessionError::Other(e.to_string()))?;
        self.replace_catalog_provider(Box::new(rebased))?;
        self.tnm_api_url = Some(format!(
            "{}/api/v1/products",
            base_url.trim_end_matches('/')
        ));
        Ok(())
    }
}

/// Search The National Map for `p`, off the lock: pages of 50 until
/// `total`, each body capped at 4 MiB, one 429 waited out (`Retry-After`,
/// at most a minute; [`DEFAULT_RETRY_WAIT_S`] when it gives none), `cancel`
/// polled by every request. `total: 0` is a valid empty result. A
/// non-empty `errors`, a body that is not JSON, a missing `total`, `items`
/// or `errors`, or more than [`MAX_TNM_PAGES`] pages is refused, naming
/// why.
pub fn query_elevation_products(
    p: &PreparedElevationQuery,
    limits: &AcquisitionLimits,
    cancel: &AtomicBool,
) -> Result<ElevationProductSearch, SessionError> {
    query_elevation_products_waiting(p, limits, cancel, MAX_RETRY_WAIT_S)
}

/// [`query_elevation_products`] waiting out a `Retry-After` of at most
/// `max_wait_s`.
fn query_elevation_products_waiting(
    p: &PreparedElevationQuery,
    limits: &AcquisitionLimits,
    cancel: &AtomicBool,
    max_wait_s: u64,
) -> Result<ElevationProductSearch, SessionError> {
    let timeout = limits.request_timeout;
    let mut fetch = |at: &str, limit: usize| -> Result<HttpResponse, SessionError> {
        // Only S1M explicitly verifies one byte of a listed COG during
        // discovery. Reject an ignored range before accepting its body.
        let probe = p.dataset_id == carto_catalog::SEAMLESS_1M
            && at.starts_with(&p.prefix)
            && at.ends_with(".tif")
            && limit == 1;
        let request = HttpRequest {
            url: at,
            range: probe.then_some((0, 0)),
            if_match: None,
            bearer: None,
            limit,
            timeout,
        };
        let response = if probe {
            carto_data::http::partial_hop(&request, cancel)
        } else {
            carto_data::http::fetch_same_origin(&request, cancel)
        };
        response.map_err(|e| match e {
            HttpError::Cancelled => SessionError::Cancelled,
            HttpError::Timeout => AcquisitionFailure::Timeout {
                location: without_query(at),
            }
            .into(),
            HttpError::TooLarge { limit } => invalid(
                "/area",
                "range",
                format!(
                    "The National Map's answer is larger than {limit} bytes, the most this build \
                     reads; choose a smaller area"
                ),
            ),
            other => SessionError::Other(format!("could not read {}: {other}", without_query(at))),
        })
    };
    let wait = |seconds: u64| {
        let end = std::time::Instant::now() + Duration::from_secs(seconds);
        while !cancel.load(Ordering::Acquire) {
            let Some(left) = end.checked_duration_since(std::time::Instant::now()) else {
                return;
            };
            std::thread::sleep(left.min(Duration::from_millis(50)));
        }
    };
    query_with(p, &utc_today(), limits, max_wait_s, &mut fetch, &wait)
}

fn fault(error: ServiceFault) -> SessionError {
    match error {
        ServiceFault::SignIn => invalid(
            "/dataset_id",
            "auth_required",
            "The National Map asked for sign-in; its products search is public, so nothing was \
             sent with a credential",
        ),
        ServiceFault::Exception { .. } => invalid(
            "/tnm",
            "service_exception",
            "The National Map returned a service exception. Review the search area or try again later.",
        ),
        ServiceFault::Status { status, location } => {
            SessionError::Other(format!("could not read {location}: HTTP {status}"))
        }
        ServiceFault::Malformed { location, what } => {
            invalid("/tnm", "malformed", format!("{location}: {what}"))
        }
        ServiceFault::Unsupported(message) => invalid("/tnm", "unsupported", message),
        ServiceFault::Session(error) => error,
    }
}

fn malformed(url: &str, what: impl Into<String>) -> SessionError {
    invalid(
        "/tnm",
        "malformed",
        format!(
            "{} is not a products answer: {}",
            without_query(url),
            what.into()
        ),
    )
}

/// One GET, waiting out one 429: its `Retry-After` when that is at most
/// `max_wait_s`, else [`DEFAULT_RETRY_WAIT_S`] when it gives none (or not
/// as seconds). A longer wait, or a second 429, is throttled.
pub(crate) fn get(
    url: &str,
    limits: &AcquisitionLimits,
    max_wait_s: u64,
    fetch: &mut Fetch<'_>,
    wait: &dyn Fn(u64),
) -> Result<HttpResponse, SessionError> {
    let mut throttled = 0;
    loop {
        let response = fetch(url, CAPABILITIES_LIMIT)?;
        if response.status != 429 {
            check_response(url, &response).map_err(fault)?;
            return Ok(response);
        }
        let retry = response
            .header("retry-after")
            .and_then(|v| v.trim().parse::<u64>().ok());
        if throttled >= limits.max_retries_after_429 || retry.is_some_and(|s| s > max_wait_s) {
            return Err(AcquisitionFailure::Throttled {
                retry_after_s: retry,
            }
            .into());
        }
        throttled += 1;
        wait(retry.unwrap_or(DEFAULT_RETRY_WAIT_S.min(max_wait_s)));
    }
}

/// [`query_elevation_products`] with the requests made by `fetch`, the date
/// given and waits made by `wait` (a `Retry-After` of at most
/// `max_wait_s`).
pub(crate) fn query_with(
    p: &PreparedElevationQuery,
    today: &str,
    limits: &AcquisitionLimits,
    max_wait_s: u64,
    fetch: &mut Fetch<'_>,
    wait: &dyn Fn(u64),
) -> Result<ElevationProductSearch, SessionError> {
    let bounds = p.area.bounds;
    let request_url = tnm_products_url(&p.api_url, p.product.tnm_dataset, &bounds, 0);
    let mut pages = Vec::new();
    let mut items: Vec<Map<String, Value>> = Vec::new();
    let mut total: Option<u64> = None;
    let mut offset = 0u64;
    loop {
        let url = tnm_products_url(&p.api_url, p.product.tnm_dataset, &bounds, offset);
        let response = get(&url, limits, max_wait_s, fetch, wait)?;
        let value: Value = serde_json::from_slice(&response.bytes)
            .map_err(|e| malformed(&url, format!("not JSON ({e})")))?;
        let Value::Object(mut page) = value else {
            return Err(malformed(&url, "not a JSON object"));
        };
        let errors = match page.remove("errors") {
            Some(Value::Array(errors)) => errors,
            _ => return Err(malformed(&url, "no `errors` array")),
        };
        if !errors.is_empty() {
            // The server can echo signed URLs, tokens and user input. Keep
            // a known, actionable diagnostic without relaying any payload.
            let reason = if errors.iter().any(|v| {
                v.as_str().is_some_and(|s| {
                    s.ends_with("property bbox must be numeric and have at least four numbers")
                })
            }) {
                "The National Map rejected the area. The bbox must be numeric and have at least four numbers."
            } else {
                "The National Map reported a search error. Review the area or try again later."
            };
            return Err(invalid("/tnm", "service_exception", reason));
        }
        let Some(page_total) = page.get("total").and_then(Value::as_u64) else {
            return Err(malformed(&url, "no `total` count"));
        };
        let page_items = match page.remove("items") {
            Some(Value::Array(items)) => items,
            _ => return Err(malformed(&url, "no `items` array")),
        };
        let mut page_record = document_asset(&url, &response);
        if carto_catalog::is_usgs_window(&p.dataset_id) {
            // This page is identified by its digest, not by free-form response headers.
            page_record.etag = None;
            page_record.last_modified = None;
        }
        pages.push(page_record);
        let total = *total.get_or_insert(page_total);
        if total.div_ceil(TNM_PAGE_SIZE) > MAX_TNM_PAGES {
            return Err(invalid(
                "/area",
                "range",
                format!(
                    "The National Map lists {total} products for this area; this build reads at \
                     most {} ({MAX_TNM_PAGES} pages of {TNM_PAGE_SIZE}); too many products; \
                     choose a smaller area",
                    MAX_TNM_PAGES * TNM_PAGE_SIZE
                ),
            ));
        }
        let got = page_items.len() as u64;
        for (i, item) in page_items.into_iter().enumerate() {
            match item {
                Value::Object(item) => items.push(item),
                _ => return Err(malformed(&url, format!("items[{i}] is not an object"))),
            }
        }
        offset += got;
        if offset >= total {
            break;
        }
        if got == 0 {
            return Err(malformed(
                &url,
                format!("no items at offset {offset} of {total}; the listing stopped part way"),
            ));
        }
        if pages.len() as u64 >= MAX_TNM_PAGES {
            return Err(invalid(
                "/area",
                "range",
                format!(
                    "The National Map's listing needs more than {MAX_TNM_PAGES} pages; too many \
                     products; choose a smaller area"
                ),
            ));
        }
    }
    classify(
        p,
        today,
        request_url,
        pages,
        total.unwrap_or(0),
        items,
        fetch,
    )
}

/// The product of a download path: the segment after
/// `StagedProducts/Elevation/`.
fn product_of_path(path: &str) -> Option<&'static ThreeDepProduct> {
    let rest = path.split("/StagedProducts/Elevation/").nth(1)?;
    let segment = rest.split('/').next()?;
    THREE_DEP_PRODUCTS.iter().find(|p| p.url_segment == segment)
}

/// `n44w111` from `…/n44w111/USGS_1_n44w111_20250122.tif`.
fn arc_cell(path: &str) -> Option<String> {
    let mut parts = path.rsplit('/');
    parts.next()?;
    let dir = parts.next()?;
    let b = dir.as_bytes();
    let ok = b.len() == 7
        && matches!(b[0], b'n' | b's')
        && b[1..3].iter().all(u8::is_ascii_digit)
        && matches!(b[3], b'e' | b'w')
        && b[4..7].iter().all(u8::is_ascii_digit);
    ok.then(|| dir.to_string())
}

/// `(zone, "12 x49y482")` from a 1 m title "USGS 1 Meter 12 x49y482 …";
/// older titles name no zone.
fn metre_tile(title: &str) -> (Option<u32>, Option<String>) {
    let words: Vec<&str> = title.split_whitespace().collect();
    let tile = |w: &str| w.starts_with('x') && w.contains('y');
    for (i, w) in words.iter().enumerate() {
        if tile(w) {
            let zone = i
                .checked_sub(1)
                .and_then(|j| words[j].parse::<u32>().ok())
                .filter(|z| (1..=60).contains(z));
            let cell = match zone {
                Some(z) => format!("{z} {w}"),
                None => w.to_string(),
            };
            return (zone, Some(cell));
        }
    }
    (None, None)
}

/// Whether `b`'s centre lies in the conterminous United States, where
/// NAVD88 is 3DEP's vertical datum.
fn in_conus(b: &GeographicBounds) -> bool {
    let lon = (b.west + b.east) / 2.0;
    let lat = (b.south + b.north) / 2.0;
    (-125.0..=-66.0).contains(&lon) && (24.0..=50.0).contains(&lat)
}

fn text(item: &Map<String, Value>, key: &str) -> Option<String> {
    item.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn bounds_of(item: &Map<String, Value>) -> Option<GeographicBounds> {
    let b = item.get("boundingBox")?.as_object()?;
    let n = |k: &str| b.get(k).and_then(Value::as_f64);
    let g = GeographicBounds {
        west: n("minX")?,
        south: n("minY")?,
        east: n("maxX")?,
        north: n("maxY")?,
    };
    g.is_valid().then_some(g)
}

/// Verify all externally displayed 1 m identities before even forming an
/// exclusion. A ScienceBase item has a 24-hex ObjectId. A project title
/// must reconstruct from its canonical Projects/ path.
fn verified_metre_record(p: &PreparedElevationQuery, item: &Map<String, Value>) -> Option<()> {
    let field = |k: &str| item.get(k)?.as_str();
    let id = field("sourceId")?;
    if id.len() != 24
        || !id.bytes().all(|b| b.is_ascii_hexdigit())
        || field("format")? != "GeoTIFF"
        || !carto_catalog::valid_survey_date(field("publicationDate")?)
    {
        return None;
    }
    let url = without_query(field("downloadURL")?);
    let path = url.strip_prefix(&p.prefix)?;
    let expected = if p.dataset_id == carto_catalog::SEAMLESS_1M {
        let date = field("publicationDate")?;
        let grid = carto_catalog::S1mGrid::parse(path, date)?;
        format!("S1M {} {}", grid.name(), date.replace('-', ""))
    } else {
        carto_catalog::ProjectFootprint::parse(path)?.title()
    };
    (field("title")? == expected).then_some(())
}

/// One listed item, or why it is excluded.
fn candidate(
    p: &PreparedElevationQuery,
    item: &Map<String, Value>,
) -> Result<ElevationCandidate, ExcludedProduct> {
    if carto_catalog::is_usgs_window(&p.dataset_id) && verified_metre_record(p, item).is_none() {
        return Err(ExcludedProduct {
            source_id: None,
            title: "Unverified 1 m record".into(),
            reason: "Unexpected tile path, source ID, date, title or format".into(),
        });
    }
    let source_id = text(item, "sourceId");
    let title = text(item, "title").unwrap_or_else(|| "untitled".into());
    let exclude = |reason: String| ExcludedProduct {
        source_id: source_id.clone(),
        title: title.clone(),
        reason,
    };
    let Some(id) = source_id.clone() else {
        return Err(exclude("no sourceId: the product cannot be pinned".into()));
    };
    let Some(url) = text(item, "downloadURL") else {
        return Err(exclude("no downloadURL".into()));
    };
    let url = without_query(&url);
    let Ok(parsed) = url::Url::parse(&url) else {
        return Err(exclude("malformed product URL".into()));
    };
    if !authority_matches(&url, &p.destination_host) {
        return Err(exclude(format!(
            "downloads from {}, not {}, the dataset's declared host",
            parsed.host_str().unwrap_or("no host"),
            p.destination_host
        )));
    }
    if carto_catalog::is_usgs_window(&p.dataset_id)
        && (!url.starts_with(&p.prefix)
            || url.contains(['%', '\\', '@'])
            || url.split('/').any(|part| part == "." || part == ".."))
    {
        return Err(exclude("unexpected project tile path".into()));
    }
    let path = parsed.path().to_string();
    if !path.to_ascii_lowercase().ends_with(".tif") {
        return Err(exclude(
            "not a GeoTIFF (.tif) file; archives are not read in this build".into(),
        ));
    }
    let Some(product) = product_of_path(&path) else {
        return Err(exclude(format!(
            "not a 1, 1/3 arc-second or 1 m product; {UNSUPPORTED_PRODUCTS} are not supported"
        )));
    };
    if product.product != p.product.product {
        return Err(exclude(format!(
            "a {} product, not {}: resolutions are not mixed; choose that dataset to use it",
            product.native_resolution, p.product.native_resolution
        )));
    }
    let Some(bounds) = bounds_of(item) else {
        return Err(exclude("no valid boundingBox".into()));
    };
    if !bounds.intersects(&p.area.bounds) {
        return Err(exclude("its bounding box does not meet the area".into()));
    }
    let (horizontal_crs, cell) = if product.pixel_deg.is_some() {
        (product.horizontal_crs.to_string(), arc_cell(&path))
    } else if p.dataset_id == carto_catalog::SEAMLESS_1M {
        let grid = url
            .strip_prefix(&p.prefix)
            .and_then(|relative| {
                carto_catalog::S1mGrid::parse(relative, &text(item, "publicationDate")?)
            })
            .ok_or_else(|| exclude("Not a dated S1M Albers tile".into()))?;
        (carto_catalog::S1M_CRS.to_string(), Some(grid.name()))
    } else {
        let (zone, cell) = metre_tile(&title);
        let crs = zone.map_or_else(
            || "NAD83 / UTM, zone not in the title".to_string(),
            |z| format!("EPSG:269{z:02}"),
        );
        (crs, cell)
    };
    Ok(ElevationCandidate {
        source_id: id.clone(),
        title,
        publication_date: text(item, "publicationDate"),
        last_updated: text(item, "lastUpdated").filter(|s| {
            !carto_catalog::is_usgs_window(&p.dataset_id)
                || (s.len() <= 35
                    && s.get(..10).is_some_and(carto_catalog::valid_survey_date)
                    && s.bytes().all(|b| {
                        b.is_ascii_digit() || matches!(b, b'T' | b'Z' | b'-' | b':' | b'+' | b'.')
                    }))
        }),
        download_url: url,
        size_bytes: item.get("sizeInBytes").and_then(Value::as_u64),
        bounds,
        format: text(item, "format").unwrap_or_else(|| "GeoTIFF".into()),
        metadata_url: text(item, "metaUrl")
            .map(|u| without_query(&u))
            .filter(|url| {
                !carto_catalog::is_usgs_window(&p.dataset_id)
                    || url == &format!("https://www.sciencebase.gov/catalog/item/{id}")
            }),
        cell,
        horizontal_crs,
        native_resolution: product.native_resolution.to_string(),
        survey: None,
        selected: false,
        superseded_by: None,
    })
}

fn classify(
    p: &PreparedElevationQuery,
    today: &str,
    request_url: String,
    pages: Vec<ResolvedAsset>,
    total: u64,
    items: Vec<Map<String, Value>>,
    fetch: &mut Fetch<'_>,
) -> Result<ElevationProductSearch, SessionError> {
    let mut candidates = Vec::new();
    let mut excluded = Vec::new();
    for item in &items {
        match candidate(p, item) {
            Ok(c) => candidates.push(c),
            Err(x) => excluded.push(x),
        }
    }
    excluded.push(ExcludedProduct {
        source_id: None,
        title: UNSUPPORTED_PRODUCTS.into(),
        reason: "not supported in this build; not searched".into(),
    });
    let mut conflicts = Vec::new();
    let mut surveys = Vec::new();
    let mut project_note = None;
    let mut seamless_files = None;
    // The 1° cells of the area no selected file covers (`coverage_gap`).
    let mut gap_note: Option<String> = None;
    let accepted = |code: &str| p.accept.iter().any(|a| a == code);
    let mut conflict = |code: &str, blocking: bool, reason: String| {
        conflicts.push(SelectionConflict {
            code: code.into(),
            blocking,
            accepted: blocking && accepted(code),
            reason,
        });
    };
    if p.product.pixel_deg.is_some() {
        // The newest publication per 1° cell; undated versions rank last.
        let mut by_cell: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for (i, c) in candidates.iter().enumerate() {
            let key = c.cell.clone().unwrap_or_else(|| c.source_id.clone());
            by_cell.entry(key).or_default().push(i);
        }
        for indices in by_cell.values_mut() {
            indices.sort_by(|&a, &b| {
                let (a, b) = (&candidates[a], &candidates[b]);
                b.publication_date
                    .is_some()
                    .cmp(&a.publication_date.is_some())
                    .then_with(|| b.publication_date.cmp(&a.publication_date))
                    .then_with(|| a.source_id.cmp(&b.source_id))
            });
            let newest = candidates[indices[0]].source_id.clone();
            candidates[indices[0]].selected = true;
            for &i in &indices[1..] {
                candidates[i].superseded_by = Some(newest.clone());
            }
        }
        let selected: Vec<&ElevationCandidate> = candidates.iter().filter(|c| c.selected).collect();
        let undated: Vec<&str> = selected
            .iter()
            .filter(|c| c.publication_date.is_none())
            .map(|c| c.source_id.as_str())
            .collect();
        if !undated.is_empty() {
            conflict(
                "metadata_missing",
                true,
                format!(
                    "no publicationDate for {}: the newest version of its cell cannot be told \
                     and the release is pinned without a date; accept to add it anyway",
                    undated.join(", ")
                ),
            );
        }
        let no_size: Vec<&str> = selected
            .iter()
            .filter(|c| c.size_bytes.is_none())
            .map(|c| c.source_id.as_str())
            .collect();
        if !no_size.is_empty() {
            conflict(
                "size_unknown",
                false,
                format!(
                    "no sizeInBytes for {}: the download is unknown until list_tiles measures it",
                    no_size.join(", ")
                ),
            );
        }
        let outside: Vec<&str> = selected
            .iter()
            .filter(|c| !in_conus(&c.bounds))
            .map(|c| c.source_id.as_str())
            .collect();
        if !outside.is_empty() {
            conflict(
                "vertical_reference_outside_conus",
                true,
                format!(
                    "{} lie outside the conterminous United States, where the vertical datum \
                     is not NAVD88; accept to record it as unknown",
                    outside.join(", ")
                ),
            );
        }
        if !selected.is_empty() {
            let boxes: Vec<GeographicBounds> = selected.iter().map(|c| c.bounds).collect();
            let gap = uncovered_cells(&p.area.bounds, &boxes);
            if !gap.is_empty() {
                conflict(
                    "coverage_gap",
                    false,
                    format!(
                        "{}; an add is partial and its source record names them",
                        uncovered_text(&gap)
                    ),
                );
                gap_note = Some(uncovered_text(&gap));
            }
        }
    } else if p.dataset_id == carto_catalog::SEAMLESS_1M {
        let result = s1m::search(p, &mut candidates, fetch)?;
        if let Some(reason) = result.blocker {
            conflict("s1m_unavailable", true, reason);
        }
        seamless_files = Some(result.files);
        project_note = Some(result.note);
    } else {
        surveys = project::choices(p, &mut candidates, fetch)?;
        let choices: Vec<_> = surveys
            .iter()
            .filter(|s| {
                Some(&s.project_id) == p.project_id.as_ref()
                    && p.utm_zone.is_none_or(|zone| zone == s.utm_zone)
            })
            .collect();
        match choices.as_slice() {
            [chosen] if chosen.blocker.is_none() => {
                for c in &mut candidates {
                    c.selected = c.survey.as_ref().is_some_and(|s| {
                        s.footprint.project_id == chosen.project_id
                            && s.footprint.utm_zone == chosen.utm_zone
                    });
                }
                project_note = Some(format!(
                    "{} ({}, 1 m). Reported period {} to {} (exact capture day unknown). NAVD88 metres. {} Add checks actual coverage and stops if no usable cells remain.",
                    chosen.project_id,
                    chosen.horizontal_crs,
                    chosen.acquired_from,
                    chosen.acquired_through,
                    chosen.overlap_priority
                ));
            }
            [chosen] => conflict("project_unavailable", true, chosen.blocker.clone().unwrap()),
            _ => {
                let names = surveys
                    .iter()
                    .map(|s| format!("{} ({})", s.project_id, s.horizontal_crs))
                    .collect::<Vec<_>>()
                    .join(", ");
                conflict(
                    "mixed_projects",
                    true,
                    format!(
                        "Choose a listed project ID and UTM zone explicitly. Surveys: {names}. Footprints do not guarantee usable cells. For coarser coverage search usgs.3dep-13as separately."
                    ),
                );
            }
        }
    }
    let blocked = conflicts.iter().any(|c| c.blocking && !c.accepted);
    let selected: Vec<&ElevationCandidate> = candidates.iter().filter(|c| c.selected).collect();
    let selection = (p.product.addable && !blocked && !selected.is_empty()).then(|| {
        let mut assets: Vec<ResolvedAsset> = seamless_files.unwrap_or_else(|| {
            selected
                .iter()
                .map(|c| ResolvedAsset {
                    location: c.download_url.clone(),
                    bytes: c.size_bytes,
                    sha256: None,
                    etag: None,
                    last_modified: None,
                    bbox: Some(c.bounds),
                    pinned: None,
                    item: Some(AssetItem {
                        id: c.source_id.clone(),
                        title: Some(c.title.clone()),
                        published: c.publication_date.clone(),
                        updated: c.last_updated.clone(),
                        metadata_url: c.metadata_url.clone(),
                        survey: c.survey.clone(),
                        seamless: None,
                    }),
                    published_checksum: None,
                })
                .collect()
        });
        assets.sort_by(|a, b| a.location.cmp(&b.location));
        let older = candidates
            .iter()
            .filter(|c| c.superseded_by.is_some())
            .count();
        let date = if accepted("metadata_missing")
            && conflicts.iter().any(|c| c.code == "metadata_missing")
        {
            None
        } else {
            selected
                .iter()
                .filter_map(|c| c.publication_date.clone())
                .max()
        };
        let mut accepted_codes: Vec<String> = conflicts
            .iter()
            .filter(|c| c.accepted)
            .map(|c| c.code.clone())
            .collect();
        accepted_codes.dedup();
        TnmSelection {
            dataset_id: p.dataset_id.clone(),
            area: p.area.bounds,
            searched_on: today.into(),
            release: Release {
                id: tnm_release_id(&assets),
                date,
                pinned: true,
                verified_on: Some(today.into()),
                note: Some(project_note.unwrap_or_else(|| match &gap_note {
                    Some(gap) => format!("{}; {gap}", selection_note(older, today)),
                    None => selection_note(older, today),
                })),
            },
            assets,
            accepted: accepted_codes,
        }
    });
    let mut seamless_evidence = Vec::new();
    if p.dataset_id == carto_catalog::SEAMLESS_1M {
        use carto_catalog::{S1M_ALTERNATIVES, S1M_CRS, S1M_DATUM, S1M_RULE};
        seamless_evidence.push(format!(
            "{S1M_RULE} {S1M_CRS} metre edges [west, south, east, north], {S1M_DATUM}."
        ));
        if let Some(s) = &selection {
            for tile in s
                .assets
                .iter()
                .filter_map(|a| a.item.as_ref()?.seamless.as_ref())
            {
                seamless_evidence.extend(tile.evidence_lines());
            }
        } else {
            seamless_evidence.push(S1M_ALTERNATIVES.to_string());
        }
    }
    Ok(ElevationProductSearch {
        dataset_id: p.dataset_id.clone(),
        tnm_dataset: p.product.tnm_dataset.into(),
        area: p.area.clone(),
        request_url,
        pages,
        total,
        candidates,
        surveys,
        seamless_evidence,
        coarser_alternative: carto_catalog::is_usgs_window(&p.dataset_id)
            .then(|| carto_catalog::COARSER_3DEP.into()),
        excluded,
        conflicts,
        selection,
        stored: false,
    })
}

#[cfg(test)]
#[path = "tnm_tests.rs"]
pub(crate) mod tests;
