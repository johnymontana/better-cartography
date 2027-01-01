//! A bounded account-local public directory. Only an explicit, host-authored
//! search can contact a portal. Cached lookup and saving an inspected
//! distribution require no URL, provider credential or document access.
use crate::catalog_service::{invalid, sha256_hex};
use crate::{FileCredentialStore, SessionError};
use carto_catalog::directory::*;
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
mod feeds;
mod metadata;

const FRESH: u64 = 24 * 3600;
const CACHE_BYTES: u64 = 8 * 1024 * 1024;
const REQUEST_BYTES: usize = 4 * 1024 * 1024;
const MAX_RECORDS: usize = 512;
const MAX_SAVED: usize = 128;
const MAX_QUERIES: usize = 24;

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cache {
    records: Vec<PublicRecord>,
    pages: Vec<Continuation>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Continuation {
    key: String,
    next: u32,
    expires: u64,
    #[serde(default)]
    pages_read: u32,
    visited: Vec<String>,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn location() -> PathBuf {
    FileCredentialStore::default_path().with_file_name("public-catalog-v1.json")
}
fn storage() -> SessionError {
    SessionError::Other(
        "Public catalog cache unavailable. Check local storage and try again.".into(),
    )
}

fn read(path: &Path) -> Result<Cache, SessionError> {
    let f = match File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Cache::default()),
        Err(_) => return Err(storage()),
    };
    if !f
        .metadata()
        .is_ok_and(|m| m.is_file() && m.len() <= CACHE_BYTES)
    {
        return Err(storage());
    }
    let mut bytes = Vec::new();
    f.take(CACHE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| storage())?;
    if bytes.len() as u64 > CACHE_BYTES {
        return Err(storage());
    }
    let saved: Cache = serde_json::from_slice(&bytes).map_err(|_| storage())?;
    if saved.records.len() > MAX_RECORDS || saved.pages.len() > MAX_QUERIES {
        return Err(storage());
    }
    Ok(saved)
}

fn edit(
    path: &Path,
    modify: impl FnOnce(&mut Cache) -> Result<(), SessionError>,
) -> Result<(), SessionError> {
    let dir = path.parent().ok_or_else(storage)?;
    std::fs::create_dir_all(dir).map_err(|_| storage())?;
    let lock = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path.with_extension("lock"))
        .map_err(|_| storage())?;
    lock.try_lock()
        .map_err(|_| SessionError::Other("Public catalog is busy. Try again.".into()))?;
    let mut cache = read(path)?;
    modify(&mut cache)?;
    cache.records.sort_by_key(|r| {
        std::cmp::Reverse((r.distributions.iter().any(|d| d.saved), r.retrieved_at))
    });
    cache.records.truncate(MAX_RECORDS);
    let mut encoded = serde_json::to_vec(&cache)?;
    while encoded.len() as u64 > CACHE_BYTES {
        if cache
            .records
            .last()
            .is_none_or(|r| r.distributions.iter().any(|d| d.saved))
        {
            return Err(storage());
        }
        // Shrink in bounded batches, always retaining saved references.
        let pinned = cache
            .records
            .iter()
            .take_while(|r| r.distributions.iter().any(|d| d.saved))
            .count();
        cache
            .records
            .truncate(pinned.max(cache.records.len().saturating_sub(32)));
        encoded = serde_json::to_vec(&cache)?;
    }
    let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(|_| storage())?;
    tmp.write_all(&encoded)
        .and_then(|_| tmp.as_file().sync_all())
        .map_err(|_| storage())?;
    tmp.persist(path).map_err(|_| storage())?;
    Ok(())
}

fn key(q: &DirectoryQuery, p: Portal) -> String {
    sha256_hex(format!("{}\n{}\n{:?}", p.host(), q.terms, q.bounds).as_bytes())
}

