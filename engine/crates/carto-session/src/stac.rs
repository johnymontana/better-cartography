//! STAC discovery (#347): describe a STAC API or static catalog into
//! service descriptors, and search its items, through the same bounded GET
//! that Connect a Service uses ([`catalog_service::Fetch`]). Reusable by
//! other STAC-backed providers (#355 calls [`StacClient`] and
//! [`AssetSelector`] with its own collection).
//!
//! The supported subset, and nothing else:
//!
//! - STAC API 1.0: the landing page's `conformsTo` (or `/conformance` when
//!   the landing has none) must list `api.stacspec.org/v1.0.*/core` and
//!   `…/item-search`; otherwise describing is refused naming the classes
//!   listed. Item Search is GET only (`/search?collections=&bbox=&datetime=
//!   &limit=`); `intersects` is never sent (M4 areas are rectangles) and a
//!   `datetime` is checked as RFC 3339 before anything is sent. Paging
//!   follows `rel=next` links that are GET, http(s) and on the API's own
//!   authority; a POST-only or foreign next link stops the traversal and the
//!   result says it is truncated. At most [`MAX_SEARCH_PAGES`] pages and
//!   [`MAX_SEARCH_ITEMS`] items.
//! - A static catalog: `catalog.json`, its `rel=child` links (depth at most
//!   [`MAX_STATIC_DEPTH`], at most [`MAX_STATIC_DOCUMENTS`] documents, same
//!   authority only) to Collections, and a collection's `rel=item` links,
//!   filtered by bbox and datetime here.
//! - Bands come only from `eo:bands` and `raster:bands` (name, common name,
//!   data type, nodata, scale, offset), never from a file name. A bundled
//!   [`IMAGERY_RECIPES`](carto_catalog::IMAGERY_RECIPES) entry (API host and collection id) pins the true
//!   colour mapping and must agree with the published metadata; without one,
//!   red, green and blue are the `data` COG assets whose `eo:bands`
//!   `common_name` says so. A collection without that semantics is
//!   unsupported.
//! - Every band asset of a collection's sample item must be on one https
//!   host, which becomes the descriptor's `network.destination_host` (the
//!   only host a credential is sent to); the API host stays the service URL.
//!   `s3://` (requester-pays) hrefs are unsupported.
//!
//! A signed or expiring href (a query string) is never recorded: every
//! candidate, plan and snapshot field holds the href without its query.

pub(crate) mod landsat;
use std::collections::BTreeSet;
use std::sync::atomic::AtomicBool;

use carto_catalog::{
    AOI_WINDOW, Area, BandRef, COG_MEDIA_TYPE, CRS84, Coverage, CredentialNeed, DatasetDescriptor,
    GeographicBounds, Geometry, ImageryRecipe, Licence, LicenceStatus, NetworkDisclosure, Release,
    ResolvedAsset, STAC_PAGE_SIZE, SceneAsset, SceneCandidate, SceneSearch, SearchRequestRecord,
    ServiceAxisOrder, ServiceDescription, ServiceEndpoint, ServiceKind, StacAssetSpec, StacBand,
    StacCollection, StacMode, UnsupportedCollection, imagery_recipe, native_detail,
    service_product_id, validate_datetime,
};
use carto_data::http::{HttpError, HttpRequest, HttpResponse};
use serde_json::{Map, Value};

use crate::SessionError;
use crate::acquisition::{AcquisitionLimits, utc_today};
use crate::catalog_service::{
    CAPABILITIES_LIMIT, Fetch, MAX_COLLECTIONS, ServiceFault, authority_of, check_response,
    document_asset, invalid, path_segment, query_value, sha256_hex, with_param, without_query,
};

/// Most search pages one traversal reads.
pub const MAX_SEARCH_PAGES: u32 = 10;
/// Most items one traversal keeps.
pub const MAX_SEARCH_ITEMS: u32 = 1000;
/// How deep a static catalog's `rel=child` links are followed.
pub const MAX_STATIC_DEPTH: usize = 4;
/// Most documents one static catalog walk reads.
pub const MAX_STATIC_DOCUMENTS: usize = 500;
/// What a collection is refused with when its bands have no semantics.
pub const NO_BAND_SEMANTICS: &str =
    "band semantics unknown; bands are chosen by eo:bands/raster:bands, never by file name";

type Object = Map<String, Value>;

/// Both live description and a user-started Add must identify the same
/// collection, including its advertised terms and asset conventions.
pub(crate) fn collection_release(doc: &Object) -> String {
    let bytes = serde_json::to_vec(doc).expect("serializable STAC object");
    format!("stac-{}", &sha256_hex(&bytes)[..16])
}

/// A landing page, as read.
#[derive(Debug, Clone)]
pub(crate) struct StacLanding {
    pub url: String,
    pub object: Object,
    pub asset: ResolvedAsset,
    pub stac_version: String,
    pub mode: StacMode,
    pub title: Option<String>,
}

/// An Item Search, as sent.
#[derive(Debug, Clone, PartialEq)]
pub struct ItemSearch {
    pub collections: Vec<String>,
    pub bbox: GeographicBounds,
    /// RFC 3339 instant or interval, checked before sending.
    pub datetime: Option<String>,
    /// Items per page, at most [`STAC_PAGE_SIZE`].
    pub limit: u32,
    /// Items kept in all, at most [`MAX_SEARCH_ITEMS`].
    pub max_items: u32,
    /// Pages read, at most [`MAX_SEARCH_PAGES`].
    pub max_pages: u32,
}

impl ItemSearch {
    /// A search of one collection over `bbox`.
    pub fn new(collection: &str, bbox: GeographicBounds) -> ItemSearch {
        ItemSearch {
            collections: vec![collection.to_string()],
            bbox,
            datetime: None,
            limit: STAC_PAGE_SIZE,
            max_items: MAX_SEARCH_ITEMS,
            max_pages: MAX_SEARCH_PAGES,
        }
    }
}

/// What a search traversal read.
#[derive(Debug, Clone, Default)]
pub struct SearchTraversal {
    pub items: Vec<Object>,
    /// The documents read (search pages, or a static catalog's).
    pub pages: Vec<ResolvedAsset>,
    pub matched: Option<u64>,
    /// Why it stopped before the end.
    pub truncated: Option<String>,
}

// Overlapping pages can contain enough rows to meet the publisher's total
// while omitting a scene. Count identities before applying local filters.
// The raw item count still limits paging, including repeats.
fn distinct_matches(items: &[Object], collections: &[String]) -> usize {
    let mut seen = BTreeSet::new();
    for item in items {
        let Some(id) = item
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|id| !id.is_empty())
        else {
            continue;
        };
        let collection = match item.get("collection") {
            Some(Value::String(name)) if collections.is_empty() || collections.contains(name) => {
                name.as_str()
            }
            None if collections.len() == 1 => &collections[0],
            _ => continue,
        };
        seen.insert((collection, id));
    }
    seen.len()
}

/// A STAC API or static catalog, read through `fetch`.
pub(crate) struct StacClient<'a> {
    /// The API root, or the static catalog's `catalog.json`.
    pub base: String,
    pub mode: StacMode,
    fetch: &'a mut Fetch<'a>,
    /// Requests sent.
    pub requests: u64,
    /// Every document read, in order (a snapshot's first assets).
    pub documents: Vec<ResolvedAsset>,
    /// The landing already read (describe's dispatch read it): a static
    /// walk starts from it instead of reading it again.
    seed: Option<(Object, HttpResponse)>,
    intake: bool,
}

fn number(value: Option<&Value>) -> Option<f64> {
    value.and_then(Value::as_f64).filter(|v| v.is_finite())
}

fn text(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

/// A `[w, s, e, n]` (or 3-D) array as bounds.
pub(crate) fn bbox_of(value: Option<&Value>) -> Option<GeographicBounds> {
    let b: Vec<f64> = value?
        .as_array()?
        .iter()
        .filter_map(Value::as_f64)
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

/// `href` resolved against `base` (a document's own URL).
fn resolve(base: &str, href: &str) -> Option<String> {
    url::Url::parse(base)
        .ok()?
        .join(href)
        .ok()
        .map(|u| u.to_string())
}

/// The links of `object` with `rel`.
fn links<'v>(object: &'v Object, rel: &str) -> Vec<&'v Object> {
    object
        .get("links")
        .and_then(Value::as_array)
        .map(|l| {
            l.iter()
                .filter_map(Value::as_object)
                .filter(|l| l.get("rel").and_then(Value::as_str) == Some(rel))
                .collect()
        })
        .unwrap_or_default()
}

/// The authority (`host[:port]`, lower case) of `url`.
fn authority(url: &str) -> Option<String> {
    let parsed = url::Url::parse(url).ok()?;
    let host = parsed.host_str()?.to_ascii_lowercase();
    Some(match parsed.port() {
        Some(port) => format!("{host}:{port}"),
        None => host,
    })
}

/// A link a traversal may follow: http(s), no user information, the
/// catalog's own authority, plain http only to this Mac.
fn usable(link: &str, own: &str) -> Result<String, String> {
    crate::acquisition::usable_next(link, own)
}

