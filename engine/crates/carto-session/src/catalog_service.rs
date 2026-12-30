//! Connect a Service (#349): describe a WFS 2.0.0 or OGC API Features
//! endpoint the user names by URL, and keep its descriptors in the
//! session's catalog.
//!
//! [`describe_service`] reads the network and holds no lock: the app calls
//! it off the engine lock, then [`Session::catalog_add_service`], which is
//! short. [`Session::catalog_describe_service`] does both inline (the CLI,
//! the capability row). The descriptors live in the session only, never in
//! the document or the bundle, and do not survive a relaunch.
//!
//! The subset read, and nothing else:
//!
//! - OGC API Features: the landing page, `/conformance` (it must list
//!   `ogcapi-features-1/1.0/conf/core` and `…/conf/geojson`),
//!   `/collections`, then per collection `/queryables` when the service has
//!   them (columns) and one `items?limit=1` sample (`numberMatched`, ids,
//!   geometry; columns when there are no queryables).
//! - WFS 2.0.0 only: `GetCapabilities` with `AcceptVersions=2.0.0`
//!   (another version is refused), then per feature type
//!   `DescribeFeatureType` (columns and the GML geometry property) and
//!   `GetFeature resultType=hits` (`numberMatched`); a GeoJSON-output
//!   service also gets a one-feature sample to see whether it sends ids.
//!   A paid or unresolved Fees declaration stops at GetCapabilities.
//!
//! Every body is capped (capabilities and service JSON 4 MiB,
//! DescribeFeatureType and samples 1 MiB). XML is parsed by roxmltree,
//! which refuses a DTD, so no entity is expanded or external resource
//! read. An `ows:ExceptionReport` or an OGC JSON `{code, description}`
//! body is detected in every response, HTTP 200 included, before anything
//! is read from it as data. A URL with user information or a query string
//! is refused ("put keys in a connection profile"), except that the
//! standard `SERVICE`, `REQUEST`, `VERSION`, `ACCEPTVERSIONS` and `f` keys
//! of a pasted GetCapabilities or landing URL are dropped; only https is
//! read, or plain http to this Mac. A service that asks for sign-in is
//! refused: user-entered services carry no credential in this build.

pub(crate) mod arcgis;
pub use arcgis::inspect as inspect_arcgis;
pub(crate) mod intake;
pub use intake::inspect_service;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use carto_catalog::{
    CRS84, Catalog, Column, Coverage, CredentialNeed, DatasetDescriptor, EPSG_4326_URN, FeatureKey,
    GML_32, GeographicBounds, Geometry, Licence, LicenceStatus, NetworkDisclosure, Release,
    ResolvedAsset, ServiceAxisOrder, ServiceDescription, ServiceEndpoint, ServiceKind,
    ServiceProvider, UnsupportedCollection, service_product_id,
};
use carto_data::http::{HttpError, HttpRequest, HttpResponse};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::acquisition::{AcquisitionLimits, utc_today};
use crate::{Session, SessionError, ValidationProblem};

/// Most bytes of a capabilities document or service JSON read.
pub(crate) const CAPABILITIES_LIMIT: usize = 4 * 1024 * 1024;
/// Most bytes of a DescribeFeatureType, a hits answer or a sample read.
pub(crate) const SCHEMA_LIMIT: usize = 1024 * 1024;
/// Most collections described per service (each costs up to three
/// requests); the rest are listed as unsupported, with the remedy: name the
/// collection in the URL (`?typeNames=` for a WFS, `/collections/{id}` for
/// OGC API).
pub(crate) const MAX_COLLECTIONS: usize = 20;
/// The largest page this build asks for; a service's lower `CountDefault`
/// (WFS) wins.
pub(crate) const PAGE_SIZE: u32 = 1000;
/// The property a service feature's id is written to, and the feature
/// key's column.
pub(crate) const FEATURE_ID: &str = "feature_id";
/// The data type of a column read from a sample feature, not a schema.
pub(crate) const SAMPLE_TYPE: &str = carto_catalog::SERVICE_SAMPLE_TYPE;
/// What describing refuses a service that asks for sign-in with.
const SIGN_IN: &str = "this service needs sign-in; not supported for user-entered services in \
                       this build";

const OGC_CORE: &str = "ogcapi-features-1/1.0/conf/core";
const OGC_GEOJSON: &str = "ogcapi-features-1/1.0/conf/geojson";
const WFS_2_NS: &str = "http://www.opengis.net/wfs/2.0";
const XSD_NS: &str = "http://www.w3.org/2001/XMLSchema";
const JSON_FORMATS: &[&str] = &[
    "application/json",
    "application/geo+json",
    "application/json; subtype=geojson",
];

/// Licence evidence the user enters for a service dataset: what the
/// service's terms say, typed by the person who read them. Not a checkbox:
/// a name and an attribution are required.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ServiceLicence {
    pub name: String,
    pub attribution: String,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    /// The terms permit storing copies of a WMS/WMTS layer's images in the
    /// package (#348); default false. Recorded as the licence restriction
    /// [`carto_catalog::STORAGE_PERMITTED_BY_USER`].
    #[serde(default)]
    pub permits_storage: bool,
    #[serde(default)]
    pub publication: Option<carto_catalog::PublicationReview>,
}

pub(crate) fn invalid(path: &str, code: &str, message: impl Into<String>) -> SessionError {
    SessionError::Validation(vec![ValidationProblem {
        path: path.into(),
        code: code.into(),
        message: message.into(),
    }])
}

/// `url` without its query and fragment: what a record and a message
/// name, so a query (a key someone pasted) never reaches either.
pub(crate) fn without_query(url: &str) -> String {
    let public = url.split(['?', '#']).next().unwrap_or(url);
    if private_path(public) || url::Url::parse(public).is_ok_and(|parsed| private_location(&parsed))
    {
        return "[private location]".into();
    }
    public.to_owned()
}

/// FIRMS puts the MAP_KEY in an unlabeled path component, including
/// when a user pastes the Area API address instead of choosing Connect.
/// Inspect the original text before URL normalization or tokenization.
pub(crate) fn contains_firms_key(text: &str) -> bool {
    if !text.contains(['/', '%', ':', '=']) {
        return false;
    }
    let decoded = percent_encoding::percent_decode_str(text).decode_utf8_lossy();
    // A URL can be escaped a second time when pasted from another query.
    let decoded = percent_encoding::percent_decode_str(&decoded).decode_utf8_lossy();
    let lower = decoded.to_ascii_lowercase();
    ["map_key", "map-key"].into_iter().any(|label| {
        lower
            .split(label)
            .skip(1)
            .any(|tail| tail.trim_start().starts_with(['=', ':']))
    }) || ["api/area/", "api/country/"].into_iter().any(|prefix| {
        lower.split(prefix).skip(1).any(|suffix| {
            let mut fields = suffix.split('/');
            matches!(
                fields.next(),
                Some("csv" | "json" | "geojson" | "kml" | "shp")
            ) && fields.next().is_some_and(|key| !key.trim().is_empty())
        })
    })
}

/// IDs and layer names can reappear in diagnostics, job labels and receipts.
pub(crate) fn check_firms_input(path: &str, text: &str) -> Result<(), SessionError> {
    if contains_firms_key(text) {
        return Err(invalid(
            path,
            "format",
            "Enter the FIRMS MAP_KEY only in Catalog Connections.",
        ));
    }
    Ok(())
}