fn cached(
    cache: &Cache,
    q: &DirectoryQuery,
    p: Portal,
    now: u64,
    offset: u32,
    saved: bool,
) -> PortalPage {
    let mut records = Vec::new();
    let mut total = 0;
    for r in &cache.records {
        if r.portal != p
            || (!saved && !r.matches(&q.terms))
            || (saved && !r.distributions.iter().any(|d| d.saved))
        {
            continue;
        }
        if total >= offset && records.len() < PAGE_SIZE {
            let mut r = r.clone();
            r.stale |= now < r.retrieved_at || now.saturating_sub(r.retrieved_at) >= FRESH;
            if saved {
                r.distributions.retain(|d| d.saved);
            }
            records.push(r);
        }
        total += 1;
    }
    let next = offset.saturating_add(records.len() as u32);
    let state = if records.is_empty() {
        DirectoryState::Empty
    } else if records.iter().any(|r| r.stale) {
        DirectoryState::Stale
    } else {
        DirectoryState::Cached
    };
    let message = (q.bounds.is_some() && !saved).then(|| {
        "Cached matches use text only. Bounds are applied only to an approved portal request."
            .into()
    });
    PortalPage {
        portal: p,
        host: p.host().to_owned(),
        state,
        records,
        total: Some(total as u64),
        next: (next < total).then_some(next),
        message,
    }
}

impl crate::Session {
    /// Freeze an explicit view locally even when no dataset is selected.
    /// Never substitute a worldwide box for an unsupported footprint.
    pub fn catalog_directory_view_bounds(
        &self,
        extent: crate::Bbox,
    ) -> Result<carto_catalog::GeographicBounds, SessionError> {
        match self.freeze_area(carto_catalog::AreaKind::CurrentView { extent })? {
            crate::catalog::Frozen::Area(area) => Ok(area.bounds),
            crate::catalog::Frozen::Unsupported { reason, .. } => {
                Err(invalid("/view_extent", "range", reason))
            }
        }
    }
}

/// Local-only lookup. Saved references constitute a separate review list.
pub fn lookup(
    query: &DirectoryQuery,
    offset: u32,
    saved: bool,
) -> Result<DirectoryPage, SessionError> {
    let q = query
        .reviewed()
        .map_err(|e| invalid("/query", "format", e))?;
    let cache = read(&location())?;
    let pages = q
        .portals
        .iter()
        .map(|&p| cached(&cache, &q, p, now(), offset, saved))
        .collect();
    Ok(DirectoryPage { query: q, pages })
}

fn mark(path: &Path, id: &str, saved: bool) -> Result<(), SessionError> {
    edit(path, |store| {
        let count = store
            .records
            .iter()
            .flat_map(|r| &r.distributions)
            .filter(|d| d.saved)
            .count();
        let Some(d) = store
            .records
            .iter_mut()
            .flat_map(|r| &mut r.distributions)
            .find(|d| d.id == id)
        else {
            return Err(invalid(
                "/distribution",
                "missing_target",
                "Inspect a current catalog result before saving.",
            ));
        };
        if saved && !d.saved && count >= MAX_SAVED {
            return Err(invalid(
                "/distribution",
                "limit",
                "Remove a saved distribution before saving another.",
            ));
        }
        d.saved = saved;
        Ok(())
    })
}

/// Store metadata only. No host link, token or file grant can be supplied.
pub fn save_distribution(id: &str, saved: bool) -> Result<(), SessionError> {
    mark(&location(), id, saved)
}

fn persist_page(
    cache: &mut Cache,
    q: &DirectoryQuery,
    page: &mut PortalPage,
    offset: u32,
    time: u64,
) -> Result<(), SessionError> {
    let hash = key(q, page.portal);
    let mut visited = Vec::new();
    let mut pages_read = 1;
    if offset != 0 {
        let Some(ticket) = cache
            .pages
            .iter()
            .find(|t| t.key == hash && t.next == offset && time < t.expires)
        else {
            return Err(invalid(
                "/page",
                "stale",
                "This search changed or expired. Search from the beginning.",
            ));
        };
        visited = ticket.visited.clone();
        pages_read = ticket.pages_read.saturating_add(1);
        let count = page.records.len();
        page.records.retain(|r| !visited.contains(&r.id));
        if count > 0 && page.records.is_empty() {
            page.next = None;
            page.state = DirectoryState::Partial;
            page.message =
                Some("The portal repeated a page. Refine the search before trying again.".into());
        }
    }
    for latest in &mut page.records {
        visited.push(latest.id.clone());
        if let Some(prior) = cache.records.iter_mut().find(|r| r.id == latest.id) {
            // A publisher can change a distribution's licence without
            // revising the dataset. Keep withdrawn bookmarks out of the
            // fresh response and flag the mixed cache record as stale.
            let mut withdrawn = Vec::new();
            for old in prior.distributions.iter().filter(|d| d.saved) {
                if let Some(d) = latest.distributions.iter_mut().find(|d| d.id == old.id) {
                    d.saved = true;
                } else {
                    withdrawn.push(old.clone());
                }
            }
            *prior = latest.clone();
            if !withdrawn.is_empty() {
                prior.stale = true;
                prior.distributions.extend(withdrawn);
            }
        } else {
            cache.records.push(latest.clone());
        }
    }
    cache.pages.retain(|t| t.key != hash && t.expires > time);
    if page.next.is_some() && pages_read >= PAGE_LIMIT {
        page.next = None;
        page.state = DirectoryState::Partial;
        page.message = Some("Truncated at the page limit. Review the cached results.".into());
    }
    if let Some(next) = page.next {
        if cache.pages.len() == MAX_QUERIES {
            cache.pages.remove(0);
        }
        cache.pages.push(Continuation {
            key: hash,
            next,
            expires: time + 900,
            pages_read,
            visited,
        });
    }
    Ok(())
}