// `landing`, `conformance`, `collection` and `item` are the reusable
// surface #355 calls; this build's describe reads the landing once itself.
#[allow(dead_code)]
impl<'a> StacClient<'a> {
    pub fn new(base: &str, mode: StacMode, fetch: &'a mut Fetch<'a>) -> StacClient<'a> {
        StacClient {
            base: base.to_string(),
            mode,
            fetch,
            requests: 0,
            documents: Vec::new(),
            seed: None,
            intake: false,
        }
    }

    /// One JSON object from `url`, checked as every service answer is.
    pub fn get(&mut self, url: &str) -> Result<(Object, HttpResponse), ServiceFault> {
        self.requests += 1;
        let response = (self.fetch)(url, CAPABILITIES_LIMIT)?;
        check_response(url, &response)?;
        self.documents.push(document_asset(url, &response));
        match serde_json::from_slice::<Value>(&response.bytes) {
            Ok(Value::Object(object)) => Ok((object, response)),
            Ok(_) => Err(ServiceFault::Malformed {
                location: without_query(url),
                what: "not a JSON object".into(),
            }),
            Err(e) => Err(ServiceFault::Malformed {
                location: without_query(url),
                what: format!("not JSON ({e})"),
            }),
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base.trim_end_matches('/'))
    }

    /// The landing page (API) or `catalog.json` (static).
    pub fn landing(&mut self) -> Result<StacLanding, ServiceFault> {
        let base = self.base.clone();
        let (object, response) = self.get(&base)?;
        landing_from(&base, object, &response).ok_or_else(|| ServiceFault::Malformed {
            location: without_query(&base),
            what: "not a STAC catalog (no stac_version)".into(),
        })
    }

    /// The conformance classes: `conformsTo` of `landing`, else
    /// `/conformance`.
    pub fn conformance_of(&mut self, landing: &Object) -> Result<Vec<String>, ServiceFault> {
        let listed = crate::catalog_service::ogc_conformance(landing);
        if !listed.is_empty() {
            return Ok(listed);
        }
        let url = self.url("/conformance");
        let (object, _) = self.get(&url)?;
        Ok(crate::catalog_service::ogc_conformance(&object))
    }

    /// [`conformance_of`](Self::conformance_of) the landing page.
    pub fn conformance(&mut self) -> Result<Vec<String>, ServiceFault> {
        let landing = self.landing()?;
        self.conformance_of(&landing.object)
    }

    /// `/collections/{id}` (API), or the collection the static catalog
    /// links to with that id.
    pub fn collection(&mut self, id: &str) -> Result<Object, ServiceFault> {
        Ok(self.collection_document(id)?.0)
    }

    fn collection_document(&mut self, id: &str) -> Result<(Object, String), ServiceFault> {
        match self.mode {
            StacMode::Api => {
                let url = self.url(&format!("/collections/{}", path_segment(id)));
                Ok((self.get(&url)?.0, url))
            }
            StacMode::Static => {
                let walk = self.walk_collections(Some(id))?;
                walk.collections.into_iter().next().ok_or_else(|| {
                    ServiceFault::Unsupported(format!("the catalog lists no collection {id}"))
                })
            }
        }
    }

    /// `/collections/{collection}/items/{id}` (API), or the static
    /// collection's item with that id.
    pub fn item(&mut self, collection: &str, id: &str) -> Result<Object, ServiceFault> {
        let mut items = self.items(collection, &[id.to_string()])?;
        Ok(items.remove(0))
    }

    /// The items `ids` of `collection`, in that order. API: one
    /// `/collections/{collection}/items/{id}` each. Static: one walk to the
    /// collection, then its `rel=item` links in turn until every id is
    /// found, at most [`MAX_STATIC_DOCUMENTS`] documents in all (the walk
    /// included), as [`search`](Self::search) reads. An id the collection
    /// does not list is a 404 naming it.
    pub fn items(&mut self, collection: &str, ids: &[String]) -> Result<Vec<Object>, ServiceFault> {
        match self.mode {
            StacMode::Api => ids
                .iter()
                .map(|id| {
                    let url = self.url(&format!(
                        "/collections/{}/items/{}",
                        path_segment(collection),
                        path_segment(id)
                    ));
                    Ok(self.get(&url)?.0)
                })
                .collect(),
            StacMode::Static => {
                let walk = self.walk_collections(Some(collection))?;
                let mut read = walk.documents;
                let Some((doc, at)) = walk.collections.into_iter().next() else {
                    return Err(ServiceFault::Unsupported(format!(
                        "the catalog lists no collection {collection}"
                    )));
                };
                let own = authority(&self.base).unwrap_or_default();
                let mut found: Vec<Option<Object>> = vec![None; ids.len()];
                for link in links(&doc, "item") {
                    if found.iter().all(Option::is_some) {
                        break;
                    }
                    let Some(href) = text(link.get("href")).and_then(|h| resolve(&at, &h)) else {
                        continue;
                    };
                    let Ok(href) = usable(&href, &own) else {
                        continue;
                    };
                    if read >= MAX_STATIC_DOCUMENTS {
                        return Err(ServiceFault::Unsupported(format!(
                            "stopped at {MAX_STATIC_DOCUMENTS} documents, the most this build \
                             reads of a static catalog, before every chosen item was found"
                        )));
                    }
                    let (item, _) = self.get(&href)?;
                    read += 1;
                    let Some(i) = item
                        .get("id")
                        .and_then(Value::as_str)
                        .and_then(|got| ids.iter().position(|id| id == got))
                    else {
                        continue;
                    };
                    if found[i].is_none() {
                        found[i] = Some(with_self(item, &href));
                    }
                }
                ids.iter()
                    .zip(found)
                    .map(|(id, item)| {
                        item.ok_or_else(|| ServiceFault::Status {
                            status: 404,
                            location: format!("{} item {id}", without_query(&at)),
                        })
                    })
                    .collect()
            }
        }
    }

    /// Item Search (API: GET `/search`; static: the collection's items,
    /// filtered here).
    pub fn search(&mut self, q: &ItemSearch) -> Result<SearchTraversal, ServiceFault> {
        self.search_pages(q, false)
    }

    /// Only the interactive picker may recover earlier candidates on
    /// page failure. An automatic selection must retain the original
    /// failure (including sign-in, cancellation and budget errors).
    fn search_pages(
        &mut self,
        q: &ItemSearch,
        keep_earlier: bool,
    ) -> Result<SearchTraversal, ServiceFault> {
        if let Some(datetime) = &q.datetime {
            validate_datetime(datetime).map_err(ServiceFault::Unsupported)?;
        }
        if !q.bbox.is_valid() {
            return Err(ServiceFault::Unsupported(
                "the search box is not a valid lon/lat rectangle".into(),
            ));
        }
        let limit = q.limit.clamp(1, STAC_PAGE_SIZE);
        let max_items = q.max_items.clamp(1, MAX_SEARCH_ITEMS) as usize;
        let max_pages = q.max_pages.clamp(1, MAX_SEARCH_PAGES) as usize;
        match self.mode {
            StacMode::Api => {
                let mut result = self.search_api(q, limit, max_items, max_pages, keep_earlier)?;
                // Servers can ignore datetime, including on a continuation.
                // Count raw pages and features against the caps before filtering.
                if let Some(filter) = &q.datetime {
                    result.items.retain(|item| {
                        let when = item
                            .get("properties")
                            .and_then(|p| p.get("datetime"))
                            .and_then(Value::as_str);
                        carto_catalog::datetime_matches(filter, when)
                    });
                }
                Ok(result)
            }
            StacMode::Static => self.search_static(q, max_items),
        }
    }

    /// Reject the whole page before appending any of its scenes. A picker
    /// may retain earlier pages for review, never a partial malformed page.
    fn search_page(
        &mut self,
        at: &str,
    ) -> Result<(Object, Vec<Value>, HttpResponse), ServiceFault> {
        let (mut page, response) = self.get(at)?;
        let malformed = || ServiceFault::Malformed {
            location: without_query(at),
            what: "a search page with missing or invalid features".into(),
        };
        let Some(Value::Array(features)) = page.remove("features") else {
            return Err(malformed());
        };
        if page
            .get("numberReturned")
            .is_some_and(|n| n.as_u64() != Some(features.len() as u64))
            || [
                page.get("numberMatched"),
                page.get("context").and_then(|c| c.get("matched")),
            ]
            .into_iter()
            .flatten()
            .any(|n| !n.is_null() && n.as_u64().is_none())
        {
            return Err(ServiceFault::Malformed {
                location: without_query(at),
                what: "The page has an invalid scene count. Retry Find Scenes or narrow the dates."
                    .into(),
            });
        }
        // A placeholder ID must never enter automatic scene selection.
        if features.iter().any(|v| {
            v.get("id")
                .and_then(Value::as_str)
                .is_none_or(|id| id.trim().is_empty())
        }) {
            return Err(ServiceFault::Malformed {
                location: without_query(at),
                what: "A scene has no usable ID. Retry Find Scenes or narrow the dates.".into(),
            });
        }
        Ok((page, features, response))
    }

    fn search_api(
        &mut self,
        q: &ItemSearch,
        limit: u32,
        max_items: usize,
        max_pages: usize,
        keep_earlier: bool,
    ) -> Result<SearchTraversal, ServiceFault> {
        let b = q.bbox;
        let mut url = format!(
            "{}?collections={}&bbox={},{},{},{}",
            self.url("/search"),
            q.collections
                .iter()
                .map(|c| query_value(c))
                .collect::<Vec<_>>()
                .join(","),
            b.west,
            b.south,
            b.east,
            b.north
        );
        if let Some(datetime) = &q.datetime {
            url = with_param(&url, "datetime", &query_value(datetime.trim()));
        }
        url = with_param(&url, "limit", &limit.to_string());
        let own = authority(&self.base).unwrap_or_default();
        let mut out = SearchTraversal::default();
        let mut visited = BTreeSet::new();
        let mut next = Some(url);
        while let Some(at) = next.take() {
            if !visited.insert(at.clone()) {
                out.truncated = Some(format!(
                    "the search's next link leads back to an earlier page after {} pages",
                    out.pages.len()
                ));
                break;
            }
            if out.pages.len() >= max_pages {
                out.truncated = Some(format!(
                    "stopped at {max_pages} pages, the most this build reads; refine the date \
                     or the area"
                ));
                break;
            }
            let (page, features, response) = match self.search_page(&at) {
                Ok(v) => v,
                Err(ServiceFault::Session(SessionError::Cancelled)) => {
                    return Err(ServiceFault::Session(SessionError::Cancelled));
                }
                Err(_) if keep_earlier && !out.pages.is_empty() => {
                    out.truncated = Some(format!(
                        "Page {} could not be read. Earlier scenes are incomplete. Retry Find Scenes or narrow the dates.",
                        out.pages.len() + 1
                    ));
                    break;
                }
                Err(e) => return Err(e),
            };
            out.pages.push(document_asset(&at, &response));
            let matched = page.get("numberMatched").and_then(Value::as_u64);
            let legacy = page
                .get("context")
                .and_then(|v| v.get("matched"))
                .and_then(Value::as_u64);
            if let Some(total) = matched.or(legacy) {
                if out.matched.is_some_and(|prior| prior != total)
                    || legacy.is_some_and(|other| other != total)
                {
                    out.truncated = Some(
                        "The reported scene count changed or disagrees across the search results. Retry Find Scenes or narrow the dates.".into(),
                    );
                    break;
                }
                out.matched = Some(total);
            }
            for feature in features {
                if out.items.len() >= max_items {
                    out.truncated = Some(format!(
                        "stopped at {max_items} items, the most this build reads"
                    ));
                    return Ok(out);
                }
                if let Value::Object(item) = feature {
                    out.items.push(item);
                }
            }
            let Some(link) = links(&page, "next").into_iter().next() else {
                if let Some(total) = out.matched {
                    let distinct = distinct_matches(&out.items, &q.collections);
                    if total != distinct as u64 {
                        out.truncated = Some(format!(
                            "The service reported {total} matches but returned {distinct} distinct scenes. Retry Find Scenes or narrow the dates."
                        ));
                    }
                }
                break;
            };
            if out.items.len() >= max_items {
                out.truncated = Some(format!(
                    "stopped at {max_items} items, the most this build reads"
                ));
                break;
            }
            let method = link.get("method").and_then(Value::as_str).unwrap_or("GET");
            if !method.eq_ignore_ascii_case("GET") || link.contains_key("body") {
                out.truncated = Some(format!(
                    "the next page is a {method} request with a body; this build pages with GET \
                     only"
                ));
                break;
            }
            let Some(href) = text(link.get("href")).and_then(|h| resolve(&at, &h)) else {
                out.truncated = Some("the next link has no usable href".into());
                break;
            };
            match usable(&href, &own) {
                Ok(href) => next = Some(href),
                Err(why) => {
                    out.truncated = Some(format!("the next link is not followed: {why}"));
                    break;
                }
            }
        }
        Ok(out)
    }

    fn search_static(
        &mut self,
        q: &ItemSearch,
        max_items: usize,
    ) -> Result<SearchTraversal, ServiceFault> {
        let mut out = SearchTraversal::default();
        let own = authority(&self.base).unwrap_or_default();
        let mut read = 0usize;
        for collection in &q.collections {
            let walk = self.walk_collections(Some(collection))?;
            read += walk.documents;
            out.pages.extend(walk.assets);
            if let Some(why) = walk.truncated {
                out.truncated = Some(why);
            }
            let Some((doc, at)) = walk.collections.into_iter().next() else {
                continue;
            };
            for link in links(&doc, "item") {
                if read >= MAX_STATIC_DOCUMENTS {
                    out.truncated = Some(format!(
                        "stopped at {MAX_STATIC_DOCUMENTS} documents, the most this build reads \
                         of a static catalog"
                    ));
                    return Ok(out);
                }
                let Some(href) = text(link.get("href")).and_then(|h| resolve(&at, &h)) else {
                    continue;
                };
                let href = match usable(&href, &own) {
                    Ok(href) => href,
                    Err(why) => {
                        out.truncated = Some(format!("an item link is not followed: {why}"));
                        continue;
                    }
                };
                let (item, response) = self.get(&href)?;
                read += 1;
                out.pages.push(document_asset(&href, &response));
                let inside = bbox_of(item.get("bbox")).is_some_and(|b| b.intersects(&q.bbox));
                let when = item
                    .get("properties")
                    .and_then(|p| p.get("datetime"))
                    .and_then(Value::as_str);
                let dated = q
                    .datetime
                    .as_deref()
                    .is_none_or(|d| carto_catalog::datetime_matches(d, when));
                if inside && dated {
                    if out.items.len() >= max_items {
                        out.truncated = Some(format!(
                            "stopped at {max_items} items, the most this build reads"
                        ));
                        return Ok(out);
                    }
                    out.items.push(with_self(item, &href));
                }
            }
        }
        out.matched = out.truncated.is_none().then_some(out.items.len() as u64);
        Ok(out)
    }

    /// Discovery is limited to plain JSON metadata under the selected
    /// catalog directory. A provider cannot turn a link into permission to
    /// visit a page, relay a query or browse an unrelated service.
    fn static_metadata(&self, href: &str) -> bool {
        if !self.intake {
            return true;
        }
        let Ok(base) = url::Url::parse(&self.base) else {
            return false;
        };
        let Ok(folder) = base.join(".") else {
            return false;
        };
        url::Url::parse(href).is_ok_and(|u| {
            u.origin() == base.origin()
                && u.username().is_empty()
                && u.password().is_none()
                && u.query().is_none()
                && u.fragment().is_none()
                && u.path().starts_with(folder.path())
                && !u.path().contains('%')
                && (u.path().ends_with(".json") || u.path().ends_with(".geojson"))
        })
    }

    /// The collections of a static catalog (`only`: just that one), by
    /// `rel=child` links from `catalog.json`.
    fn walk_collections(&mut self, only: Option<&str>) -> Result<StaticWalk, ServiceFault> {
        let own = authority(&self.base).unwrap_or_default();
        let mut walk = StaticWalk::default();
        let mut queue = vec![(self.base.clone(), 0usize)];
        let mut seen = BTreeSet::new();
        while let Some((at, depth)) = queue.pop() {
            if !seen.insert(at.clone()) {
                continue;
            }
            if self.intake && walk.documents >= 60 {
                walk.truncated = Some(
                    "Stopped after 60 metadata documents. Inspect a smaller static catalog.".into(),
                );
                break;
            }
            if walk.documents >= MAX_STATIC_DOCUMENTS {
                walk.truncated = Some(format!(
                    "stopped at {MAX_STATIC_DOCUMENTS} documents, the most this build reads of a \
                     static catalog"
                ));
                break;
            }
            let (doc, response) = match self.seed.take() {
                Some(seed) if at == self.base => seed,
                Some(seed) => {
                    self.seed = Some(seed);
                    self.get(&at)?
                }
                None => self.get(&at)?,
            };
            walk.documents += 1;
            walk.assets.push(document_asset(&at, &response));
            let kind = doc.get("type").and_then(Value::as_str);
            if kind == Some("Collection") {
                let id = doc.get("id").and_then(Value::as_str).unwrap_or_default();
                if only.is_none_or(|o| o == id) {
                    walk.collections.push((doc.clone(), at.clone()));
                    if only.is_some() {
                        return Ok(walk);
                    }
                }
            }
            let children = links(&doc, "child");
            if depth >= MAX_STATIC_DEPTH {
                if !children.is_empty() {
                    walk.truncated = Some(format!(
                        "child catalogs deeper than {MAX_STATIC_DEPTH} levels are not read"
                    ));
                }
                continue;
            }
            // Reversed, so the stack visits children in their listed order.
            for link in children.into_iter().rev() {
                let Some(href) = text(link.get("href")).and_then(|h| resolve(&at, &h)) else {
                    continue;
                };
                match usable(&href, &own) {
                    Ok(href) if self.static_metadata(&href) => queue.push((href, depth + 1)),
                    Ok(_) => walk.truncated = Some("A child was outside the reviewed static metadata directory or required a query. Inspect it separately.".into()),
                    Err(why) => {
                        walk.truncated = Some(format!("a child link is not followed: {why}"))
                    }
                }
            }
        }
        Ok(walk)
    }
}