/// Decode the entire path before splitting. Treat nested percent escapes
/// and malformed UTF-8 as ambiguous instead of recording a possible secret.
fn private_path(raw: &str) -> bool {
    let Ok(decoded) = percent_encoding::percent_decode_str(raw).decode_utf8() else {
        return true;
    };
    if contains_firms_key(raw)
        || decoded
            .as_bytes()
            .windows(3)
            .any(|s| s[0] == b'%' && s[1].is_ascii_hexdigit() && s[2].is_ascii_hexdigit())
    {
        return true;
    }
    decoded
        .split(|ch: char| !(ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_')))
        .any(|part| {
            matches!(
                part.to_ascii_lowercase().as_str(),
                "key"
                    | "apikey"
                    | "api_key"
                    | "api-key"
                    | "access_token"
                    | "access-token"
                    | "token"
                    | "signature"
                    | "x-amz-signature"
                    | "x-goog-signature"
                    | "sig"
                    | "bearer"
                    | "password"
                    | "authorization"
                    | "client_secret"
                    | "access_key"
                    | "secret"
                    | "secret_key"
                    | "auth_key"
            )
        })
}

fn private_location(parsed: &url::Url) -> bool {
    !parsed.username().is_empty() || parsed.password().is_some() || private_path(parsed.path())
}

fn private_text(text: &str) -> bool {
    contains_firms_key(text)
        || text.split_whitespace().any(|part| {
            let word = part.trim_matches(['(', ')', '<', '>', '"']);
            (word.contains("://") && (word.contains(['?', '#']) || without_query(word) != word))
                || ((word.contains(['=', ':', '/', '%']) || word.eq_ignore_ascii_case("bearer"))
                    && private_path(word))
        })
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

// ---------------------------------------------------------------------------
// URLs

/// Whether `host` is this Mac.
pub(crate) fn loopback(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "localhost" | "[::1]" | "::1")
}

/// `url` as a canonical service URL: scheme, lower-case authority and path
/// without a trailing `/`, no query, fragment or user information. Refused
/// at `/url` with code `format` otherwise.
pub fn canonical_service_url(url: &str) -> Result<String, SessionError> {
    service_target(url).map(|(base, _)| base)
}

/// The canonical service URL of `url` and the one collection it names, if
/// any: a WFS URL's `typeNames` (or `typeName`) or an OGC API
/// `…/collections/{id}` (`/items`) path. Describing a named collection
/// reads only it, however many the service lists.
pub(crate) fn service_target(url: &str) -> Result<(String, Option<String>), SessionError> {
    let (base, query_collection) = canonical_and_query(url)?;
    if let Some(name) = query_collection {
        return Ok((base, Some(name)));
    }
    // `…/collections/{id}` or `…/collections/{id}/items`.
    let trimmed = base.strip_suffix("/items").unwrap_or(&base);
    if let Some((root, id)) = trimmed.rsplit_once("/collections/")
        && !id.is_empty()
        && !id.contains('/')
    {
        let id = url::form_urlencoded::parse(format!("x={id}").as_bytes())
            .next()
            .map(|(_, v)| v.into_owned())
            .unwrap_or_else(|| id.to_string());
        return Ok((root.to_string(), Some(id)));
    }
    Ok((base, None))
}

fn canonical_and_query(url: &str) -> Result<(String, Option<String>), SessionError> {
    let refuse = |message: String| invalid("/url", "format", message);
    let parsed = url::Url::parse(url.trim()).map_err(|e| refuse(format!("not a URL: {e}")))?;
    if private_location(&parsed) || private_path(url.split(['?', '#']).next().unwrap_or(url)) {
        return Err(refuse(
            "a service URL must not carry user information or a key path. Put keys in a connection profile"
                .into(),
        ));
    }
    if parsed.fragment().is_some() {
        return Err(refuse("a service URL must not carry a fragment".into()));
    }
    let mut collection = None;
    if let Some(query) = parsed.query() {
        // A pasted GetCapabilities or landing URL: its standard keys are
        // dropped, `typeNames` names the one feature type to describe;
        // anything else (an API key, a token) is refused.
        let standard = ["service", "request", "version", "acceptversions", "f"];
        let mut other = false;
        for (k, v) in url::form_urlencoded::parse(query.as_bytes()) {
            let key = k.to_ascii_lowercase();
            if key == "typenames" || key == "typename" {
                let names: Vec<&str> = v.split(',').filter(|n| !n.trim().is_empty()).collect();
                if names.len() != 1 {
                    return Err(refuse("name one feature type in typeNames".into()));
                }
                collection = Some(names[0].trim().to_string());
                if private_text(&v) {
                    return Err(refuse(
                        "Use a public collection name without credentials.".into(),
                    ));
                }
            } else if !standard.contains(&key.as_str()) {
                other = true;
            }
        }
        if other {
            return Err(refuse(
                "a service URL must not carry a query string; put keys in a connection \
                 profile and give the service's base URL (https://example.org/geoserver/wfs)"
                    .into(),
            ));
        }
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| refuse("the URL has no host".into()))?
        .to_ascii_lowercase();
    match parsed.scheme() {
        "https" => {}
        "http" if loopback(&host) => {}
        "http" => {
            return Err(refuse(
                "only https services are read (plain http only on this Mac)".into(),
            ));
        }
        other => return Err(refuse(format!("{other} is not http(s)"))),
    }
    let authority = match parsed.port() {
        Some(port) => format!("{host}:{port}"),
        None => host,
    };
    Ok((
        format!(
            "{}://{authority}{}",
            parsed.scheme(),
            parsed.path().trim_end_matches('/')
        ),
        collection,
    ))
}

/// The authority (`host[:port]`) of a canonical URL.
pub(crate) fn authority_of(url: &str) -> String {
    url.split_once("://")
        .map(|(_, rest)| rest.split('/').next().unwrap_or(rest))
        .unwrap_or(url)
        .to_string()
}

/// `value` percent-encoded for a query (`application%2Fjson`).
pub(crate) fn query_value(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes()).collect()
}

/// `segment` percent-encoded for a URL path.
pub(crate) fn path_segment(segment: &str) -> String {
    segment
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// `url` with `key=value` appended to its query.
pub(crate) fn with_param(url: &str, key: &str, value: &str) -> String {
    let sep = if url.contains('?') { '&' } else { '?' };
    format!("{url}{sep}{key}={value}")
}

/// The URL an OGC API service's document at `path` is read from: the base
/// itself for the landing page (`/` when the base has no path).
pub(crate) fn ogc_url(base: &str, path: &str) -> String {
    if path.is_empty() {
        let has_path = base
            .split_once("://")
            .is_some_and(|(_, rest)| rest.contains('/'));
        if has_path {
            base.to_string()
        } else {
            format!("{base}/")
        }
    } else {
        format!("{base}{path}")
    }
}

/// `/collections/{id}`.
pub(crate) fn ogc_collection_path(id: &str) -> String {
    format!("/collections/{}", path_segment(id))
}

/// A WFS 2.0.0 request of `request` with `params` (already encoded).
pub(crate) fn wfs_url(base: &str, request: &str, params: &[(&str, String)]) -> String {
    let mut url = format!("{base}?SERVICE=WFS&VERSION=2.0.0&REQUEST={request}");
    for (k, v) in params {
        url.push_str(&format!("&{k}={v}"));
    }
    url
}

/// GetCapabilities: the only request without `VERSION`.
pub(crate) fn wfs_capabilities_url(base: &str) -> String {
    format!("{base}?SERVICE=WFS&REQUEST=GetCapabilities&AcceptVersions=2.0.0")
}

// ---------------------------------------------------------------------------
// Responses

/// Why a service document could not be read.
#[derive(Debug)]
pub(crate) enum ServiceFault {
    /// An `ows:ExceptionReport` or OGC JSON exception, whatever the status.
    Exception {
        status: u16,
        location: String,
        code: String,
        text: String,
    },
    /// 401 or 403.
    SignIn,
    /// Another non-2xx status without an exception body.
    Status { status: u16, location: String },
    /// Not the document asked for.
    Malformed { location: String, what: String },
    /// The service is not one this build reads.
    Unsupported(String),
    /// A transport failure, timeout, cancel or throttle, already mapped.
    Session(SessionError),
}

impl From<SessionError> for ServiceFault {
    fn from(error: SessionError) -> Self {
        ServiceFault::Session(error)
    }
}

impl ServiceFault {
    /// The fault as describing reports it: a problem at `/url`.
    pub(crate) fn into_describe_error(self) -> SessionError {
        match self {
            ServiceFault::Exception { code, text, .. } => {
                invalid("/url", "service_exception", format!("{code}: {text}"))
            }
            ServiceFault::SignIn => invalid("/url", "auth_required", SIGN_IN),
            ServiceFault::Status { status, location } => {
                SessionError::Other(format!("could not read {location}: HTTP {status}"))
            }
            ServiceFault::Malformed { location, what } => invalid(
                "/url",
                "unsupported",
                format!(
                    "{location} is not a WFS 2.0.0, OGC API Features or STAC service: {what}; for \
                     a WMS or WMTS paste its GetCapabilities URL"
                ),
            ),
            ServiceFault::Unsupported(message) => invalid("/url", "unsupported", message),
            ServiceFault::Session(error) => error,
        }
    }
}

/// The exception a body reports, `(code, text)`: an `ows:ExceptionReport`
/// (or WFS 1.x `ServiceExceptionReport`) root, or an OGC JSON
/// `{code, description}`. Read before any body is used as data.
pub(crate) fn service_exception(bytes: &[u8]) -> Option<(String, String)> {
    let (code, text) = parse_service_exception(bytes)?;
    // Providers sometimes echo the whole request in exception details.
    // Those details reach both diagnostics and kept partial snapshots.
    let public = |value: &str| {
        value.len() <= 1024
            && !private_text(value)
            && intake::public_path(value)
            && !value.contains(['?', '@', '='])
            && !value.contains("://")
    };
    if !public(&code) || !public(&text) {
        return Some((
            "ServiceException".into(),
            "The provider refused this request.".into(),
        ));
    }
    Some((code, text))
}

fn parse_service_exception(bytes: &[u8]) -> Option<(String, String)> {
    let start = bytes.iter().position(|b| !b.is_ascii_whitespace())?;
    let body = &bytes[start..];
    match body.first()? {
        b'<' => {
            let text = std::str::from_utf8(body).ok()?;
            let doc = parse_xml(text).ok()?;
            let root = doc.root_element();
            let name = root.tag_name().name();
            if name != "ExceptionReport" && name != "ServiceExceptionReport" {
                return None;
            }
            let exception = root.descendants().find(|n| {
                n.is_element() && matches!(n.tag_name().name(), "Exception" | "ServiceException")
            });
            let code = exception
                .and_then(|e| e.attribute("exceptionCode").or(e.attribute("code")))
                .unwrap_or("NoApplicableCode")
                .to_string();
            let text: Vec<String> = match exception {
                Some(e) if e.tag_name().name() == "ServiceException" => {
                    vec![e.text().unwrap_or_default().trim().to_string()]
                }
                Some(e) => e
                    .children()
                    .filter(|n| n.is_element() && n.tag_name().name() == "ExceptionText")
                    .map(|n| n.text().unwrap_or_default().trim().to_string())
                    .collect(),
                None => Vec::new(),
            };
            let text = text.join(" ");
            Some((
                code,
                if text.is_empty() {
                    "no text".into()
                } else {
                    text
                },
            ))
        }
        b'{' => {
            let value: serde_json::Value = serde_json::from_slice(body).ok()?;
            let object = value.as_object()?;
            if ["features", "collections", "conformsTo", "type"]
                .iter()
                .any(|k| object.contains_key(*k))
            {
                return None;
            }
            let code = object.get("code")?.as_str()?;
            let text = object.get("description")?.as_str()?;
            Some((code.to_string(), text.to_string()))
        }
        _ => None,
    }
}

/// Parse XML with roxmltree's defaults: a DTD is refused, so no entity is
/// expanded and nothing external is read.
pub(crate) fn parse_xml(text: &str) -> Result<roxmltree::Document<'_>, roxmltree::Error> {
    roxmltree::Document::parse_with_options(
        text,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            ..roxmltree::ParsingOptions::default()
        },
    )
}