fn search_at(
    path: &Path,
    query: &DirectoryQuery,
    offset: u32,
    cancel: &AtomicBool,
    fetch: impl Fn(&str) -> Result<Vec<u8>, &'static str> + Sync,
) -> Result<DirectoryPage, SessionError> {
    let q = query
        .reviewed()
        .map_err(|e| invalid("/query", "format", e))?;
    let time = now();
    let cache = read(path)?;
    if offset != 0
        && (q.portals.len() != 1
            || offset >= PAGE_LIMIT * PAGE_SIZE as u32
            || !cache
                .pages
                .iter()
                .any(|t| t.key == key(&q, q.portals[0]) && t.next == offset && time < t.expires))
    {
        return Err(invalid(
            "/page",
            "stale",
            "Only a current next page from the reviewed search may be requested.",
        ));
    }
    if cancel.load(Ordering::Acquire) {
        return Err(SessionError::Cancelled);
    }
    // At most three workers. One request per reviewed host per user action.
    // There are no eager child, asset, service, redirect or retry requests.
    let results = std::thread::scope(|scope| {
        let workers = q
            .portals
            .iter()
            .map(|&p| {
                scope.spawn({
                    let fetch = &fetch;
                    let q = &q;
                    move || {
                        let url = metadata::request(q, p, offset);
                        let body = fetch(url.as_str())?;
                        if body.len() > REQUEST_BYTES {
                            return Err("Metadata page too large. Narrow the search.");
                        }
                        metadata::parse(q, p, offset, &body, time)
                    }
                })
            })
            .collect::<Vec<_>>();
        workers
            .into_iter()
            .map(|w| {
                w.join()
                    .unwrap_or(Err("Portal unavailable. Retry this catalog."))
            })
            .collect::<Vec<_>>()
    });
    if cancel.load(Ordering::Acquire) {
        return Err(SessionError::Cancelled);
    }
    let mut pages = Vec::new();
    for (&p, result) in q.portals.iter().zip(results) {
        match result {
            Ok(page) => pages.push(page),
            Err(reason) => {
                let mut page = cached(&cache, &q, p, time, 0, false);
                page.state = if reason == feeds::UNSUPPORTED && page.records.is_empty() {
                    DirectoryState::Unsupported
                } else if page.records.is_empty() {
                    DirectoryState::Unavailable
                } else {
                    DirectoryState::Stale
                };
                for r in &mut page.records {
                    r.stale = true;
                }
                page.next = None;
                page.message = Some(reason.into());
                pages.push(page);
            }
        }
    }
    if pages.iter().any(|p| {
        !matches!(
            p.state,
            DirectoryState::Unavailable | DirectoryState::Stale | DirectoryState::Unsupported
        )
    }) {
        edit(path, |cache| {
            if cancel.load(Ordering::Acquire) {
                return Err(SessionError::Cancelled);
            }
            for page in &mut pages {
                if !matches!(
                    page.state,
                    DirectoryState::Unavailable
                        | DirectoryState::Stale
                        | DirectoryState::Unsupported
                ) {
                    persist_page(cache, &q, page, offset, time)?;
                }
            }
            Ok(())
        })?;
    }
    Ok(DirectoryPage { query: q, pages })
}