/// `item` with its own URL as a `self` link when it has none (a static
/// item read by its href), so relative asset hrefs resolve.
fn with_self(mut item: Object, href: &str) -> Object {
    if links(&item, "self").is_empty() {
        let mut link = Map::new();
        link.insert("rel".into(), "self".into());
        link.insert("href".into(), href.into());
        match item.get_mut("links").and_then(Value::as_array_mut) {
            Some(links) => links.push(Value::Object(link)),
            None => {
                item.insert("links".into(), Value::Array(vec![Value::Object(link)]));
            }
        }
    }
    item
}

#[derive(Default)]
struct StaticWalk {
    collections: Vec<(Object, String)>,
    assets: Vec<ResolvedAsset>,
    documents: usize,
    truncated: Option<String>,
}

/// The landing of a STAC catalog at `url`, or `None` when `object` is not
/// one (no `stac_version`, not a Catalog or Collection).
pub(crate) fn landing_from(
    url: &str,
    object: Object,
    response: &HttpResponse,
) -> Option<StacLanding> {
    let kind = object.get("type").and_then(Value::as_str);
    let version = text(object.get("stac_version"));
    if version.is_none() && !matches!(kind, Some("Catalog" | "Collection")) {
        return None;
    }
    let api = object.contains_key("conformsTo") || !links(&object, "search").is_empty();
    Some(StacLanding {
        url: url.to_string(),
        asset: document_asset(url, response),
        stac_version: version.unwrap_or_else(|| "unknown".into()),
        mode: if api { StacMode::Api } else { StacMode::Static },
        title: text(object.get("title")),
        object,
    })
}

/// Whether `object` looks like a STAC landing (describe's dispatch).
pub(crate) fn is_stac_landing(object: &Object) -> bool {
    object.contains_key("stac_version")
        || matches!(
            object.get("type").and_then(Value::as_str),
            Some("Catalog" | "Collection")
        )
}

/// `Ok` when `classes` list STAC API 1.0 core and item-search; otherwise
/// the refusal naming the classes listed.
pub(crate) fn stac_conformance_check(classes: &[String]) -> Result<(), String> {
    let has = |part: &str| {
        classes.iter().any(|c| {
            c.strip_prefix("https://api.stacspec.org/v1.0")
                .and_then(|rest| rest.split_once('/'))
                .is_some_and(|(_, class)| class == part)
        })
    };
    if has("core") && has("item-search") {
        return Ok(());
    }
    let listed = if classes.is_empty() {
        "none".to_string()
    } else {
        classes.join(", ")
    };
    Err(format!(
        "this STAC API does not conform to STAC API 1.0 core and item-search, which this build \
         needs (it lists: {listed})"
    ))
}

// ---------------------------------------------------------------------------
// Assets and bands

/// One asset's bands from `eo:bands` and `raster:bands`, by position.
pub(crate) fn asset_bands(asset: &Object) -> Vec<StacBand> {
    let eo = asset
        .get("eo:bands")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let raster = asset
        .get("raster:bands")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    (0..eo.len().max(raster.len()))
        .map(|i| {
            let e = eo.get(i).and_then(Value::as_object);
            let r = raster.get(i).and_then(Value::as_object);
            StacBand {
                name: e.and_then(|e| text(e.get("name"))),
                common_name: e.and_then(|e| text(e.get("common_name"))),
                data_type: r.and_then(|r| text(r.get("data_type"))),
                nodata: r.and_then(|r| number(r.get("nodata"))),
                scale: r.and_then(|r| number(r.get("scale"))),
                offset: r.and_then(|r| number(r.get("offset"))),
                unit: r.and_then(|r| text(r.get("unit"))),
            }
        })
        .collect()
}