/// The checks every service response gets: an exception body (any status),
/// sign-in, then a 2xx status.
pub(crate) fn check_response(url: &str, response: &HttpResponse) -> Result<(), ServiceFault> {
    let location = without_query(url);
    if let Some((code, text)) = service_exception(&response.bytes) {
        return Err(ServiceFault::Exception {
            status: response.status,
            location,
            code,
            text,
        });
    }
    if matches!(response.status, 401 | 403) {
        return Err(ServiceFault::SignIn);
    }
    if !(200..300).contains(&response.status) {
        return Err(ServiceFault::Status {
            status: response.status,
            location,
        });
    }
    Ok(())
}

/// One GET a describe or a job makes: `(url, body limit)` to the response.
pub(crate) type Fetch<'a> = dyn FnMut(&str, usize) -> Result<HttpResponse, SessionError> + 'a;

/// A JSON object read from `url`; a server that answers HTML (it chose by
/// the browser's Accept) is asked again once with `f=json`.
pub(crate) fn fetch_json(
    fetch: &mut Fetch<'_>,
    url: &str,
    limit: usize,
) -> Result<
    (
        serde_json::Map<String, serde_json::Value>,
        HttpResponse,
        String,
    ),
    ServiceFault,
> {
    let mut at = url.to_string();
    for attempt in 0..2 {
        let response = fetch(&at, limit)?;
        check_response(&at, &response)?;
        match serde_json::from_slice::<serde_json::Value>(&response.bytes) {
            Ok(serde_json::Value::Object(object)) => return Ok((object, response, at)),
            _ if attempt == 0 => at = with_param(url, "f", "json"),
            Ok(_) => break,
            Err(e) => {
                return Err(ServiceFault::Malformed {
                    location: without_query(url),
                    what: format!("not JSON ({e})"),
                });
            }
        }
    }
    Err(ServiceFault::Malformed {
        location: without_query(url),
        what: "not a JSON object".into(),
    })
}

/// A capabilities or landing document as a [`ResolvedAsset`]: its location
/// without a query, size, local SHA-256 and validators.
pub(crate) fn document_asset(url: &str, response: &HttpResponse) -> ResolvedAsset {
    ResolvedAsset {
        location: without_query(url),
        bytes: Some(response.bytes.len() as u64),
        sha256: Some(sha256_hex(&response.bytes)),
        etag: response.header("etag").map(str::to_owned),
        last_modified: response.header("last-modified").map(str::to_owned),
        bbox: None,
        pinned: None,
        published_checksum: None,
        item: None,
    }
}

// ---------------------------------------------------------------------------
// OGC API Features

/// One collection of `/collections`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct OgcCollection {
    pub id: String,
    pub title: Option<String>,
    pub description: Option<String>,
    pub keywords: Vec<String>,
    pub bbox: Option<GeographicBounds>,
    pub item_type: Option<String>,
    pub licence: Option<String>,
}

/// The `rel=license` links of `links`, as text.
pub(crate) fn licence_links(links: Option<&serde_json::Value>) -> Option<String> {
    let mut found: Vec<String> = links?
        .as_array()?
        .iter()
        .filter(|l| l["rel"].as_str() == Some("license"))
        .filter_map(|l| {
            let href = intake::licence_href(l["href"].as_str()?)?;
            Some(match l["title"].as_str() {
                Some(title) => format!("licence link: {title} ({href})"),
                None => format!("licence link: {href}"),
            })
        })
        .collect();
    found.sort();
    found.dedup();
    (!found.is_empty()).then(|| found.join("; "))
}

/// Keep both disclosures when a collection adds terms to the landing page.
pub(crate) fn ogc_terms(service: Option<&str>, collection: Option<&str>) -> Option<String> {
    match (service, collection) {
        (Some(a), Some(b)) if a != b => Some(format!("Service {a}\nCollection {b}")),
        _ => collection.or(service).map(str::to_owned),
    }
}

/// A `[w, s, e, n]` array (CRS84) as bounds.
fn bounds_of(value: &serde_json::Value) -> Option<GeographicBounds> {
    let b: Vec<f64> = value
        .as_array()?
        .iter()
        .filter_map(|v| v.as_f64())
        .collect();
    let bounds = match b.as_slice() {
        [w, s, e, n] | [w, s, _, e, n, _] => GeographicBounds {
            west: *w,
            south: *s,
            east: *e,
            north: *n,
        },
        _ => return None,
    };
    bounds.is_valid().then_some(bounds)
}