/// Explicit host contact only. The Assistant adapter has access to lookup
/// alone. Reject even a same-origin redirect, since it can add query terms.
pub fn search_online(
    query: &DirectoryQuery,
    offset: u32,
    cancel: &AtomicBool,
) -> Result<DirectoryPage, SessionError> {
    use carto_data::http::{HttpRequest, fetch_one};
    search_at(&location(), query, offset, cancel, |url| {
        let r = fetch_one(
            &HttpRequest {
                url,
                range: None,
                if_match: None,
                bearer: None,
                limit: REQUEST_BYTES,
                timeout: Duration::from_secs(12),
            },
            cancel,
        )
        .map_err(|_| "Portal unavailable or response exceeded 4 MiB. Retry this catalog.")?;
        match r.status {
            200 => {
                for p in [Portal::OgcRecords, Portal::Dcat] {
                    if url.starts_with(&format!("https://{}/", p.host())) {
                        feeds::check_media(p, r.header("content-type"))?;
                    }
                }
                Ok(r.bytes)
            }
            429 => Err("Rate limit reached. Wait before retrying this catalog."),
            300..=399 => Err("The portal redirected the request. No second host was contacted."),
            _ => Err("The portal did not return records. Retry this catalog later."),
        }
    })
}

/// The isolated Mac host exercises the normal request builder, parser and
/// cache. Only the fixture port can vary. Never fall back to a public host.
#[cfg(feature = "test-support")]
pub fn search_online_smoke(
    query: &DirectoryQuery,
    offset: u32,
    cancel: &AtomicBool,
) -> Result<DirectoryPage, SessionError> {
    use carto_data::http::{HttpRequest, fetch_one};
    let unavailable = || SessionError::Other("Expected the isolated CKAN fixture.".into());
    if query.portals != [Portal::Canada]
        || query.terms != "Tetons places"
        || offset != 0
        || ["http_proxy", "all_proxy", "ALL_PROXY"]
            .iter()
            .any(|name| std::env::var_os(name).is_some_and(|s| !s.is_empty()))
    {
        return Err(unavailable());
    }
    let path = location();
    let root = path
        .parent()
        .filter(|dir| dir.ends_with("source-test"))
        .and_then(Path::parent)
        .ok_or_else(unavailable)?;
    let mut address = String::new();
    File::open(root.join("ogc-address"))
        .and_then(|file| file.take(64).read_to_string(&mut address))
        .map_err(|_| unavailable())?;
    let port = address
        .strip_prefix("http://127.0.0.1:")
        .and_then(|s| s.strip_suffix("/ogc"))
        .and_then(|s| s.parse::<std::num::NonZeroU16>().ok())
        .ok_or_else(unavailable)?;
    search_at(&path, query, offset, cancel, |url| {
        let path = url
            .strip_prefix("https://open.canada.ca/")
            .ok_or("Unexpected fixture portal.")?;
        let response = fetch_one(
            &HttpRequest {
                url: &format!("http://127.0.0.1:{port}/{path}"),
                range: None,
                if_match: None,
                bearer: None,
                limit: REQUEST_BYTES,
                timeout: Duration::from_secs(12),
            },
            cancel,
        )
        .map_err(|_| "CKAN fixture unavailable.")?;
        (response.status == 200)
            .then_some(response.bytes)
            .ok_or("Unexpected CKAN fixture request.")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Mutex;

    fn query() -> DirectoryQuery {
        DirectoryQuery {
            terms: "trails".into(),
            portals: vec![Portal::Canada, Portal::Arcgis, Portal::EarthSearch],
            bounds: None,
        }
    }

    fn canada() -> Vec<u8> {
        serde_json::to_vec(&json!({"success":true,"result":{"count":336,"results":[{
            "id":"2ee0fda2-c38b-48d3-9159-dc5b8605383f","title":"Trails in Alberta","organization":{"title":"Alberta"},
            "metadata_modified":"2026-09-16T13:31:07.266662","license_title":"Open Government Licence - Alberta",
            "resources":[
                {"id":"html","format":"HTML","url":"https://web.example.ca/page"},
                {"id":"a","format":"ESRI REST","url":"https://example.ca/services/Trails/MapServer/0?token=never-echo"},
                {"id":"a","format":"ESRI REST","url":"https://mirror.example.ca/services/Trails/MapServer/0"},
                {"id":"f","format":"SHP","url":"https://downloads.example.ca/a.zip"}
            ]}]}})).unwrap()
    }
    #[test]
    fn directory_replays_portals_in_isolation_and_never_follows_assets() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cache.json");
        let log = Mutex::new(Vec::new());
        let mut q = query();
        let cancel = AtomicBool::new(false);
        let page=search_at(&path,&q,0,&cancel,|url|{
            log.lock().unwrap().push(url.to_string());
            if url.starts_with("https://open.canada.ca/"){return Ok(canada())}
            if url.starts_with("https://www.arcgis.com/"){return Err("Unavailable. Retry the portal.")}
            let items=(0..400).map(|i|json!({"id":format!("child-{i}"),"title":if i==311 {"Trails"}else{"Other"},
                 "links":[{"rel":"item","href":"https://third.invalid/?token=never-echo"}]})).collect::<Vec<_>>();
            Ok(serde_json::to_vec(&json!({"collections":items,"links":[{"rel":"next","href":"https://leak.invalid/?offset=12"}]})).unwrap())
        }).unwrap();
        let mut requests = log.into_inner().unwrap();
        requests.sort();
        assert_eq!(
            requests,
            [
                "https://earth-search.aws.element84.com/v1/collections?limit=12",
                "https://open.canada.ca/data/api/3/action/package_search?q=trails&rows=12&start=0",
                "https://www.arcgis.com/sharing/rest/search?f=json&q=trails&num=12&start=1"
            ]
        );
        let [ca, arc, stac] = page.pages.as_slice() else {
            panic!()
        };
        assert_eq!(ca.total, Some(336));
        let d = &ca.records[0].distributions;
        assert_eq!(d.len(), 3);
        assert_eq!(d[0].format, "MapServer");
        assert_eq!(d[0].hosts, ["example.ca", "mirror.example.ca"]);
        assert_eq!(d[2].kind, DistributionKind::Web);
        assert_eq!(arc.state, DirectoryState::Unavailable);
        assert_eq!(stac.state, DirectoryState::Partial);
        assert_eq!(stac.records[0].publisher_id, "child-311");
        assert!(stac.next.is_none());
        let wire = std::fs::read_to_string(&path).unwrap();
        for forbidden in ["never-echo", "https:", "third.invalid", "leak.invalid"] {
            assert!(!wire.contains(forbidden));
        }
        mark(&path, &d[0].id, true).unwrap();
        assert!(mark(&path, "not-returned", true).is_err());
        let saved = cached(
            &read(&path).unwrap(),
            &q,
            Portal::Canada,
            now() + FRESH + 1,
            0,
            true,
        );
        assert_eq!(saved.state, DirectoryState::Stale);
        assert!(saved.records[0].distributions[0].saved);
        q.portals = vec![Portal::Canada];
        let retry = search_at(&path, &q, 0, &cancel, |_| Err("Try again.")).unwrap();
        assert_eq!(retry.pages[0].state, DirectoryState::Stale);
        assert_eq!(retry.pages[0].records.len(), 1);
    }

    #[test]
    fn directory_requires_current_forward_pages_and_exact_coarse_disclosure() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cache.json");
        let mut q = query();
        q.portals = vec![Portal::Arcgis];
        q.bounds = Some(carto_catalog::GeographicBounds {
            west: -105.3,
            south: 40.,
            east: -105.28,
            north: 40.02,
        });
        let cancel = AtomicBool::new(false);
        let fetch = |url: &str| {
            assert!(url.ends_with("&bbox=-106%2C40%2C-105%2C41"), "{url}");
            let start = if url.contains("&start=1&") {
                2
            } else {
                assert!(url.contains("&start=2&"));
                3
            };
            Ok(serde_json::to_vec(&json!({"total":3,"nextStart":start,"results":[{
                "id":"0969eb1cbb2f4a1d861ee58fff587cc2","title":"<script>fetch('never-echo')</script>","owner":"USFSEnterpriseContent",
                "type":"Feature Service","modified":1661465423000u64,"url":"https://apps.fs.usda.gov/arcx/rest/services/EDW/T/MapServer/0"
            }]})).unwrap())
        };
        assert!(search_at(&path, &q, 1, &cancel, |_| panic!()).is_err());
        let first = search_at(&path, &q, 0, &cancel, fetch).unwrap();
        assert_eq!(first.pages[0].next, Some(1));
        assert!(
            !serde_json::to_string(&first)
                .unwrap()
                .contains("never-echo")
        );
        assert_eq!(
            first.pages[0].records[0].distributions[0].format,
            "MapServer"
        );
        let mut changed = q.clone();
        changed.terms = "roads".into();
        assert!(search_at(&path, &changed, 1, &cancel, |_| panic!()).is_err());
        let repeated = search_at(&path, &q, 1, &cancel, fetch).unwrap();
        assert_eq!(repeated.pages[0].state, DirectoryState::Partial);
        assert!(repeated.pages[0].next.is_none());
        cancel.store(true, Ordering::Release);
        assert!(matches!(
            search_at(&path, &q, 0, &cancel, |_| panic!()),
            Err(SessionError::Cancelled)
        ));
    }

    #[test]
    fn directory_two_pages_match_the_native_cache_and_stop_at_the_end() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cache.json");
        let native: Cache = serde_json::from_str(include_str!(
            "../../../../testdata/catalog-directory/public-catalog-v1.json"
        ))
        .unwrap();
        let mut q = query();
        q.portals = vec![Portal::Arcgis];
        let cancel = AtomicBool::new(false);
        let log = Mutex::new(Vec::new());
        let fetch = |url: &str| {
            log.lock().unwrap().push(url.to_owned());
            let first = url.ends_with("&start=1");
            let id = if first {
                "0969eb1cbb2f4a1d861ee58fff587cc2"
            } else {
                "second"
            };
            Ok(serde_json::to_vec(&json!({
                "total":2, "nextStart": if first { 2 } else { -1 },
                "results":[{"id":id,"title":"National Forest System Trails",
                    "owner":"USFSEnterpriseContent","type":"Feature Service",
                    "modified":1661465423000u64,
                    "url":"https://apps.fs.usda.gov/arcx/rest/services/EDW/T/MapServer/0"}]
            }))
            .unwrap())
        };
        let one = search_at(&path, &q, 0, &cancel, fetch).unwrap();
        assert_eq!(log.lock().unwrap().len(), 1);
        let mut record = one.pages[0].records[0].clone();
        record.retrieved_at = native.records[1].retrieved_at;
        assert_eq!(record, native.records[1]);
        let two = search_at(&path, &q, one.pages[0].next.unwrap(), &cancel, fetch).unwrap();
        assert_eq!(two.pages[0].records[0].publisher_id, "second");
        assert!(two.pages[0].next.is_none());
        assert!(search_at(&path, &q, 1, &cancel, |_| panic!()).is_err());
        assert_eq!(
            *log.lock().unwrap(),
            [
                "https://www.arcgis.com/sharing/rest/search?f=json&q=trails&num=12&start=1",
                "https://www.arcgis.com/sharing/rest/search?f=json&q=trails&num=12&start=2"
            ]
        );
        q.portals = vec![Portal::Canada];
        let ca = search_at(&path, &q, 0, &cancel, |_| Ok(canada())).unwrap();
        assert_eq!(
            ca.pages[0].records[0].distributions[0].id,
            native.records[0].distributions[0].id
        );
        edit(&path, |cache| {
            cache.pages[0].expires = 0;
            Ok(())
        })
        .unwrap();
        assert!(search_at(&path, &q, 1, &cancel, |_| panic!()).is_err());
    }

    #[test]
    fn directory_stac_continuation_rebuilds_the_reviewed_request() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cache.json");
        let mut q = query();
        q.portals = vec![Portal::EarthSearch];
        let cancel = AtomicBool::new(false);
        let first = search_at(&path, &q, 0, &cancel, |_| {
            Ok(serde_json::to_vec(&json!({"collections":[{"id":"clouds"}],
                "links":[{"rel":"next","href":"?offset=1&limit=12"}]}))
            .unwrap())
        })
        .unwrap();
        assert_eq!(first.pages[0].state, DirectoryState::Empty);
        assert_eq!(first.pages[0].next, Some(1));
        let second = search_at(&path, &q, 1, &cancel, |url| {
            assert_eq!(
                url,
                "https://earth-search.aws.element84.com/v1/collections?limit=12&offset=1"
            );
            Ok(serde_json::to_vec(&json!({"collections":[{"id":"trails"}]})).unwrap())
        })
        .unwrap();
        assert_eq!(second.pages[0].records[0].publisher_id, "trails");
        assert!(second.pages[0].next.is_none());
    }
}