fn roles(asset: &Object) -> Vec<String> {
    asset
        .get("roles")
        .and_then(Value::as_array)
        .map(|r| {
            r.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn asset_spec(key: &str, asset: &Object) -> StacAssetSpec {
    StacAssetSpec {
        key: key.to_string(),
        title: text(asset.get("title")),
        roles: roles(asset),
        media_type: text(asset.get("type")),
        bands: asset_bands(asset),
    }
}

/// Whether `media_type` is a cloud-optimized GeoTIFF.
fn is_cog(media_type: Option<&str>) -> bool {
    media_type.is_some_and(|t| {
        let t = t.to_ascii_lowercase().replace(' ', "");
        t == COG_MEDIA_TYPE.replace(' ', "") || t == "image/vnd.stac.geotiff;cloud-optimized=true"
    })
}

/// One band an [`AssetSelector`] wants.
#[derive(Debug, Clone, PartialEq)]
pub struct BandWant {
    /// `red`, `green`, `blue` or `info`.
    pub role: String,
    /// A recipe's asset key: that asset, whose band semantics must agree.
    pub asset_key: Option<String>,
    pub common_name: Option<String>,
    pub eo_name: Option<String>,
    /// Accepted media types (empty: a COG).
    pub media_types: Vec<String>,
    /// The asset must have one of these roles (empty: any).
    pub roles_any: Vec<String>,
}

/// Why an item's assets cannot be selected.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum AssetSelectionError {
    #[error(
        "Choose an Earth Search Landsat 8 or 9 Collection 2 product with matching USGS RGB and QA_PIXEL assets on AWS Requester Pays."
    )]
    UnverifiedLandsat,
    #[error("item {item_id} has no {want} band asset")]
    MissingBand { item_id: String, want: String },
    #[error("item {item_id} has more than one {want} band asset ({})", keys.join(", "))]
    Ambiguous {
        item_id: String,
        want: String,
        keys: Vec<String>,
    },
    #[error("item {item_id}: {NO_BAND_SEMANTICS}")]
    NoBandSemantics { item_id: String },
}

/// Chooses an item's assets by role, media type and band semantics.
#[derive(Debug, Clone, PartialEq)]
pub struct AssetSelector {
    pub wants: Vec<BandWant>,
}

impl AssetSelector {
    /// The true colour of `collection`, plus its info assets (optional).
    pub fn true_colour(collection: &StacCollection) -> AssetSelector {
        let want = |role: &str, band: &BandRef| BandWant {
            role: role.into(),
            asset_key: Some(band.asset_key.clone()),
            common_name: band.common_name.clone(),
            eo_name: None,
            media_types: Vec::new(),
            roles_any: Vec::new(),
        };
        AssetSelector {
            wants: vec![
                want("red", &collection.red),
                want("green", &collection.green),
                want("blue", &collection.blue),
            ],
        }
    }

    /// The assets of `item` for each want, in order; `band_index` 1.
    pub fn select(&self, item: &Object) -> Result<Vec<SceneAsset>, AssetSelectionError> {
        let item_id = text(item.get("id")).unwrap_or_else(|| "(no id)".into());
        let empty = Map::new();
        let assets = item
            .get("assets")
            .and_then(Value::as_object)
            .unwrap_or(&empty);
        let any_semantics = assets
            .values()
            .filter_map(Value::as_object)
            .any(|a| a.contains_key("eo:bands") || a.contains_key("raster:bands"));
        if !any_semantics {
            return Err(AssetSelectionError::NoBandSemantics { item_id });
        }
        let base = item_base(item);
        let mut out = Vec::with_capacity(self.wants.len());
        for want in &self.wants {
            let matches: Vec<(&String, &Object)> = assets
                .iter()
                .filter_map(|(k, v)| v.as_object().map(|v| (k, v)))
                .filter(|(key, asset)| self.matches(want, key, asset))
                .collect();
            let (key, asset) = match matches.as_slice() {
                [one] => *one,
                [] => {
                    return Err(AssetSelectionError::MissingBand {
                        item_id,
                        want: want.role.clone(),
                    });
                }
                many => {
                    return Err(AssetSelectionError::Ambiguous {
                        item_id,
                        want: want.role.clone(),
                        keys: many.iter().map(|(k, _)| (*k).clone()).collect(),
                    });
                }
            };
            out.push(scene_asset(key, &want.role, asset, base.as_deref()));
        }
        Ok(out)
    }

    fn matches(&self, want: &BandWant, key: &str, asset: &Object) -> bool {
        let bands = asset_bands(asset);
        let semantic = |b: &StacBand| {
            want.common_name
                .as_deref()
                .is_none_or(|c| b.common_name.as_deref().is_none_or(|bc| bc == c))
                && want
                    .eo_name
                    .as_deref()
                    .is_none_or(|n| b.name.as_deref() == Some(n))
        };
        if let Some(wanted) = &want.asset_key {
            // A recipe's key; its declared semantics must not contradict it.
            return key == wanted && bands.first().is_none_or(semantic);
        }
        let media = text(asset.get("type"));
        let media_ok = if want.media_types.is_empty() {
            is_cog(media.as_deref())
        } else {
            media
                .as_deref()
                .is_some_and(|m| want.media_types.iter().any(|t| t == m))
        };
        let role_ok = want.roles_any.is_empty() || {
            let r = roles(asset);
            want.roles_any.iter().any(|w| r.contains(w))
        };
        let named = bands.len() == 1
            && want
                .common_name
                .as_deref()
                .is_some_and(|c| bands[0].common_name.as_deref() == Some(c))
            && semantic(&bands[0]);
        media_ok && role_ok && named
    }
}

/// The URL an item's relative hrefs resolve against: its `self` link.
fn item_base(item: &Object) -> Option<String> {
    links(item, "self")
        .first()
        .and_then(|l| text(l.get("href")))
}

/// The asset's href, resolved against `base` when relative, query kept:
/// what the job fetches. Never recorded.
pub(crate) fn live_href(asset: &Object, base: Option<&str>) -> Option<String> {
    let href = text(asset.get("href"))?;
    if href.contains("://") {
        return Some(href);
    }
    resolve(base?, &href)
}

fn scene_asset(key: &str, role: &str, asset: &Object, base: Option<&str>) -> SceneAsset {
    SceneAsset {
        radiometry: None,
        key: key.to_string(),
        role: role.to_string(),
        href: live_href(asset, base)
            .map(|h| without_query(&h))
            .unwrap_or_default(),
        media_type: text(asset.get("type")),
        band_index: 1,
        published_checksum: text(asset.get("file:checksum")),
        published_size: asset.get("file:size").and_then(Value::as_u64),
    }
}

/// Resolve item overrides exactly once for both preview and delivery.
pub(crate) fn effective_band(item: &Object, band: &BandRef) -> BandRef {
    let mut facts = band.clone();
    if let Some(own) = item_band(item, &band.asset_key, band.band_index) {
        facts.scale = own.scale.unwrap_or(band.scale);
        facts.offset = own.offset.unwrap_or(band.offset);
        facts.nodata = own.nodata.or(band.nodata);
        if let Some(kind) = own.data_type {
            facts.data_type = kind;
        }
    }
    facts
}

/// The live (query-kept) href of `item`'s asset `key`.
pub(crate) fn item_asset_href(item: &Object, key: &str) -> Option<String> {
    let asset = item.get("assets")?.get(key)?.as_object()?;
    live_href(asset, item_base(item).as_deref())
}

/// The band facts `item` declares for its asset `key` (band `index`,
/// 1-based).
pub(crate) fn item_band(item: &Object, key: &str, index: u32) -> Option<StacBand> {
    let asset = item.get("assets")?.get(key)?.as_object()?;
    asset_bands(asset)
        .into_iter()
        .nth(index.saturating_sub(1) as usize)
}

/// The EPSG code an item declares (`proj:epsg`, or `proj:code`
/// `EPSG:<n>`).
pub(crate) fn item_epsg(item: &Object) -> Option<u32> {
    let p = item.get("properties")?;
    if let Some(n) = p.get("proj:epsg").and_then(Value::as_u64) {
        return u32::try_from(n).ok();
    }
    p.get("proj:code")?
        .as_str()?
        .strip_prefix("EPSG:")?
        .parse()
        .ok()
}

/// Whether `thumbnail` is on the API's authority (`service_url`'s) or the
/// band host, the two hosts a STAC dataset's network disclosure names.
fn thumbnail_host_disclosed(thumbnail: &str, service_url: &str, asset_host: &str) -> bool {
    let Some(at) = authority(thumbnail) else {
        return false;
    };
    authority(service_url).is_some_and(|api| api == at)
        || (!asset_host.is_empty() && at == asset_host)
}

/// The scene picker's row for `item` of `collection`: its date, cloud
/// cover, bbox, CRS, thumbnail and the band assets it would read, and the
/// reason it cannot be composited, if any. `covers_area` is left `false`
/// for the caller, which knows the area.
pub fn scene_candidate(
    item: &Object,
    collection: &StacCollection,
) -> Result<SceneCandidate, AssetSelectionError> {
    let item_id = text(item.get("id")).unwrap_or_else(|| "(no id)".into());
    let props = item.get("properties").and_then(Value::as_object);
    let cloud_key = collection
        .cloud_cover_property
        .as_deref()
        .unwrap_or("eo:cloud_cover");
    let base = item_base(item);
    let thumbnail = item
        .get("assets")
        .and_then(Value::as_object)
        .and_then(|assets| {
            assets
                .values()
                .filter_map(Value::as_object)
                .find(|a| roles(a).iter().any(|r| r == "thumbnail"))
        })
        .and_then(|a| live_href(a, base.as_deref()))
        .filter(|h| h.starts_with("https://") || h.starts_with("http://"))
        .map(|h| without_query(&h));
    let paid = collection.asset_host == carto_catalog::LANDSAT_HOST;
    if paid && !landsat::valid_id(&item_id) {
        return Err(AssetSelectionError::UnverifiedLandsat);
    }
    let mut candidate = SceneCandidate {
        landsat: None,
        item_id: item_id.clone(),
        collection: text(item.get("collection"))
            .unwrap_or_else(|| collection.collection_id.clone()),
        datetime: props.and_then(|p| text(p.get("datetime"))),
        cloud_cover: props
            .and_then(|p| number(p.get(cloud_key)))
            .filter(|v| (0.0..=100.).contains(v)),
        bbox: bbox_of(item.get("bbox")),
        covers_area: false,
        epsg: item_epsg(item),
        thumbnail,
        coverage: None,
        assets: Vec::new(),
        problem: None,
    };
    let mut assets = AssetSelector::true_colour(collection).select(item)?;
    for key in &collection.info_assets {
        if let Some(asset) = item
            .get("assets")
            .and_then(|a| a.get(key))
            .and_then(Value::as_object)
        {
            assets.push(scene_asset(key, "info", asset, base.as_deref()));
        }
    }
    if collection.collection_id == "sentinel-2-c1-l2a" {
        for band in [&collection.red, &collection.green, &collection.blue] {
            if let Some(asset) = assets
                .iter_mut()
                .find(|a| a.key == band.asset_key && a.role != "info")
            {
                asset.radiometry = Some(effective_band(item, band));
            }
        }
    }
    if paid {
        candidate.thumbnail = None;
        candidate.landsat = Some(
            landsat::reviewed(item, collection, &mut assets)
                .ok_or(AssetSelectionError::UnverifiedLandsat)?,
        );
    }
    candidate.problem = band_hosts_problem(&assets[..3], &collection.asset_host);
    if candidate.problem.is_none() && candidate.epsg.is_none() {
        candidate.problem = Some("the item does not declare its CRS (proj:epsg)".into());
    }
    candidate.assets = assets;
    Ok(candidate)
}