/// The conformance classes of a `/conformance` document.
pub(crate) fn ogc_conformance(object: &serde_json::Map<String, serde_json::Value>) -> Vec<String> {
    object
        .get("conformsTo")
        .and_then(|c| c.as_array())
        .map(|c| {
            c.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// `Ok` when `classes` list Features Core and GeoJSON; otherwise the
/// refusal naming the classes listed.
pub(crate) fn ogc_conformance_check(classes: &[String]) -> Result<(), String> {
    let has = |suffix: &str| {
        classes
            .iter()
            .any(|c| c.trim_end_matches('/').ends_with(suffix))
    };
    if has(OGC_CORE) && has(OGC_GEOJSON) {
        return Ok(());
    }
    let listed = if classes.is_empty() {
        "none".to_string()
    } else {
        classes.join(", ")
    };
    Err(format!(
        "the service does not conform to OGC API Features Core with GeoJSON (it lists: {listed})"
    ))
}

/// The collections of a `/collections` document.
pub(crate) fn ogc_collections(
    object: &serde_json::Map<String, serde_json::Value>,
) -> Vec<OgcCollection> {
    let Some(list) = object.get("collections").and_then(|c| c.as_array()) else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|c| {
            let id = c["id"].as_str()?.to_string();
            let text = |k: &str| {
                c[k].as_str()
                    .map(str::to_owned)
                    .filter(|s| !s.trim().is_empty())
            };
            Some(OgcCollection {
                id,
                title: text("title"),
                description: text("description"),
                keywords: c["keywords"]
                    .as_array()
                    .map(|k| {
                        k.iter()
                            .filter_map(|v| v.as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default(),
                bbox: bounds_of(&c["extent"]["spatial"]["bbox"][0]),
                item_type: text("itemType"),
                licence: licence_links(c.get("links")),
            })
        })
        .collect()
}

/// The columns of a queryables document (geometry excluded); `None` when it
/// has no properties.
pub(crate) fn ogc_queryables(
    object: &serde_json::Map<String, serde_json::Value>,
) -> Option<Vec<Column>> {
    let properties = object.get("properties")?.as_object()?;
    let columns: Vec<Column> = properties
        .iter()
        .filter(|(_, p)| {
            p["x-ogc-role"].as_str() != Some("primary-geometry")
                && !p["format"]
                    .as_str()
                    .is_some_and(|f| f.starts_with("geometry"))
                && p.get("$ref")
                    .and_then(|r| r.as_str())
                    .is_none_or(|r| !r.contains("geojson"))
        })
        .map(|(name, p)| Column {
            name: name.clone(),
            data_type: p["type"].as_str().unwrap_or("unknown").to_string(),
            doc: p["title"]
                .as_str()
                .filter(|t| *t != name)
                .map(str::to_owned),
        })
        .collect();
    Some(columns)
}

/// What one sample of `items` (or a WFS GeoJSON page) shows.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Sample {
    pub number_matched: Option<u64>,
    pub has_id: bool,
    pub geometry: Option<Geometry>,
    pub columns: Vec<Column>,
}

/// A GeoJSON geometry type as a descriptor geometry.
fn geometry_of(kind: &str) -> Geometry {
    match kind {
        "Point" | "MultiPoint" => Geometry::Points,
        "LineString" | "MultiLineString" => Geometry::Lines,
        "Polygon" | "MultiPolygon" => Geometry::Polygons,
        _ => Geometry::Mixed,
    }
}

/// A GeoJSON feature collection's sample facts.
pub(crate) fn geojson_sample(
    object: &serde_json::Map<String, serde_json::Value>,
) -> Option<Sample> {
    let features = object.get("features")?.as_array()?;
    let first = features.first();
    Some(Sample {
        number_matched: object.get("numberMatched").and_then(|n| n.as_u64()),
        has_id: first.is_some_and(|f| {
            matches!(
                f.get("id"),
                Some(serde_json::Value::String(_) | serde_json::Value::Number(_))
            )
        }),
        geometry: first
            .and_then(|f| f["geometry"]["type"].as_str())
            .map(geometry_of),
        columns: first
            .and_then(|f| f["properties"].as_object())
            .map(|p| {
                p.keys()
                    .map(|name| Column {
                        name: name.clone(),
                        data_type: SAMPLE_TYPE.into(),
                        doc: None,
                    })
                    .collect()
            })
            .unwrap_or_default(),
    })
}

// ---------------------------------------------------------------------------
// WFS

/// One FeatureType of a WFS capabilities document.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct WfsFeatureType {
    pub name: String,
    pub title: Option<String>,
    pub abstract_: Option<String>,
    pub keywords: Vec<String>,
    pub crs: Vec<String>,
    pub bbox: Option<GeographicBounds>,
}

/// What a WFS 2.0.0 capabilities document says.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct WfsCapabilities {
    pub title: Option<String>,
    pub licence_text: Option<String>,
    pub fee_notice: Option<&'static str>,
    pub output_formats: Vec<String>,
    pub paging: bool,
    pub count_default: Option<u32>,
    pub constraints: Vec<String>,
    pub feature_types: Vec<WfsFeatureType>,
}

/// WFS, WMS and WMTS publish Fees in the service metadata. An absent
/// declaration carries no fee requirement. Accept only complete no-charge
/// statements, so "free for the first 100" or a second conflicting Fees
/// element cannot authorize a paid request. Never echo a billing URL.
pub(crate) fn fee_notice(root: roxmltree::Node<'_, '_>) -> Option<&'static str> {
    let blocked = root
        .children()
        .filter(|n| {
            n.is_element() && matches!(n.tag_name().name(), "Service" | "ServiceIdentification")
        })
        .flat_map(|n| n.children())
        .filter(|n| n.is_element() && n.tag_name().name() == "Fees")
        .any(|fees| {
            if fees.children().any(|n| n.is_element())
                || fees.attributes().any(|a| a.name() == "href")
            {
                return true;
            }
            let mut text = String::new();
            for part in fees
                .children()
                .filter(|n| n.is_text())
                .filter_map(|n| n.text())
            {
                if text.len() + part.len() > 128 {
                    return true;
                }
                text.push_str(part);
            }
            let text = text
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .to_ascii_lowercase();
            if text.is_empty() {
                return false;
            }
            !matches!(
                text.strip_suffix('.').unwrap_or(&text),
                "none"
                    | "no"
                    | "n/a"
                    | "not applicable"
                    | "free"
                    | "gratis"
                    | "free of charge"
                    | "no cost"
                    | "no fee"
                    | "no fees"
                    | "no fees apply"
                    | "no charge"
                    | "no charges"
                    | "no charges apply"
                    | "0"
                    | "0.0"
                    | "0.00"
                    | "$0"
                    | "$0.00"
            )
        });
    blocked.then_some(
        "Fees apply or need verification. This build cannot authorize charges. Choose a service with no fees.",
    )
}

fn child<'a, 'i>(node: roxmltree::Node<'a, 'i>, name: &str) -> Option<roxmltree::Node<'a, 'i>> {
    node.children()
        .find(|n| n.is_element() && n.tag_name().name() == name)
}

fn text_of(node: Option<roxmltree::Node<'_, '_>>) -> Option<String> {
    node.and_then(|n| n.text())
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
}

/// A WFS capabilities document; a version other than 2.0.0 is refused.
pub(crate) fn wfs_capabilities(bytes: &[u8]) -> Result<WfsCapabilities, String> {
    let text =
        std::str::from_utf8(bytes).map_err(|_| "the capabilities are not UTF-8".to_string())?;
    let doc =
        parse_xml(text).map_err(|e| format!("the capabilities are not well-formed XML: {e}"))?;
    let root = doc.root_element();
    if root.tag_name().name() != "WFS_Capabilities" {
        return Err(format!(
            "the answer to GetCapabilities is a {}, not WFS_Capabilities",
            root.tag_name().name()
        ));
    }
    let version = root
        .attribute("version")
        .map(str::to_owned)
        .unwrap_or_else(|| {
            if root.tag_name().namespace() == Some(WFS_2_NS) {
                "2.0.0".into()
            } else {
                "1.x".into()
            }
        });
    if version != "2.0.0" {
        return Err(format!(
            "WFS {version} is not supported; this build reads WFS 2.0.0 only"
        ));
    }
    let identification = child(root, "ServiceIdentification");
    let title = text_of(identification.and_then(|i| child(i, "Title")));
    let terms: Vec<String> = ["AccessConstraints", "Fees"]
        .iter()
        .filter_map(|name| {
            let value = text_of(identification.and_then(|i| child(i, name)))?;
            let none =
                ["none", "no", "unknown", "n/a"].contains(&value.to_ascii_lowercase().as_str());
            (!none).then(|| format!("{name}: {value}"))
        })
        .collect();
    let operations = child(root, "OperationsMetadata");
    let mut output_formats = Vec::new();
    let mut paging = false;
    let mut count_default = None;
    let mut constraints = Vec::new();
    if let Some(operations) = operations {
        let get_feature = operations.children().find(|n| {
            n.is_element()
                && n.tag_name().name() == "Operation"
                && n.attribute("name") == Some("GetFeature")
        });
        let formats_in = |node: roxmltree::Node<'_, '_>| -> Vec<String> {
            node.children()
                .filter(|n| {
                    n.is_element()
                        && n.tag_name().name() == "Parameter"
                        && n.attribute("name")
                            .is_some_and(|a| a.eq_ignore_ascii_case("outputFormat"))
                })
                .flat_map(|p| {
                    p.descendants()
                        .filter(|v| v.is_element() && v.tag_name().name() == "Value")
                })
                .filter_map(|v| text_of(Some(v)))
                .collect()
        };
        if let Some(op) = get_feature {
            output_formats = formats_in(op);
        }
        if output_formats.is_empty() {
            output_formats = formats_in(operations);
        }
        for constraint in operations
            .descendants()
            .filter(|n| n.is_element() && n.tag_name().name() == "Constraint")
        {
            let name = constraint.attribute("name").unwrap_or_default();
            let value = text_of(child(constraint, "DefaultValue"));
            match (name, value) {
                ("ImplementsResultPaging", Some(v)) => {
                    paging = v.eq_ignore_ascii_case("true");
                    constraints.push(format!("ImplementsResultPaging={v}"));
                }
                ("CountDefault", Some(v)) => {
                    count_default = v.parse::<u32>().ok().filter(|n| *n > 0);
                    constraints.push(format!("CountDefault={v}"));
                }
                _ => {}
            }
        }
    }
    let mut feature_types = Vec::new();
    if let Some(list) = child(root, "FeatureTypeList") {
        for ft in list
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "FeatureType")
        {
            let Some(name) = text_of(child(ft, "Name")) else {
                continue;
            };
            let mut crs: Vec<String> = Vec::new();
            for n in ft.children().filter(|n| {
                n.is_element()
                    && matches!(
                        n.tag_name().name(),
                        "DefaultCRS" | "OtherCRS" | "DefaultSRS" | "OtherSRS"
                    )
            }) {
                if let Some(t) = text_of(Some(n)) {
                    crs.push(t);
                }
            }
            let bbox = child(ft, "WGS84BoundingBox").and_then(|b| {
                let corner = |name: &str| -> Option<(f64, f64)> {
                    let t = text_of(child(b, name))?;
                    let mut it = t.split_whitespace().map(|v| v.parse::<f64>());
                    Some((it.next()?.ok()?, it.next()?.ok()?))
                };
                let ((w, s), (e, n)) = (corner("LowerCorner")?, corner("UpperCorner")?);
                let bounds = GeographicBounds {
                    west: w,
                    south: s,
                    east: e,
                    north: n,
                };
                bounds.is_valid().then_some(bounds)
            });
            feature_types.push(WfsFeatureType {
                name,
                title: text_of(child(ft, "Title")),
                abstract_: text_of(child(ft, "Abstract")),
                keywords: child(ft, "Keywords")
                    .map(|k| {
                        k.children()
                            .filter(|n| n.is_element() && n.tag_name().name() == "Keyword")
                            .filter_map(|n| text_of(Some(n)))
                            .collect()
                    })
                    .unwrap_or_default(),
                crs,
                bbox,
            });
        }
    }
    let fee_notice = fee_notice(root);
    Ok(WfsCapabilities {
        title,
        fee_notice,
        licence_text: fee_notice
            .map(str::to_owned)
            .or_else(|| (!terms.is_empty()).then(|| terms.join("; "))),
        output_formats,
        paging,
        count_default,
        constraints,
        feature_types,
    })
}

/// The output format a WFS job asks for: GeoJSON when advertised, else GML
/// 3.2; `None` when neither is.
pub(crate) fn wfs_output_format(formats: &[String]) -> Option<String> {
    let lower = |f: &String| f.trim().to_ascii_lowercase();
    formats
        .iter()
        .find(|f| JSON_FORMATS.contains(&lower(f).as_str()))
        .or_else(|| {
            formats.iter().find(|f| {
                let f = lower(f);
                f == GML_32 || f.contains("gml/3.2") || f == "gml32"
            })
        })
        .cloned()
}

/// Whether an output format is GeoJSON.
pub(crate) fn is_json_format(format: &str) -> bool {
    JSON_FORMATS.contains(&format.trim().to_ascii_lowercase().as_str())
}

/// The schema of one feature type, from DescribeFeatureType.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct WfsSchema {
    pub optional: std::collections::BTreeSet<String>,
    pub columns: Vec<Column>,
    pub geometry: Option<Geometry>,
}

/// A GML geometry property type as a descriptor geometry.
fn gml_geometry(local: &str) -> Option<Geometry> {
    let base = local.strip_suffix("PropertyType")?;
    Some(match base {
        "Point" | "MultiPoint" => Geometry::Points,
        "LineString" | "MultiLineString" | "Curve" | "MultiCurve" => Geometry::Lines,
        "Polygon" | "MultiPolygon" | "Surface" | "MultiSurface" => Geometry::Polygons,
        _ => Geometry::Mixed,
    })
}

/// The columns of `type_name` in a DescribeFeatureType answer: each
/// `xsd:element` of its complex type is a column with its type as written
/// (an XML Schema type as `xsd:<name>`), the GML geometry property sets the
/// geometry.
pub(crate) fn wfs_schema(bytes: &[u8], type_name: &str) -> Result<WfsSchema, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "the schema is not UTF-8".to_string())?;
    let doc = parse_xml(text).map_err(|e| format!("the schema is not well-formed XML: {e}"))?;
    let root = doc.root_element();
    if root.tag_name().name() != "schema" {
        return Err(format!(
            "the answer is a {}, not an XML schema",
            root.tag_name().name()
        ));
    }
    let local = type_name.rsplit(':').next().unwrap_or(type_name);
    let elements = || {
        root.children()
            .filter(|n| n.is_element() && n.tag_name().name() == "element")
    };
    let type_ref = elements()
        .find(|e| e.attribute("name") == Some(local))
        .and_then(|e| e.attribute("type"))
        .map(|t| t.rsplit(':').next().unwrap_or(t).to_string());
    let complex = root
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == "complexType")
        .find(|c| match &type_ref {
            Some(t) => c.attribute("name") == Some(t.as_str()),
            None => c.attribute("name") == Some(&format!("{local}Type")),
        })
        .or_else(|| {
            root.children()
                .find(|n| n.is_element() && n.tag_name().name() == "complexType")
        })
        .ok_or_else(|| format!("no complex type for {type_name}"))?;
    let mut columns = Vec::new();
    let mut optional = std::collections::BTreeSet::new();
    let mut geometry = None;
    for e in complex
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "element")
    {
        let Some(name) = e.attribute("name") else {
            continue;
        };
        let ty = e.attribute("type").unwrap_or("unknown");
        let (prefix, ty_local) = ty.split_once(':').map_or((None, ty), |(p, l)| (Some(p), l));
        let namespace = e.lookup_namespace_uri(prefix);
        if namespace.is_some_and(|ns| ns.starts_with("http://www.opengis.net/gml"))
            && let Some(g) = gml_geometry(ty_local)
        {
            if geometry.is_none() {
                geometry = Some(g);
            }
            continue;
        }
        if e.attribute("minOccurs") == Some("0") {
            optional.insert(name.to_owned());
        }
        let data_type = if namespace == Some(XSD_NS) {
            format!("xsd:{ty_local}")
        } else {
            ty.to_string()
        };
        columns.push(Column {
            name: name.to_string(),
            data_type,
            doc: None,
        });
    }
    Ok(WfsSchema {
        columns,
        geometry,
        optional,
    })
}

/// `numberMatched` of a WFS 2.0 FeatureCollection root (`unknown` is
/// `None`), and its members.
pub(crate) fn wfs_counts(bytes: &[u8]) -> Result<(Option<u64>, u64), String> {
    wfs_page_counts(bytes).map(|c| (c.matched, c.members))
}

/// What a WFS 2.0 GML FeatureCollection says about itself.
pub(crate) struct WfsPageCounts {
    /// `numberMatched`; `None` when absent or `unknown`.
    pub matched: Option<u64>,
    /// The `member`/`featureMember` elements.
    pub members: u64,
    /// The `next` attribute: the service says more follow.
    pub next: Option<String>,
}

/// [`WfsPageCounts`] of a GML FeatureCollection.
pub(crate) fn wfs_page_counts(bytes: &[u8]) -> Result<WfsPageCounts, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "the answer is not UTF-8".to_string())?;
    let doc = parse_xml(text).map_err(|e| format!("the answer is not well-formed XML: {e}"))?;
    let root = doc.root_element();
    if root.tag_name().name() != "FeatureCollection" {
        return Err(format!(
            "the answer is a {}, not a FeatureCollection",
            root.tag_name().name()
        ));
    }
    let count = |field: &str| match root.attribute(field).map(str::trim) {
        None => Ok(None),
        Some("unknown") if field == "numberMatched" => Ok(None),
        Some(n) => n
            .parse::<u64>()
            .map(Some)
            .map_err(|_| format!("incomplete: invalid {field}")),
    };
    let matched = count("numberMatched")?;
    let members = root
        .children()
        .filter(|n| n.is_element() && matches!(n.tag_name().name(), "member" | "featureMember"))
        .count() as u64;
    if count("numberReturned")?.is_some_and(|n| n != members) {
        return Err("incomplete: the feature count differs from numberReturned".into());
    }
    Ok(WfsPageCounts {
        matched,
        members,
        next: root
            .attribute("next")
            .filter(|n| !n.trim().is_empty())
            .map(str::to_owned),
    })
}

// ---------------------------------------------------------------------------
// Describe

/// What is common to every descriptor of one service.
struct ServiceFacts<'a> {
    kind: ServiceKind,
    url: &'a str,
    title: Option<&'a str>,
    retrieved_on: &'a str,
    capabilities: &'a ResolvedAsset,
    conformance: &'a [String],
}

/// One collection, ready to become a descriptor.
struct CollectionFacts {
    name: String,
    title: Option<String>,
    summary: Option<String>,
    keywords: Vec<String>,
    bbox: Option<GeographicBounds>,
    geometry: Geometry,
    columns: Vec<Column>,
    has_ids: bool,
    number_matched: Option<u64>,
    licence: Option<String>,
    output_format: String,
    srs_name: Option<String>,
    bbox_crs: String,
    bbox_axis_order: ServiceAxisOrder,
    paging: bool,
    page_size: u32,
}

/// The user's licence entry replaces the descriptor's note. Keep the
/// advertised terms bound to that review, including collection links that
/// were never part of the landing page. Retain the original edition ID for
/// services without advertised terms.
pub(crate) fn feature_release_id(capabilities_sha: &str, terms: Option<&str>) -> String {
    let digest = capabilities_sha.get(..16).unwrap_or_default();
    let mut id = format!("capabilities-{digest}");
    if let Some(terms) = terms {
        id.push('-');
        id.push_str(&sha256_hex(terms.as_bytes())[..16]);
    }
    id
}