/// Why the band assets cannot be read from `host`: not https (an `s3://`
/// requester-pays object), or on another host.
fn band_hosts_problem(bands: &[SceneAsset], host: &str) -> Option<String> {
    for asset in bands {
        let href = &asset.href;
        if href.starts_with("s3://") {
            return Some(format!(
                "its {} band is an s3:// object ({href}), which this build does not read \
                 (requester-pays buckets need an AWS account)",
                asset.role
            ));
        }
        let Some(at) = authority(href) else {
            return Some(format!("its {} band has no http(s) href", asset.role));
        };
        let https = href.starts_with("https://")
            || crate::catalog_service::loopback(at.split(':').next().unwrap_or(""));
        if !https {
            return Some(format!(
                "its {} band is not served over https ({href})",
                asset.role
            ));
        }
        if !host.is_empty() && at != host {
            return Some(format!(
                "its {} band is on {at}, not {host}, the host this dataset was described with",
                asset.role
            ));
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Describe

/// What describing found of one collection.
enum Described {
    Dataset(Box<DatasetDescriptor>),
    Unsupported(UnsupportedCollection),
}

/// Describe the STAC API or static catalog at `canonical`: its landing,
/// conformance (API) or children (static), then one descriptor per
/// collection with true-colour band semantics. `only` describes one
/// collection. Pure over `fetch`, so tests and the conformance subject run
/// without a network.
#[allow(dead_code)]
pub(crate) fn describe_stac(
    canonical: &str,
    only: Option<&str>,
    today: &str,
    fetch: &mut Fetch<'_>,
) -> Result<ServiceDescription, ServiceFault> {
    let mut client = StacClient::new(canonical, StacMode::Api, fetch);
    let landing = client.landing()?;
    describe_landing(&mut client, landing, only, today, None)
}

/// [`describe_stac`] with the landing already read (describe's dispatch
/// reads it once).
pub(crate) fn describe_stac_from(
    canonical: &str,
    only: Option<&str>,
    today: &str,
    fetch: &mut Fetch<'_>,
    (object, response, at): (Object, &HttpResponse, &str),
    index: Option<&mut crate::catalog_service::intake::Index>,
) -> Result<ServiceDescription, ServiceFault> {
    let landing = landing_from(at, object, response).ok_or_else(|| ServiceFault::Malformed {
        location: without_query(at),
        what: "not a STAC catalog".into(),
    })?;
    let mut client = StacClient::new(canonical, landing.mode, fetch);
    client.requests = 1;
    client.intake = index.is_some();
    client.seed = Some((landing.object.clone(), response.clone()));
    describe_landing(&mut client, landing, only, today, index)
}

fn describe_landing(
    client: &mut StacClient<'_>,
    landing: StacLanding,
    only: Option<&str>,
    today: &str,
    mut index: Option<&mut crate::catalog_service::intake::Index>,
) -> Result<ServiceDescription, ServiceFault> {
    client.mode = landing.mode;
    let base = client.base.clone();
    let mut conformance = Vec::new();
    // (collection document, its URL)
    let mut collections: Vec<(Object, String)> = Vec::new();
    let mut unsupported = Vec::new();
    match landing.mode {
        StacMode::Api => {
            conformance = client.conformance_of(&landing.object)?;
            stac_conformance_check(&conformance).map_err(ServiceFault::Unsupported)?;
            let ids: Vec<String> = match only {
                Some(id) => vec![id.to_string()],
                None if index.is_some() => {
                    if let Some(list) = index.as_deref_mut() {
                        for entry in
                            crate::catalog_service::intake::collections(&base, client.fetch, list)?
                        {
                            list.list(entry.id, entry.title);
                        }
                    }
                    Vec::new()
                }
                None => {
                    let url = format!("{}/collections", base.trim_end_matches('/'));
                    let (list, _) = client.get(&url)?;
                    list.get("collections")
                        .and_then(Value::as_array)
                        .map(|c| c.iter().filter_map(|c| text(c.get("id"))).collect())
                        .unwrap_or_default()
                }
            };
            for (i, id) in ids.into_iter().enumerate() {
                if i >= MAX_COLLECTIONS {
                    unsupported.push(UnsupportedCollection {
                        name: id,
                        reason: format!(
                            "not described: this build describes the first {MAX_COLLECTIONS} \
                             collections; describe {base}/collections/<id> for this one"
                        ),
                    });
                    continue;
                }
                let url = format!(
                    "{}/collections/{}",
                    base.trim_end_matches('/'),
                    path_segment(&id)
                );
                match client.get(&url) {
                    Ok((doc, _)) => collections.push((doc, url)),
                    Err(ServiceFault::Session(e)) => return Err(ServiceFault::Session(e)),
                    Err(ServiceFault::SignIn) => return Err(ServiceFault::SignIn),
                    Err(ServiceFault::Status { status: 404, .. }) if only.is_some() => {}
                    Err(fault) => unsupported.push(UnsupportedCollection {
                        name: id,
                        reason: format!(
                            "its collection could not be read: {}",
                            fault.into_describe_error()
                        ),
                    }),
                }
            }
        }
        StacMode::Static => {
            if landing.object.get("type").and_then(Value::as_str) == Some("Collection") {
                collections.push((landing.object.clone(), landing.url.clone()));
            } else {
                let walk = client.walk_collections(only)?;
                collections = walk.collections;
                if let Some(ref why) = walk.truncated
                    && let Some(list) = index.as_deref_mut()
                {
                    list.partial(why);
                } else if let Some(why) = walk.truncated {
                    unsupported.push(UnsupportedCollection {
                        name: "(catalog)".into(),
                        reason: why,
                    });
                }
            }
        }
    }
    let mut datasets = Vec::new();
    let count = if index.is_some() {
        collections.len()
    } else {
        MAX_COLLECTIONS
    };
    for (doc, at) in collections.into_iter().take(count) {
        let id = text(doc.get("id")).unwrap_or_else(|| "(no id)".into());
        if only.is_some_and(|o| o != id) {
            continue;
        }
        if only.is_none()
            && let Some(list) = index.as_deref_mut()
        {
            list.list(id, text(doc.get("title")));
            continue;
        }
        match describe_collection(client, &landing, &conformance, doc, &at, today)? {
            Described::Dataset(d) => datasets.push(*d),
            Described::Unsupported(u) => unsupported.push(u),
        }
    }
    Ok(ServiceDescription {
        service_url: base,
        kind: ServiceKind::Stac,
        version: landing.stac_version.clone(),
        title: landing.title.clone(),
        retrieved_on: today.into(),
        licence_text: licence_text(&landing.object),
        output_formats: vec![COG_MEDIA_TYPE.into()],
        datasets,
        unsupported,
    })
}

/// A collection's `license` and `rel=license` links, as text.
fn licence_text(object: &Object) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(l) = text(object.get("license")) {
        parts.push(format!("license: {l}"));
    }
    for link in links(object, "license") {
        if let Some(href) = text(link.get("href"))
            .and_then(|url| crate::catalog_service::intake::licence_href(&url))
        {
            parts.push(match text(link.get("title")) {
                Some(title) => format!("licence link: {title} ({href})"),
                None => format!("licence link: {href}"),
            });
        }
    }
    (!parts.is_empty()).then(|| parts.join("; "))
}

/// One sample item of a collection: `items?limit=1` (API) or its first
/// `rel=item` link (static).
fn sample_item(
    client: &mut StacClient<'_>,
    mode: StacMode,
    id: &str,
    doc: &Object,
    at: &str,
) -> Result<Option<Object>, ServiceFault> {
    match mode {
        StacMode::Api => {
            let url = format!(
                "{}/collections/{}/items?limit=1",
                client.base.trim_end_matches('/'),
                path_segment(id)
            );
            let (page, _) = client.get(&url)?;
            Ok(page
                .get("features")
                .and_then(Value::as_array)
                .and_then(|f| f.first())
                .and_then(Value::as_object)
                .cloned())
        }
        StacMode::Static => {
            let own = authority(&client.base).unwrap_or_default();
            let Some(href) = links(doc, "item")
                .first()
                .and_then(|l| text(l.get("href")))
                .and_then(|h| resolve(at, &h))
                .and_then(|h| usable(&h, &own).ok())
                .filter(|href| client.static_metadata(href))
            else {
                return Ok(None);
            };
            let (item, _) = client.get(&href)?;
            Ok(Some(with_self(item, &href)))
        }
    }
}

fn unsupported(name: &str, reason: impl Into<String>) -> Described {
    Described::Unsupported(UnsupportedCollection {
        name: name.to_string(),
        reason: reason.into(),
    })
}

/// The [`BandRef`] of asset `key` (its first band), its facts from
/// `specs`.
fn band_ref(spec: &StacAssetSpec) -> BandRef {
    let band = spec.bands.first();
    BandRef {
        asset_key: spec.key.clone(),
        band_index: 1,
        eo_name: band.and_then(|b| b.name.clone()),
        common_name: band.and_then(|b| b.common_name.clone()),
        data_type: band
            .and_then(|b| b.data_type.clone())
            .unwrap_or_else(|| "unknown".into()),
        nodata: band.and_then(|b| b.nodata),
        scale: band.and_then(|b| b.scale).unwrap_or(1.0),
        offset: band.and_then(|b| b.offset).unwrap_or(0.0),
    }
}

/// Where a recipe and the published metadata disagree, naming both.
fn recipe_disagreement(recipe: &ImageryRecipe, role: &str, band: &BandRef) -> Option<String> {
    let differs = |a: f64, b: f64| (a - b).abs() > 1e-12 * a.abs().max(b.abs()).max(1.0);
    if band.data_type != "unknown" && band.data_type != recipe.data_type {
        return Some(format!(
            "the recipe {} reads {role} as {}, the collection declares {}",
            recipe.id, recipe.data_type, band.data_type
        ));
    }
    if let Some(nodata) = band.nodata
        && differs(nodata, recipe.nodata)
    {
        return Some(format!(
            "the recipe {} has {role} nodata {}, the collection declares {nodata}",
            recipe.id, recipe.nodata
        ));
    }
    if differs(band.scale, recipe.scale) {
        return Some(format!(
            "the recipe {} scales {role} by {}, the collection declares {}",
            recipe.id, recipe.scale, band.scale
        ));
    }
    if differs(band.offset, recipe.offset) {
        return Some(format!(
            "the recipe {} offsets {role} by {}, the collection declares {}",
            recipe.id, recipe.offset, band.offset
        ));
    }
    None
}

fn describe_collection(
    client: &mut StacClient<'_>,
    landing: &StacLanding,
    conformance: &[String],
    doc: Object,
    at: &str,
    today: &str,
) -> Result<Described, ServiceFault> {
    let id = text(doc.get("id")).unwrap_or_else(|| "(no id)".into());
    let mut specs: Vec<StacAssetSpec> = doc
        .get("item_assets")
        .and_then(Value::as_object)
        .map(|a| {
            a.iter()
                .filter_map(|(k, v)| v.as_object().map(|v| asset_spec(k, v)))
                .collect()
        })
        .unwrap_or_default();
    let sample = match sample_item(client, landing.mode, &id, &doc, at) {
        Ok(sample) => sample,
        Err(ServiceFault::Session(e)) => return Err(ServiceFault::Session(e)),
        Err(fault) => {
            return Ok(unsupported(
                &id,
                format!(
                    "no sample item could be read: {}",
                    fault.into_describe_error()
                ),
            ));
        }
    };
    let Some(sample) = sample else {
        return Ok(unsupported(
            &id,
            "the collection lists no item to read its assets from",
        ));
    };
    if specs.is_empty() {
        specs = sample
            .get("assets")
            .and_then(Value::as_object)
            .map(|a| {
                a.iter()
                    .filter_map(|(k, v)| v.as_object().map(|v| asset_spec(k, v)))
                    .collect()
            })
            .unwrap_or_default();
    }
    if !specs.iter().any(|s| !s.bands.is_empty()) {
        return Ok(unsupported(&id, NO_BAND_SEMANTICS));
    }
    let api_host = authority(&client.base)
        .unwrap_or_default()
        .split(':')
        .next()
        .unwrap_or_default()
        .to_string();
    let recipe = imagery_recipe(&api_host, &id);
    let find = |key: &str| specs.iter().find(|s| s.key == key);
    let pick = |common: &str| -> Result<&StacAssetSpec, String> {
        let found: Vec<&StacAssetSpec> = specs
            .iter()
            .filter(|s| {
                s.bands.len() == 1
                    && s.bands[0].common_name.as_deref() == Some(common)
                    && s.roles.iter().any(|r| r == "data")
                    && is_cog(s.media_type.as_deref())
            })
            .collect();
        match found.as_slice() {
            [one] => Ok(one),
            [] => Err(format!(
                "no data COG asset declares the {common} band (eo:bands common_name)"
            )),
            many => Err(format!(
                "more than one asset declares the {common} band ({})",
                many.iter()
                    .map(|s| s.key.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        }
    };
    let mut refs = Vec::with_capacity(3);
    for (role, recipe_key) in [
        ("red", recipe.map(|r| r.red)),
        ("green", recipe.map(|r| r.green)),
        ("blue", recipe.map(|r| r.blue)),
    ] {
        let spec = match recipe_key {
            Some(key) => match find(key) {
                Some(spec) => spec,
                None => {
                    return Ok(unsupported(
                        &id,
                        format!(
                            "the recipe {} reads {role} from asset {key}, which the collection \
                             does not declare",
                            recipe.map_or("", |r| r.id)
                        ),
                    ));
                }
            },
            None => match pick(role) {
                Ok(spec) => spec,
                Err(why)
                    if specs
                        .iter()
                        .all(|s| s.bands.iter().all(|b| b.common_name.is_none())) =>
                {
                    let _ = why;
                    return Ok(unsupported(&id, NO_BAND_SEMANTICS));
                }
                Err(why) => return Ok(unsupported(&id, why)),
            },
        };
        let band = band_ref(spec);
        if let Some(common) = band.common_name.as_deref()
            && common != role
        {
            return Ok(unsupported(
                &id,
                format!("asset {} declares the {common} band, not {role}", spec.key),
            ));
        }
        if let Some(r) = recipe
            && let Some(why) = recipe_disagreement(r, role, &band)
        {
            return Ok(unsupported(&id, why));
        }
        refs.push(band);
    }
    let blue = refs.pop().expect("three bands");
    let green = refs.pop().expect("three bands");
    let red = refs.pop().expect("three bands");
    // The sample's band assets: one https host.
    let probe = StacCollection {
        mode: landing.mode,
        collection_id: id.clone(),
        stac_version: landing.stac_version.clone(),
        item_assets: Vec::new(),
        red: red.clone(),
        green: green.clone(),
        blue: blue.clone(),
        info_assets: Vec::new(),
        resolution_m: 0.0,
        cloud_cover_property: None,
        datetime_extent: None,
        processing_level: None,
        asset_host: String::new(),
        recipe_id: None,
        recipe_verified_on: None,
        scenes_required: false,
    };
    let sample_assets = match AssetSelector::true_colour(&probe).select(&sample) {
        Ok(a) => a,
        Err(e) => return Ok(unsupported(&id, format!("its sample item: {e}"))),
    };
    if let Some(why) = band_hosts_problem(&sample_assets, "") {
        return Ok(unsupported(&id, format!("its sample item: {why}")));
    }
    let hosts: BTreeSet<String> = sample_assets
        .iter()
        .filter_map(|a| authority(&a.href))
        .collect();
    if hosts.len() != 1 {
        return Ok(unsupported(
            &id,
            format!(
                "its red, green and blue assets are on several hosts ({})",
                hosts.into_iter().collect::<Vec<_>>().join(", ")
            ),
        ));
    }
    let asset_host = hosts.into_iter().next().expect("one host");
    let resolution_m = match recipe {
        Some(r) => Some(r.resolution_m),
        None => doc
            .get("item_assets")
            .and_then(|a| a.get(&red.asset_key))
            .and_then(|a| {
                a.get("raster:bands")
                    .and_then(|b| b.get(0))
                    .and_then(|b| number(b.get("spatial_resolution")))
                    .or_else(|| number(a.get("gsd")))
            })
            .or_else(|| {
                sample
                    .get("assets")
                    .and_then(|a| a.get(&red.asset_key))
                    .and_then(|a| {
                        a.get("raster:bands")
                            .and_then(|b| b.get(0))
                            .and_then(|b| number(b.get("spatial_resolution")))
                            .or_else(|| number(a.get("gsd")))
                    })
            })
            .or_else(|| {
                doc.get("summaries")
                    .and_then(|s| s.get("gsd"))
                    .and_then(|g| g.get(0))
                    .and_then(|g| g.as_f64())
            }),
    };
    let Some(resolution_m) = resolution_m.filter(|r| *r > 0.0) else {
        return Ok(unsupported(
            &id,
            "the collection does not state its bands' resolution (raster:bands \
             spatial_resolution or gsd)",
        ));
    };
    let info_assets: Vec<String> = recipe
        .map(|r| {
            r.info_assets
                .iter()
                .filter(|k| find(k).is_some())
                .map(|k| k.to_string())
                .collect()
        })
        .unwrap_or_default();
    let temporal = doc
        .get("extent")
        .and_then(|e| e.get("temporal"))
        .and_then(|t| t.get("interval"))
        .and_then(|i| i.get(0))
        .and_then(Value::as_array)
        .map(|i| (text(i.first()), text(i.get(1))));
    let spatial = bbox_of(
        doc.get("extent")
            .and_then(|e| e.get("spatial"))
            .and_then(|s| s.get("bbox"))
            .and_then(|b| b.get(0)),
    );
    let cloud = sample
        .get("properties")
        .and_then(|p| p.get("eo:cloud_cover"))
        .map(|_| "eo:cloud_cover".to_string())
        .or_else(|| recipe.map(|r| r.cloud_cover_property.to_string()));
    let keep: BTreeSet<&str> = [&red.asset_key, &green.asset_key, &blue.asset_key]
        .into_iter()
        .map(String::as_str)
        .chain(info_assets.iter().map(String::as_str))
        .collect();
    let stac = StacCollection {
        mode: landing.mode,
        collection_id: id.clone(),
        stac_version: text(doc.get("stac_version")).unwrap_or_else(|| landing.stac_version.clone()),
        item_assets: specs
            .iter()
            .filter(|s| keep.contains(s.key.as_str()))
            .cloned()
            .collect(),
        red,
        green,
        blue,
        info_assets,
        resolution_m,
        cloud_cover_property: cloud,
        datetime_extent: temporal,
        processing_level: recipe.map(|r| r.processing_level.to_string()),
        asset_host: asset_host.clone(),
        recipe_id: recipe.map(|r| r.id.to_string()),
        recipe_verified_on: recipe.map(|r| r.verified_on.to_string()),
        scenes_required: false,
    };
    let release_id = collection_release(&doc);
    let terms = licence_text(&doc);
    let (status, note) = match &terms {
        Some(text) => (LicenceStatus::Varies, Some(text.clone())),
        None => (
            LicenceStatus::Check,
            Some(
                "the collection's terms of use were not reviewed; enter the licence you checked"
                    .into(),
            ),
        ),
    };
    let service_url = client.base.clone();
    let api_authority = authority_of(&service_url);
    let product = service_product_id(&service_url, &id);
    let mut keywords = vec![
        "stac".to_string(),
        "imagery".into(),
        "satellite".into(),
        id.clone(),
    ];
    for key in ["constellation", "platform", "instruments"] {
        if let Some(values) = doc
            .get("summaries")
            .and_then(|s| s.get(key))
            .and_then(Value::as_array)
        {
            keywords.extend(
                values
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_lowercase),
            );
        }
    }
    keywords.dedup();
    let title = text(doc.get("title")).unwrap_or_else(|| id.clone());
    let descriptor = DatasetDescriptor {
        natural_earth: None,
        boundary: None,
        id: format!("{}.{product}", ServiceKind::Stac.provider_id()),
        provider_id: ServiceKind::Stac.provider_id().into(),
        provider_name: match &landing.title {
            Some(t) => format!("{t} ({api_authority})"),
            None => api_authority.clone(),
        },
        product,
        title,
        summary: text(doc.get("description"))
            .map(|d| d.chars().take(400).collect())
            .unwrap_or_else(|| format!("STAC collection {id} of {service_url}")),
        geometry: Geometry::Raster { bands: 4 },
        coverage: match spatial {
            Some(b)
                if b.west <= -180.0 && b.east >= 180.0 && b.south <= -90.0 && b.north >= 90.0 =>
            {
                Coverage::Global
            }
            Some(b) => Coverage::Bounds(b),
            None => Coverage::Described("the collection does not state its extent".into()),
        },
        release: Release {
            id: release_id,
            date: Some(today.into()),
            pinned: false,
            verified_on: Some(today.into()),
            note: Some(format!(
                "a live catalog has no release: the collection document read on {today}; each \
                 composite records the items and assets it read"
            )),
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
        columns: Vec::new(),
        sample_rows: Vec::new(),
        elevation: None,
        detail: Some(native_detail(resolution_m, recipe.is_some())),
        source_location: service_url.clone(),
        network: NetworkDisclosure {
            destination_host: asset_host.clone(),
            sends: format!(
                "HTTPS GET item searches to {api_authority} with the area's bounding box and \
                 date filter, then byte ranges of the band files on {asset_host}"
            ),
            can_reveal_area: true,
        },
        credential: CredentialNeed::None,
        feature_key: None,
        keywords,
        estimate_basis: format!(
            "{resolution_m} m pixels of the composite; only the area's window of each band is \
             read ({AOI_WINDOW})"
        ),
        pinned_assets: Vec::new(),
        feature_count: None,
        xyz: None,
        parts: None,
        part_index: Vec::new(),
        service: Some(ServiceEndpoint {
            arcgis: None,
            kind: ServiceKind::Stac,
            service_url,
            version: stac.stac_version.clone(),
            collection: id,
            output_format: COG_MEDIA_TYPE.into(),
            srs_name: None,
            bbox_crs: CRS84.into(),
            bbox_axis_order: ServiceAxisOrder::LonLat,
            paging: true,
            page_size: STAC_PAGE_SIZE,
            conformance: conformance.to_vec(),
            number_matched: None,
            capabilities: landing.asset.clone(),
            stac: Some(stac),
            ogc_imagery: None,
        }),
        unavailable: None,
    };
    Ok(Described::Dataset(Box::new(descriptor)))
}

// ---------------------------------------------------------------------------
// Search

/// The filters of a scene search.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SceneFilters {
    pub datetime: Option<String>,
    /// Most `eo:cloud_cover`, percent: candidates above it, or without a
    /// cloud cover, are left out (as the job's search leaves them out).
    pub max_cloud: Option<f64>,
    /// Items per page, 1 to 100.
    pub limit: Option<u32>,
}

/// The fetch every STAC request off the lock uses: bounded, same-origin
/// redirects only, cancelled by `cancel`, with `limits`' timeout.
pub(crate) fn network_fetch<'a>(
    limits: &'a AcquisitionLimits,
    cancel: &'a AtomicBool,
) -> impl FnMut(&str, usize) -> Result<HttpResponse, SessionError> + 'a {
    move |at: &str, limit: usize| {
        let request = HttpRequest {
            url: at,
            range: None,
            if_match: None,
            bearer: None,
            limit,
            timeout: limits.request_timeout,
        };
        carto_data::http::fetch_same_origin(&request, cancel).map_err(|e| match e {
            HttpError::Cancelled => SessionError::Cancelled,
            HttpError::TooLarge { limit } => invalid(
                "/url",
                "unsupported",
                format!(
                    "{}: the answer is larger than {limit} bytes, the most this build reads",
                    without_query(at)
                ),
            ),
            other => SessionError::Other(format!("could not read {}: {other}", without_query(at))),
        })
    }
}

/// Search `endpoint`'s collection for scenes over `area`, off the lock:
/// one candidate per item found, with what the picker shows. Refused
/// before any request when the filters are invalid.
pub fn stac_search(
    endpoint: &ServiceEndpoint,
    area: &Area,
    filters: &SceneFilters,
    limits: &AcquisitionLimits,
    cancel: &AtomicBool,
) -> Result<SceneSearch, SessionError> {
    let mut fetch = network_fetch(limits, cancel);
    stac_search_with(endpoint, area, filters, &utc_today(), &mut fetch)
}

/// [`stac_search`] with the requests made by `fetch`.
pub(crate) fn stac_search_with(
    endpoint: &ServiceEndpoint,
    area: &Area,
    filters: &SceneFilters,
    today: &str,
    fetch: &mut Fetch<'_>,
) -> Result<SceneSearch, SessionError> {
    let Some(collection) = endpoint.stac.as_ref() else {
        return Err(invalid(
            "/dataset_id",
            "unsupported",
            "not a STAC imagery dataset",
        ));
    };
    if let Some(datetime) = &filters.datetime {
        validate_datetime(datetime).map_err(|e| invalid("/datetime", "format", e))?;
    }
    if let Some(cloud) = filters.max_cloud
        && !(cloud.is_finite() && (0.0..=100.0).contains(&cloud))
    {
        return Err(invalid(
            "/max_cloud",
            "range",
            format!("{cloud} is not a percentage (0–100)"),
        ));
    }
    let limit = filters.limit.unwrap_or(STAC_PAGE_SIZE);
    if !(1..=STAC_PAGE_SIZE).contains(&limit) {
        return Err(invalid(
            "/limit",
            "range",
            format!("limit {limit} is outside 1–{STAC_PAGE_SIZE}"),
        ));
    }
    let mut search = ItemSearch::new(&collection.collection_id, area.bounds);
    search.datetime = filters.datetime.clone().map(|d| d.trim().to_string());
    search.limit = limit;
    let mut client = StacClient::new(&endpoint.service_url, collection.mode, fetch);
    let traversal = client
        .search_pages(&search, true)
        .map_err(ServiceFault::into_describe_error)?;
    let mut candidates = Vec::with_capacity(traversal.items.len());
    let mut seen = BTreeSet::new();
    for item in &traversal.items {
        let mut candidate = match scene_candidate(item, collection) {
            Ok(c) => c,
            Err(_) if collection.asset_host == carto_catalog::LANDSAT_HOST => SceneCandidate {
                item_id: text(item.get("id"))
                    .filter(|id| landsat::valid_id(id))
                    .unwrap_or_else(|| "(unsupported scene)".into()),
                landsat: None,
                collection: collection.collection_id.clone(),
                datetime: None,
                cloud_cover: None,
                bbox: None,
                covers_area: false,
                epsg: None,
                thumbnail: None,
                coverage: None,
                assets: vec![],
                problem: Some(AssetSelectionError::UnverifiedLandsat.to_string()),
            },
            Err(e) => SceneCandidate {
                landsat: None,
                item_id: text(item.get("id")).unwrap_or_default(),
                collection: collection.collection_id.clone(),
                datetime: item.get("properties").and_then(|p| text(p.get("datetime"))),
                cloud_cover: None,
                bbox: bbox_of(item.get("bbox")),
                covers_area: false,
                epsg: item_epsg(item),
                thumbnail: None,
                coverage: None,
                assets: Vec::new(),
                problem: Some(e.to_string()),
            },
        };
        candidate.covers_area = candidate.bbox.is_some_and(|b| b.contains(&area.bounds));
        if let Some(scene) = &candidate.landsat
            && !landsat::overlaps(scene, &area.bounds)
        {
            candidate.problem =
                Some("The Landsat scene footprint misses the requested area.".into());
        }
        // With a cloud limit, a scene above it or without a cloud cover is
        // left out, as the job's own search leaves it out: the picker never
        // offers a scene a filter-only plan would not use.
        if let Some(max) = filters.max_cloud
            && candidate.cloud_cover.is_none_or(|cloud| cloud > max)
        {
            continue;
        }
        // The thumbnail is shown only from a host the dataset's network
        // disclosure names (the API's or the band host); any other is
        // dropped rather than contacted.
        if let Some(thumbnail) = &candidate.thumbnail
            && !thumbnail_host_disclosed(thumbnail, &endpoint.service_url, &collection.asset_host)
        {
            candidate.thumbnail = None;
        }
        if seen.insert(candidate.item_id.clone()) {
            candidates.push(candidate);
        }
    }
    let mut result = SceneSearch {
        search_id: String::new(),
        area_key: area_key(area),
        dataset_id: String::new(),
        searched_on: today.into(),
        request: SearchRequestRecord {
            collections: search.collections,
            bbox: search.bbox,
            datetime: search.datetime,
            limit: search.limit,
        },
        matched: traversal.matched,
        candidates,
        truncated: traversal.truncated,
        requests: client.requests,
    };
    result.search_id = crate::catalog_service::sha256_hex(&serde_json::to_vec(&result)?);
    Ok(result)
}

pub(crate) fn area_key(area: &Area) -> String {
    crate::catalog_service::sha256_hex(crate::catalog_area::clip_shape_wkt(area).as_bytes())
}

/// The generation separates even two identical search responses. Only
/// finish_scene_read can populate the RGB identities, never a serialized search.
#[derive(Clone)]
pub(crate) struct CachedSceneSearch {
    pub(crate) search: SceneSearch,
    pub(crate) generation: uuid::Uuid,
    pub(crate) previews: std::collections::BTreeMap<String, [String; 3]>,
}

/// A scene search checked and frozen under the lock: the dataset's
/// endpoint and the area, ready to run off the lock ([`PreparedSceneSearch::run`]).
#[derive(Debug, Clone)]
pub struct PreparedSceneSearch {
    pub dataset_id: String,
    pub endpoint: ServiceEndpoint,
    pub area: Area,
    pub filters: SceneFilters,
}

impl PreparedSceneSearch {
    /// The destination a search contacts: the API's authority.
    pub fn destination(&self) -> String {
        authority_of(&self.endpoint.service_url)
    }

    /// Run the search off the lock.
    pub fn run(
        &self,
        limits: &AcquisitionLimits,
        cancel: &AtomicBool,
    ) -> Result<SceneSearch, SessionError> {
        let mut search = stac_search(&self.endpoint, &self.area, &self.filters, limits, cancel)?;
        search.dataset_id = self.dataset_id.clone();
        Ok(search)
    }
}

impl crate::Session {
    /// Check `request` and freeze its area, under the lock and sending
    /// nothing: what [`catalog_stac_search`](Self::catalog_stac_search) runs,
    /// and what the app runs off the lock.
    pub fn prepare_scene_search(
        &self,
        request: carto_catalog::SceneSearchRequest,
    ) -> Result<PreparedSceneSearch, SessionError> {
        let Some(descriptor) = self.catalog().describe(&request.dataset_id) else {
            return Err(invalid(
                "/dataset_id",
                "missing_target",
                format!(
                    "no catalog dataset {}; describe its STAC service first",
                    request.dataset_id
                ),
            ));
        };
        let Some(endpoint) = descriptor
            .service
            .as_ref()
            .filter(|e| e.stac.is_some())
            .cloned()
        else {
            return Err(invalid(
                "/dataset_id",
                "unsupported",
                format!("{} is not a STAC imagery dataset", request.dataset_id),
            ));
        };
        let area = match self.freeze_area(request.area.clone())? {
            crate::catalog::Frozen::Area(area) => area,
            crate::catalog::Frozen::Unsupported { reason, .. } => {
                return Err(invalid("/area", "range", reason));
            }
        };
        let filters = SceneFilters {
            datetime: request.datetime.clone(),
            max_cloud: request.max_cloud,
            limit: request.limit,
        };
        if let Some(datetime) = &filters.datetime {
            validate_datetime(datetime).map_err(|e| invalid("/datetime", "format", e))?;
        }
        Ok(PreparedSceneSearch {
            dataset_id: request.dataset_id,
            endpoint,
            area,
            filters,
        })
    }

    /// Keep `search` as the dataset's latest (a later plan naming its
    /// scenes pins their identity from it). Short, under the lock; nothing
    /// reaches the document.
    pub fn catalog_add_scene_search(&mut self, mut search: SceneSearch) {
        // A serializable metadata result cannot attest to a local mask read.
        // Only finish_scene_read can establish coverage for this generation.
        for candidate in &mut search.candidates {
            candidate.coverage = None;
        }
        self.scene_searches.insert(
            search.dataset_id.clone(),
            CachedSceneSearch {
                search,
                generation: uuid::Uuid::new_v4(),
                previews: Default::default(),
            },
        );
    }

    /// Search a STAC dataset's scenes for the area, inline: what
    /// `carto catalog stac search` and `catalog.stac.query` run. The engine
    /// lock is held across the requests; the app searches off the lock
    /// ([`prepare_scene_search`](Self::prepare_scene_search), then
    /// [`PreparedSceneSearch::run`]).
    pub fn catalog_stac_search(
        &mut self,
        request: carto_catalog::SceneSearchRequest,
    ) -> Result<SceneSearch, SessionError> {
        let prepared = self.prepare_scene_search(request)?;
        let search = prepared.run(&AcquisitionLimits::default(), &AtomicBool::new(false))?;
        self.catalog_add_scene_search(search.clone());
        Ok(search)
    }

    /// Cached review only. Unknown masks are never inferred from
    /// scene-wide eo:cloud_cover. Do not send provider titles or links.
    pub fn catalog_scene_evidence(&self, offset: u32) -> carto_catalog::SceneEvidencePage {
        self.catalog_scene_evidence_for(offset, false)
    }

    /// Local review only. A missing Landsat search can never fall back to
    /// another collection. Share the destination, never account identifiers.
    pub fn catalog_scene_evidence_for(
        &self,
        offset: u32,
        landsat: bool,
    ) -> carto_catalog::SceneEvidencePage {
        use carto_catalog::{
            LANDSAT_DATASET, LANDSAT_HOST, LANDSAT_PROFILE, SENTINEL_C1_DATASET, SceneEvidence,
            SceneEvidencePage,
        };
        let dataset = if landsat {
            LANDSAT_DATASET
        } else {
            SENTINEL_C1_DATASET
        };
        let guidance = if self.connected_profile_for(LANDSAT_PROFILE).is_some() {
            "A connection exists. Its access has not been tested."
        } else {
            "No Landsat AWS credential. Connect an eligible AWS account in Catalog."
        };
        let approval = format!(
            "Landsat 8/9 · {LANDSAT_HOST} · {guidance} AWS Requester Pays bills requests and transfer. Footprint gives the scene bounding box. Verify the image outline, season and year. Only the user can approve the named payer and start Add. No paid previews."
        );
        let Some(search) = self.scene_searches.get(dataset).map(|c| &c.search) else {
            if landsat {
                return SceneEvidencePage {
                    area_key: None,
                    date_filter: None,
                    scenes: vec![],
                    next: None,
                    incomplete: true,
                    guidance: format!(
                        "No Landsat search. Ask the user to review the dates and choose Find Scenes. {approval}"
                    ),
                };
            }
            return SceneEvidencePage{area_key:None,date_filter:None,scenes:vec![],next:None,incomplete:true,
                guidance:"No reviewed Collection 1 search. Confirm the trail or view and the year, then use Find Scenes. Only the user can approve pixel reads.".into()};
        };
        let scenes = search
            .candidates
            .iter()
            .skip(offset as usize)
            .take(8)
            .map(|c| {
                let evidence = c
                    .coverage
                    .as_ref()
                    .filter(|e| e.area_key == search.area_key && e.scene_id == c.item_id);
                SceneEvidence {
                    footprint: c.bbox,
                    item_id: c.item_id.clone(),
                    datetime: c.datetime.clone(),
                    global_cloud_percent: c.cloud_cover,
                    local_clear_percent: evidence.and_then(|e| e.clear_percent),
                    observed_cells: evidence.map(|e| e.observed),
                    area_cells: evidence.map(|e| e.inside),
                    mask_available: c.assets.iter().any(|a| a.key == "scl" && a.role == "info"),
                    usable: c.problem.is_none(),
                }
            })
            .collect::<Vec<_>>();
        let end = offset.saturating_add(scenes.len() as u32);
        SceneEvidencePage {
            area_key: Some(search.area_key.clone()),
            date_filter: search.request.datetime.clone(),
            scenes,
            incomplete: search.truncated.is_some(),
            next: ((end as usize) < search.candidates.len()).then_some(end),
            guidance: if landsat {
                approval
            } else {
                "Only the last reviewed footprint and dates are covered. Confirm they match. Local percentages use SCL classes 4–6. Null is unknown. Ask the user to choose Check Mask for any missing evidence. Add remains a separate user action.".into()
            },
        }
    }

    /// The scene identity a STAC plan's explicit scenes pin: each from the
    /// dataset's latest search, `None` when one is not in it (the job then
    /// reads the item and records what it finds).
    pub(crate) fn scene_selection(
        &self,
        dataset_id: &str,
        scenes: &[String],
        area: &Area,
    ) -> Option<carto_catalog::ImagerySelection> {
        let cached = self.scene_searches.get(dataset_id)?;
        let search = &cached.search;
        let records = scenes
            .iter()
            .map(|id| {
                let c = search.candidates.iter().find(|c| &c.item_id == id)?;
                if dataset_id == carto_catalog::LANDSAT_DATASET
                    && (c.landsat.is_none() || c.problem.is_some())
                {
                    return None;
                }
                Some(carto_catalog::SceneRecord {
                    landsat: c.landsat.clone(),
                    item_id: c.item_id.clone(),
                    collection: c.collection.clone(),
                    datetime: c.datetime.clone(),
                    cloud_cover: c.cloud_cover,
                    processing_level: None,
                    epsg: c.epsg,
                    coverage: c.coverage.clone().filter(|r| r.area_key == area_key(area)),
                    assets: c.assets.clone(),
                })
            })
            .collect::<Option<Vec<_>>>()?;
        let mut preview_keys = std::collections::BTreeMap::new();
        if !cached.previews.is_empty() && search.area_key == area_key(area) {
            for id in scenes {
                if let Some(keys) = cached.previews.get(id) {
                    preview_keys.insert(id.clone(), keys.clone());
                }
            }
        }
        Some(carto_catalog::ImagerySelection {
            scenes: records,
            preview_keys,
        })
    }

    /// A saved plan can claim a preview or mask read, but cannot establish one.
    /// A matching fresh read restores the same identities for Resume. Reject a
    /// removed RGB key too, including a mosaic with some unreviewed scenes.
    pub(crate) fn check_scene_previews(
        &self,
        plan: &carto_catalog::AcquisitionPlan,
    ) -> Result<(), SessionError> {
        let Some(imagery) = plan
            .service_options
            .as_ref()
            .and_then(|o| o.imagery.as_ref())
        else {
            return Ok(());
        };
        let claimed = imagery
            .selection
            .as_ref()
            .is_some_and(|s| !s.preview_keys.is_empty());
        let mask_claimed = imagery
            .selection
            .as_ref()
            .is_some_and(|s| s.scenes.iter().any(|scene| scene.coverage.is_some()));
        let reviewed = self
            .scene_searches
            .get(&plan.dataset_id)
            .is_some_and(|cache| {
                imagery
                    .scenes
                    .iter()
                    .any(|id| cache.previews.contains_key(id))
                    && cache.search.area_key == area_key(&plan.area)
            });
        if !claimed && !reviewed && !mask_claimed {
            return Ok(());
        }
        if reviewed != claimed
            || self.scene_selection(&plan.dataset_id, &imagery.scenes, &plan.area)
                != imagery.selection
        {
            return Err(invalid(
                "/service_options/imagery/selection",
                "stale",
                if mask_claimed {
                    "The scene evidence changed or expired. Find scenes, use Check Mask and review the plan again."
                } else {
                    "The RGB preview changed or expired. Find scenes, preview the chosen bands and review the plan again."
                },
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "stac_tests.rs"]
pub(crate) mod tests;