fn descriptor(service: &ServiceFacts<'_>, c: CollectionFacts) -> DatasetDescriptor {
    let product = service_product_id(service.url, &c.name);
    let provider_id = service.kind.provider_id();
    let host = authority_of(service.url);
    let capabilities = service.capabilities;
    let release_note = format!(
        "a live service has no release: the capabilities read on {} (ETag {}, Last-Modified {})",
        service.retrieved_on,
        capabilities.etag.as_deref().unwrap_or("none"),
        capabilities.last_modified.as_deref().unwrap_or("none"),
    );
    let digest = capabilities.sha256.as_deref().unwrap_or_default();
    let (status, note) = match &c.licence {
        Some(text) => (LicenceStatus::Varies, Some(text.clone())),
        None => (
            LicenceStatus::Check,
            Some(
                "the service's terms of use were not reviewed; enter the licence you checked"
                    .into(),
            ),
        ),
    };
    let mut keywords = vec![
        service.kind.title().to_lowercase(),
        "service".into(),
        c.name.clone(),
    ];
    keywords.extend(c.keywords.iter().cloned());
    keywords.dedup();
    let estimate_basis = match c.number_matched {
        Some(n) => format!(
            "numberMatched: the service counted {n} features in the whole collection on {}; \
             the area's share is counted by the job",
            service.retrieved_on
        ),
        None => {
            "the service did not count the collection's features (numberMatched unknown)".into()
        }
    };
    DatasetDescriptor {
        natural_earth: None,
        boundary: None,
        id: format!("{provider_id}.{product}"),
        provider_id: provider_id.into(),
        provider_name: match service.title {
            Some(title) => format!("{title} ({host})"),
            None => host.clone(),
        },
        product,
        title: c.title.unwrap_or_else(|| c.name.clone()),
        summary: c
            .summary
            .unwrap_or_else(|| format!("{} {} of {}", service.kind.title(), c.name, service.url)),
        geometry: c.geometry,
        coverage: match c.bbox {
            Some(b) => Coverage::Bounds(b),
            None => {
                Coverage::Described("the service does not state the collection's extent".into())
            }
        },
        release: Release {
            id: feature_release_id(digest, c.licence.as_deref()),
            date: Some(service.retrieved_on.into()),
            pinned: false,
            verified_on: Some(service.retrieved_on.into()),
            note: Some(release_note),
        },
        licence: Licence {
            publication: None,
            status,
            name: None,
            url: None,
            attribution: None,
            checked_on: None,
            restrictions: Vec::new(),
            note,
        },
        attribution_required: false,
        columns: c.columns,
        sample_rows: Vec::new(),
        elevation: None,
        detail: None,
        source_location: service.url.into(),
        network: NetworkDisclosure {
            destination_host: host,
            sends: "HTTPS GET requests with the area's bounding box".into(),
            can_reveal_area: true,
        },
        credential: CredentialNeed::None,
        feature_key: c.has_ids.then(|| FeatureKey {
            column: FEATURE_ID.into(),
            scope: format!("{} {}", service.url, c.name),
            stability: "as the service assigns it; not guaranteed across releases".into(),
        }),
        keywords,
        estimate_basis,
        pinned_assets: Vec::new(),
        feature_count: None,
        xyz: None,
        parts: None,
        part_index: Vec::new(),
        service: Some(ServiceEndpoint {
            arcgis: None,
            kind: service.kind,
            service_url: service.url.into(),
            version: match service.kind {
                ServiceKind::Arcgis => "REST".into(),
                ServiceKind::OgcFeatures => "1.0".into(),
                ServiceKind::Wfs => "2.0.0".into(),
                ServiceKind::Stac => unreachable!("a STAC descriptor is made by describe_stac"),
                // Imagery descriptors are built by catalog_imagery (#348).
                ServiceKind::Wms | ServiceKind::Wmts => String::new(),
            },
            collection: c.name,
            output_format: c.output_format,
            srs_name: c.srs_name,
            bbox_crs: c.bbox_crs,
            bbox_axis_order: c.bbox_axis_order,
            paging: c.paging,
            page_size: c.page_size,
            conformance: service.conformance.to_vec(),
            number_matched: c.number_matched,
            capabilities: capabilities.clone(),
            stac: None,
            ogc_imagery: None,
        }),
        unavailable: None,
    }
}

/// Describe the service at `url`: its kind, then one descriptor per
/// collection. Reads the network with `limits`' timeout and `cancel`; holds
/// no lock. Refusals are problems at `/url`: `format` (the URL),
/// `unsupported` (a WFS version, missing conformance, not a service),
/// `service_exception` and `auth_required`.
pub fn describe_service(
    url: &str,
    limits: &AcquisitionLimits,
    cancel: &AtomicBool,
) -> Result<ServiceDescription, SessionError> {
    if arcgis::looks_like_layer(url) {
        return arcgis::describe_url(url, limits, cancel);
    }
    let (canonical, only) = service_target(url)?;
    // A pasted WMS/WMTS GetCapabilities URL (#348) keeps its kind and
    // version, which the canonical URL drops.
    let imagery = crate::catalog_imagery::imagery_kind_hint(url)
        .map(|kind| (kind, crate::catalog_imagery::imagery_version_hint(url)));
    let timeout = limits.request_timeout;
    let mut fetch = |at: &str, limit: usize| -> Result<HttpResponse, SessionError> {
        let request = HttpRequest {
            url: at,
            range: None,
            if_match: None,
            bearer: None,
            limit,
            timeout,
        };
        carto_data::http::fetch_same_origin(&request, cancel).map_err(|e| match e {
            HttpError::Cancelled => SessionError::Cancelled,
            HttpError::TooLarge { limit } => invalid(
                "/url",
                "unsupported",
                format!(
                    "{}: the answer is larger than {limit} bytes, the most this build reads \
                     to describe a service",
                    without_query(at)
                ),
            ),
            other => SessionError::Other(format!("could not read {}: {other}", without_query(at))),
        })
    };
    match imagery {
        Some((kind, version)) => describe_imagery_with(
            &canonical,
            kind,
            version.as_deref(),
            &utc_today(),
            &mut fetch,
        ),
        None => describe_with(&canonical, only.as_deref(), &utc_today(), &mut fetch),
    }
}

/// [`describe_service`] of a WMS or WMTS (#348), with the requests made by
/// `fetch`: what tests run without a network.
pub(crate) fn describe_imagery_with(
    canonical: &str,
    kind: ServiceKind,
    version: Option<&str>,
    today: &str,
    fetch: &mut Fetch<'_>,
) -> Result<ServiceDescription, SessionError> {
    crate::catalog_imagery::describe_imagery(canonical, kind, version, None, today, fetch, None)
        .map_err(|fault| match fault {
            ServiceFault::Malformed { location, what } => invalid(
                "/url",
                "unsupported",
                format!("{location} is not a {} 1.x service: {what}", kind.title()),
            ),
            other => other.into_describe_error(),
        })
}

/// [`describe_service`] with the requests made by `fetch` and the date
/// given: what tests and the conformance subject run without a network.
pub(crate) fn describe_with(
    canonical: &str,
    only: Option<&str>,
    today: &str,
    fetch: &mut Fetch<'_>,
) -> Result<ServiceDescription, SessionError> {
    describe_indexed(canonical, only, today, fetch, None)
}

fn describe_indexed(
    canonical: &str,
    only: Option<&str>,
    today: &str,
    fetch: &mut Fetch<'_>,
    index: Option<&mut intake::Index>,
) -> Result<ServiceDescription, SessionError> {
    // OGC API Features answers its landing page with JSON links.
    let landing = match fetch_json(fetch, &ogc_url(canonical, ""), CAPABILITIES_LIMIT) {
        // A STAC API landing page or static catalog (#347).
        Ok((object, response, at)) if crate::stac::is_stac_landing(&object) => {
            let description = crate::stac::describe_stac_from(
                canonical,
                only,
                today,
                fetch,
                (object, &response, &at),
                index,
            )
            .map_err(ServiceFault::into_describe_error)?;
            if let Some(name) = only
                && description.datasets.is_empty()
                && description.unsupported.is_empty()
            {
                return Err(invalid(
                    "/url",
                    "missing_target",
                    format!("the catalog lists no collection {name}"),
                ));
            }
            return Ok(description);
        }
        Ok((object, response, at)) if object.get("links").is_some_and(|l| l.is_array()) => {
            Some((object, response, at))
        }
        Ok(_) => None,
        Err(ServiceFault::SignIn) => return Err(invalid("/url", "auth_required", SIGN_IN)),
        Err(ServiceFault::Session(SessionError::Cancelled)) => return Err(SessionError::Cancelled),
        Err(ServiceFault::Session(error)) if index.is_some() => return Err(error),
        Err(_) => None,
    };
    let result = match landing {
        Some((object, response, at)) => describe_ogc(
            canonical,
            only,
            today,
            fetch,
            (object, &response, &at),
            index,
        ),
        None => describe_wfs(canonical, only, today, fetch, index),
    };
    let description = result.map_err(ServiceFault::into_describe_error)?;
    if let Some(name) = only
        && description.datasets.is_empty()
        && description.unsupported.is_empty()
    {
        return Err(invalid(
            "/url",
            "missing_target",
            format!("the service lists no collection {name}"),
        ));
    }
    Ok(description)
}

fn describe_ogc(
    base: &str,
    only: Option<&str>,
    today: &str,
    fetch: &mut Fetch<'_>,
    (landing, landing_response, landing_url): (
        serde_json::Map<String, serde_json::Value>,
        &HttpResponse,
        &str,
    ),
    mut index: Option<&mut intake::Index>,
) -> Result<ServiceDescription, ServiceFault> {
    let capabilities = document_asset(landing_url, landing_response);
    let (conformance, _, _) =
        fetch_json(fetch, &ogc_url(base, "/conformance"), CAPABILITIES_LIMIT)?;
    let classes = ogc_conformance(&conformance);
    ogc_conformance_check(&classes).map_err(ServiceFault::Unsupported)?;
    let collections = match index.as_deref_mut() {
        Some(list) => intake::collections(base, fetch, list)?,
        None => ogc_collections(
            &fetch_json(fetch, &ogc_url(base, "/collections"), CAPABILITIES_LIMIT)?.0,
        ),
    };
    let title = landing
        .get("title")
        .and_then(|t| t.as_str())
        .map(str::to_owned)
        .filter(|t| !t.trim().is_empty());
    let service_licence = licence_links(landing.get("links"));
    let facts = ServiceFacts {
        kind: ServiceKind::OgcFeatures,
        url: base,
        title: title.as_deref(),
        retrieved_on: today,
        capabilities: &capabilities,
        conformance: &classes,
    };
    let mut datasets = Vec::new();
    let mut unsupported = Vec::new();
    let listed = collections
        .into_iter()
        .filter(|c| only.is_none_or(|name| c.id == name));
    for (i, c) in listed.enumerate() {
        if only.is_none()
            && let Some(list) = index.as_deref_mut()
        {
            if c.item_type.as_deref().is_some_and(|kind| kind != "feature") {
                unsupported.push(UnsupportedCollection {
                    name: c.id,
                    reason: "Not a feature collection.".into(),
                });
            } else {
                list.list(c.id, c.title);
            }
            continue;
        }
        if i >= MAX_COLLECTIONS {
            unsupported.push(UnsupportedCollection {
                name: c.id,
                reason: format!(
                    "not described: this build describes the first {MAX_COLLECTIONS} \
                     collections of a service; describe {base}/collections/<id> for this one"
                ),
            });
            continue;
        }
        if let Some(kind) = c.item_type.as_deref().filter(|k| *k != "feature") {
            unsupported.push(UnsupportedCollection {
                name: c.id,
                reason: format!("its items are {kind}, not features"),
            });
            continue;
        }
        let collection = ogc_collection_path(&c.id);
        let queryables = match fetch_json(
            fetch,
            &ogc_url(base, &format!("{collection}/queryables")),
            SCHEMA_LIMIT,
        ) {
            Ok((object, _, _)) => ogc_queryables(&object),
            Err(ServiceFault::Session(SessionError::Cancelled)) => {
                return Err(ServiceFault::Session(SessionError::Cancelled));
            }
            Err(_) => None,
        };
        let items = with_param(&ogc_url(base, &format!("{collection}/items")), "limit", "1");
        let sample = match fetch_json(fetch, &items, SCHEMA_LIMIT) {
            Ok((object, _, _)) => geojson_sample(&object),
            Err(ServiceFault::Session(error)) => return Err(ServiceFault::Session(error)),
            Err(ServiceFault::SignIn) => return Err(ServiceFault::SignIn),
            Err(fault) => {
                unsupported.push(UnsupportedCollection {
                    name: c.id,
                    reason: format!(
                        "its items could not be read: {}",
                        fault.into_describe_error()
                    ),
                });
                continue;
            }
        };
        let Some(sample) = sample else {
            unsupported.push(UnsupportedCollection {
                name: c.id,
                reason: "its items are not a GeoJSON feature collection".into(),
            });
            continue;
        };
        datasets.push(descriptor(
            &facts,
            CollectionFacts {
                name: c.id,
                title: c.title,
                summary: c.description,
                keywords: c.keywords,
                bbox: c.bbox,
                geometry: sample.geometry.unwrap_or(Geometry::Mixed),
                columns: queryables.unwrap_or(sample.columns),
                has_ids: sample.has_id,
                number_matched: sample.number_matched,
                licence: ogc_terms(service_licence.as_deref(), c.licence.as_deref()),
                output_format: "application/geo+json".into(),
                srs_name: None,
                bbox_crs: CRS84.into(),
                bbox_axis_order: ServiceAxisOrder::LonLat,
                paging: true,
                page_size: PAGE_SIZE,
            },
        ));
    }
    Ok(ServiceDescription {
        service_url: base.into(),
        kind: ServiceKind::OgcFeatures,
        version: "1.0".into(),
        title,
        retrieved_on: today.into(),
        licence_text: service_licence,
        output_formats: vec!["application/geo+json".into()],
        datasets,
        unsupported,
    })
}

/// Whether `crs` names CRS84.
pub(crate) fn is_crs84(crs: &str) -> bool {
    let c = crs.trim();
    c == CRS84
        || c.eq_ignore_ascii_case("urn:ogc:def:crs:OGC:1.3:CRS84")
        || c.eq_ignore_ascii_case("CRS:84")
}

fn describe_wfs(
    base: &str,
    only: Option<&str>,
    today: &str,
    fetch: &mut Fetch<'_>,
    mut index: Option<&mut intake::Index>,
) -> Result<ServiceDescription, ServiceFault> {
    let url = wfs_capabilities_url(base);
    let response = fetch(&url, CAPABILITIES_LIMIT)?;
    check_response(&url, &response)?;
    let caps = wfs_capabilities(&response.bytes).map_err(|e| {
        if e.starts_with("WFS ") {
            ServiceFault::Unsupported(e)
        } else {
            ServiceFault::Malformed {
                location: base.into(),
                what: e,
            }
        }
    })?;
    let capabilities = document_asset(&url, &response);
    let format = wfs_output_format(&caps.output_formats);
    let gml_ok = match &format {
        Some(f) if !is_json_format(f) => carto_data::gml::gml_supported().unwrap_or(false),
        _ => true,
    };
    let page_size = caps.count_default.map_or(PAGE_SIZE, |n| n.min(PAGE_SIZE));
    let facts = ServiceFacts {
        kind: ServiceKind::Wfs,
        url: base,
        title: caps.title.as_deref(),
        retrieved_on: today,
        capabilities: &capabilities,
        conformance: &caps.constraints,
    };
    let mut datasets = Vec::new();
    let mut unsupported = Vec::new();
    let listed = caps
        .feature_types
        .iter()
        .filter(|ft| only.is_none_or(|name| ft.name == name));
    for (i, ft) in listed.enumerate() {
        let skip = |reason: String| UnsupportedCollection {
            name: ft.name.clone(),
            reason,
        };
        if let Some(notice) = caps.fee_notice {
            unsupported.push(skip(notice.into()));
            continue;
        }
        if only.is_none()
            && let Some(list) = index.as_deref_mut()
        {
            if format.is_none() || !gml_ok {
                unsupported.push(skip("No supported feature format.".into()));
            } else {
                list.list(ft.name.clone(), ft.title.clone());
            }
            continue;
        }
        if i >= MAX_COLLECTIONS {
            unsupported.push(skip(format!(
                "not described: this build describes the first {MAX_COLLECTIONS} feature \
                 types of a service; describe {base}?typeNames=<name> for this one"
            )));
            continue;
        }
        let Some(format) = &format else {
            unsupported.push(skip(
                "the service offers neither GeoJSON nor GML 3.2 output".into(),
            ));
            continue;
        };
        if !gml_ok {
            unsupported.push(skip(
                "this build cannot read GML; the service offers no GeoJSON output".into(),
            ));
            continue;
        }
        let name = query_value(&ft.name);
        let describe_url = wfs_url(base, "DescribeFeatureType", &[("TYPENAMES", name.clone())]);
        let response = fetch(&describe_url, SCHEMA_LIMIT)?;
        if let Err(fault) = check_response(&describe_url, &response) {
            match fault {
                ServiceFault::Session(_) | ServiceFault::SignIn => return Err(fault),
                ServiceFault::Exception { code, text, .. } => {
                    unsupported.push(skip(format!(
                        "DescribeFeatureType: service exception {code}: {text}"
                    )));
                }
                other => unsupported.push(skip(format!(
                    "DescribeFeatureType: {}",
                    other.into_describe_error()
                ))),
            }
            continue;
        }
        let schema = match wfs_schema(&response.bytes, &ft.name) {
            Ok(schema) => schema,
            Err(e) => {
                unsupported.push(skip(e));
                continue;
            }
        };
        let Some(geometry) = schema.geometry else {
            unsupported.push(skip("its schema has no GML geometry property".into()));
            continue;
        };
        let hits_url = wfs_url(
            base,
            "GetFeature",
            &[("TYPENAMES", name.clone()), ("RESULTTYPE", "hits".into())],
        );
        let number_matched = match fetch(&hits_url, SCHEMA_LIMIT) {
            Ok(response) if check_response(&hits_url, &response).is_ok() => {
                wfs_counts(&response.bytes).ok().and_then(|(n, _)| n)
            }
            Ok(_) => None,
            Err(SessionError::Cancelled) => {
                return Err(ServiceFault::Session(SessionError::Cancelled));
            }
            Err(_) => None,
        };
        // CRS84 when the type offers it (lon/lat), else the EPSG:4326 urn
        // (lat/lon on the wire; the job turns it round).
        let crs84 = ft.crs.iter().any(|c| is_crs84(c));
        let (srs, order) = if crs84 {
            (CRS84, ServiceAxisOrder::LonLat)
        } else {
            (EPSG_4326_URN, ServiceAxisOrder::LatLon)
        };
        // GML features always carry a gml:id; a GeoJSON output is sampled.
        let has_ids = if is_json_format(format) {
            let sample_url = wfs_url(
                base,
                "GetFeature",
                &[
                    ("TYPENAMES", name.clone()),
                    ("COUNT", "1".into()),
                    ("OUTPUTFORMAT", query_value(format)),
                    ("SRSNAME", query_value(srs)),
                ],
            );
            match fetch(&sample_url, SCHEMA_LIMIT) {
                Ok(response) if check_response(&sample_url, &response).is_ok() => {
                    serde_json::from_slice::<serde_json::Value>(&response.bytes)
                        .ok()
                        .and_then(|v| v.as_object().and_then(geojson_sample))
                        .is_some_and(|s| s.has_id)
                }
                Err(SessionError::Cancelled) => {
                    return Err(ServiceFault::Session(SessionError::Cancelled));
                }
                _ => false,
            }
        } else {
            true
        };
        datasets.push(descriptor(
            &facts,
            CollectionFacts {
                name: ft.name.clone(),
                title: ft.title.clone(),
                summary: ft.abstract_.clone(),
                keywords: ft.keywords.clone(),
                bbox: ft.bbox,
                geometry,
                columns: schema.columns,
                has_ids,
                number_matched,
                licence: caps.licence_text.clone(),
                output_format: format.clone(),
                srs_name: Some(srs.into()),
                bbox_crs: srs.into(),
                bbox_axis_order: order,
                paging: caps.paging,
                page_size,
            },
        ));
    }
    Ok(ServiceDescription {
        service_url: base.into(),
        kind: ServiceKind::Wfs,
        version: "2.0.0".into(),
        title: caps.title,
        retrieved_on: today.into(),
        licence_text: caps.licence_text,
        output_formats: caps.output_formats,
        datasets,
        unsupported,
    })
}

// ---------------------------------------------------------------------------
// The session's service descriptors

impl Session {
    /// Add `description`'s descriptors to this session's catalog, replacing
    /// any earlier descriptors of the same service's collections it names
    /// (described or unsupported); the service's other collections stay, so
    /// describing one named collection keeps the rest. Short, under the
    /// lock; nothing reaches the network or the document (no Undo step).
    /// Returns the descriptors added.
    pub fn catalog_add_service(
        &mut self,
        description: ServiceDescription,
    ) -> Result<Vec<DatasetDescriptor>, SessionError> {
        let canonical = canonical_service_url(&description.service_url)?;
        for d in &description.datasets {
            let ok = d.provider_id == description.kind.provider_id()
                && d.service
                    .as_ref()
                    .is_some_and(|s| s.kind == description.kind && s.service_url == canonical);
            if !ok {
                return Err(invalid(
                    "/datasets",
                    "mismatch",
                    format!("{} is not a descriptor of {canonical}", d.id),
                ));
            }
        }
        let added = description.datasets.clone();
        let named: Vec<&str> = description
            .datasets
            .iter()
            .filter_map(|d| d.service.as_ref().map(|s| s.collection.as_str()))
            .chain(description.unsupported.iter().map(|u| u.name.as_str()))
            .collect();
        self.replace_service_descriptors(|kind, existing| {
            let mut kept: Vec<DatasetDescriptor> = existing
                .iter()
                .filter(|d| {
                    d.service.as_ref().is_none_or(|s| {
                        s.service_url != canonical || !named.contains(&s.collection.as_str())
                    })
                })
                .cloned()
                .collect();
            if kind == description.kind {
                kept.extend(description.datasets.iter().cloned());
            }
            kept
        })?;
        Ok(added)
    }

    /// Describe the service at `url` and add its descriptors, inline: what
    /// `carto catalog service describe` and `catalog.service_url.describe`
    /// run. The engine lock is held across the requests; the app describes
    /// off the lock instead ([`describe_service`]).
    pub fn catalog_describe_service(
        &mut self,
        url: &str,
    ) -> Result<ServiceDescription, SessionError> {
        let description =
            describe_service(url, &AcquisitionLimits::default(), &AtomicBool::new(false))?;
        self.catalog_add_service(description.clone())?;
        Ok(description)
    }

    /// Record licence evidence the user entered for a service dataset: its
    /// licence becomes `known` with `name` and `attribution` (both
    /// required), `checked_on` today and the note "entered by the user on
    /// <date>". Only a service dataset's licence is entered here; a bundled
    /// one is reviewed on release. Host-only: the assistant cannot clear a
    /// licence blocker.
    pub fn set_service_licence(
        &mut self,
        dataset_id: &str,
        licence: ServiceLicence,
    ) -> Result<DatasetDescriptor, SessionError> {
        let name = licence.name.trim();
        let attribution = licence.attribution.trim();
        if name.is_empty() {
            return Err(invalid(
                "/name",
                "missing_required",
                "the licence's name is required",
            ));
        }
        if attribution.is_empty() {
            return Err(invalid(
                "/attribution",
                "missing_required",
                "the credit the map must show is required",
            ));
        }
        let url = licence
            .url
            .as_deref()
            .map(str::trim)
            .filter(|u| !u.is_empty());
        if let Some(raw) = url
            && !url::Url::parse(raw).is_ok_and(|parsed| {
                matches!(parsed.scheme(), "http" | "https")
                    && parsed.host_str().is_some()
                    && !private_location(&parsed)
                    && !private_path(raw)
                    && parsed.query().is_none()
                    && parsed.fragment().is_none()
            })
        {
            return Err(invalid(
                "/url",
                "format",
                "Use a public http(s) terms URL without sign-in, key paths, queries or fragments.",
            ));
        }
        if private_text(name)
            || private_text(attribution)
            || licence.note.as_deref().is_some_and(private_text)
        {
            return Err(invalid(
                "/licence",
                "format",
                "Remove private links from licence evidence before recording it.",
            ));
        }
        let Some(current) = self.catalog().describe(dataset_id).cloned() else {
            return Err(invalid(
                "/dataset_id",
                "missing_target",
                format!("no catalog dataset {dataset_id}; describe its service first"),
            ));
        };
        if current.service.is_none() || Catalog::bundled().describe(dataset_id).is_some() {
            return Err(invalid(
                "/dataset_id",
                "unsupported",
                format!(
                    "{dataset_id} is bundled with the app; only a service dataset's licence is \
                     entered here"
                ),
            ));
        }
        if let Some(review) = &licence.publication
            && review.release_id != current.release.id
        {
            return Err(invalid(
                "/publication/release_id",
                "stale",
                "The service edition changed. Read its current terms before recording permitted uses.",
            ));
        }
        let today = utc_today();
        let entered = format!("entered by the user on {today}");
        let mut updated = current;
        updated.licence = Licence {
            publication: licence.publication,
            status: LicenceStatus::Known,
            name: Some(name.into()),
            url: url.map(str::to_owned),
            attribution: Some(attribution.into()),
            checked_on: Some(today),
            restrictions: if licence.permits_storage {
                vec![carto_catalog::STORAGE_PERMITTED_BY_USER.to_string()]
            } else {
                Vec::new()
            },
            note: Some(
                match licence
                    .note
                    .as_deref()
                    .map(str::trim)
                    .filter(|n| !n.is_empty())
                {
                    Some(note) => format!("{note}; {entered}"),
                    None => entered,
                },
            ),
        };
        crate::outdoors::retain_credit(&mut updated);
        updated.attribution_required = true;
        let replacement = updated.clone();
        self.replace_service_descriptors(|_, existing| {
            existing
                .iter()
                .map(|d| {
                    if d.id == replacement.id {
                        replacement.clone()
                    } else {
                        d.clone()
                    }
                })
                .collect()
        })?;
        Ok(updated)
    }

    /// Rebuild the catalog with each service kind's descriptors as `edit`
    /// gives them from the current ones.
    pub(crate) fn replace_service_descriptors(
        &mut self,
        mut edit: impl FnMut(ServiceKind, &[DatasetDescriptor]) -> Vec<DatasetDescriptor>,
    ) -> Result<(), SessionError> {
        let base = match &self.acquisition_catalog {
            Some(catalog) => catalog.clone(),
            None => Arc::new(
                Catalog::from_json(carto_catalog::BUNDLED_DESCRIPTORS)
                    .map_err(|e| SessionError::Other(e.to_string()))?,
            ),
        };
        let mut providers = Vec::new();
        for &kind in ServiceKind::ALL {
            let existing: Vec<DatasetDescriptor> = base
                .provider(kind.provider_id())
                .map(|p| p.descriptors().to_vec())
                .unwrap_or_default();
            providers.push(ServiceProvider::new(kind, edit(kind, &existing)));
        }
        let catalog = Catalog::with_service_providers(&base, providers)
            .map_err(|e| SessionError::Other(e.to_string()))?;
        self.acquisition_catalog = Some(Arc::new(catalog));
        Ok(())
    }
}

#[cfg(test)]
#[path = "catalog_service_tests.rs"]
pub(crate) mod tests;
