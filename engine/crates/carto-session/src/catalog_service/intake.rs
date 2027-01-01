//! Add Source (#1146). A list is a bounded, read-only inspection, not
//! permission to sample every dataset or a replacement for the catalog.
use super::*;
use carto_catalog::{ListedCollection, ServiceInspection};
use std::collections::HashSet;

const MAX_PAGES: usize = 8;
const MAX_LISTED: usize = 512;
const MAX_REQUESTS: usize = 64;
const BODY_BUDGET: usize = 16 * 1024 * 1024;

#[derive(Default)]
pub(crate) struct Index {
    pub(crate) pending: Vec<ListedCollection>,
    pub(crate) incomplete: Vec<String>,
    seen: HashSet<String>,
}

// Inspect a path as data. Reject ambiguous nested escapes and obvious
// credential markers before requesting or presenting publisher-controlled IDs.
pub(crate) fn public_path(path: &str) -> bool {
    // Keep the same malformed-escape and secret checks as saved evidence.
    if private_path(path) {
        return false;
    }
    let decoded = url::form_urlencoded::parse(path.as_bytes())
        .flat_map(|(a, b)| [a, b])
        .map(|v| v.into_owned())
        .collect::<Vec<_>>()
        .join(" ");
    // A credential name may follow an escaped slash. Match whole path
    // tokens so that names such as "monkey" and "signals" remain usable.
    if decoded.contains('%')
        || decoded.chars().any(char::is_control)
        || decoded
            .split(|ch: char| !ch.is_ascii_alphanumeric())
            .any(|token| {
                ["key", "sig", "auth", "pwd", "authorization", "credential"]
                    .iter()
                    .any(|name| token.eq_ignore_ascii_case(name))
            })
    {
        return false;
    }
    let key: String = decoded
        .to_ascii_lowercase()
        .chars()
        .filter(|c| !matches!(c, '-' | '_' | ' '))
        .collect();
    ![
        "token",
        "secret",
        "password",
        "apikey",
        "accesskey",
        "signature",
        "bearer",
    ]
    .iter()
    .any(|part| key.contains(part))
}

/// Licence links are evidence only. Keep public relative paths verbatim so
/// a change of advertised terms also changes the OGC edition. Never resolve
/// them into a request, guess a host or retain query and fragment secrets.
pub(crate) fn licence_href(href: &str) -> Option<String> {
    let raw = href.split(['?', '#']).next()?;
    if raw.is_empty()
        || raw.contains('\\')
        || raw.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return None;
    }
    let Some((scheme, rest)) = raw.split_once("://") else {
        // A path cannot introduce an authority, user info, scheme or
        // escaped separator, including after percent decoding.
        if raw.contains("//") || !public_path(raw) {
            return None;
        }
        for part in raw.split('/') {
            let segment = percent_encoding::percent_decode_str(part)
                .decode_utf8()
                .ok()?;
            if segment.contains([':', '@', '/', '\\', '?', '#'])
                || segment.trim() != segment.as_ref()
            {
                return None;
            }
        }
        return Some(raw.to_owned());
    };
    if !(scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http"))
        || rest.starts_with('/')
    {
        return None;
    }
    let mut url = url::Url::parse(raw).ok()?;
    if !public_path(url.path()) {
        return None;
    }
    url.set_username("").ok()?;
    url.set_password(None).ok()?;
    (!private_path(url.as_str())).then(|| url.into())
}

fn usable(name: &str) -> bool {
    !name.trim().is_empty()
        && name.len() <= 512
        && public_path(name)
        && !matches!(name, "." | "..")
        && !name.chars().any(char::is_control)
}

impl Index {
    pub(crate) fn partial(&mut self, reason: &str) {
        if !self.incomplete.iter().any(|s| s == reason) {
            self.incomplete.push(reason.to_owned());
        }
    }

    pub(crate) fn list(&mut self, name: String, title: Option<String>) {
        if !usable(&name) || self.seen.contains(&name) {
            self.partial("Some collection identifiers were missing, repeated or invalid.");
        } else if self.pending.len() == MAX_LISTED {
            self.partial(
                "Showing the first 512 collections. Enter a collection URL to inspect another.",
            );
        } else {
            self.seen.insert(name.clone());
            self.pending.push(ListedCollection { name, title });
        }
    }
}

/// Only follow a numeric continuation on the same collections endpoint.
/// Never forward opaque tokens, credentials or arbitrary advertised URLs.
fn next_page(base: &str, next: &str) -> Option<String> {
    let original = url::Url::parse(base).ok()?;
    let url = original.join(next).ok()?;
    if url.origin() != original.origin()
        || url.path() != original.path()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || url.as_str().len() > 2048
    {
        return None;
    }
    let mut keys = HashSet::new();
    for (key, value) in url.query_pairs() {
        match key.as_ref() {
            "f" if value == "json" => {}
            "offset" | "limit" | "startIndex" | "page" if value.parse::<u32>().is_ok() => {}
            _ => return None,
        }
        if !keys.insert(key) {
            return None;
        }
    }
    keys.iter()
        .any(|k| matches!(k.as_ref(), "offset" | "startIndex" | "page"))
        .then(|| url.into())
}

pub(crate) fn collections(
    base: &str,
    fetch: &mut Fetch<'_>,
    index: &mut Index,
) -> Result<Vec<OgcCollection>, ServiceFault> {
    let endpoint = ogc_url(base, "/collections");
    let mut page = endpoint.clone();
    let mut visited = HashSet::new();
    let mut rows = Vec::new();
    // A service may advertise the total only on the first page.
    let mut matched = None;
    loop {
        if visited.len() >= MAX_PAGES || rows.len() >= MAX_LISTED || !visited.insert(page.clone()) {
            index.partial(
                "Collection listing reached its limit or repeated a page. Use a collection URL.",
            );
            break;
        }
        let object = match fetch_json(fetch, &page, CAPABILITIES_LIMIT) {
            Ok((o, _, _)) => o,
            Err(ServiceFault::Session(SessionError::Cancelled)) => {
                return Err(SessionError::Cancelled.into());
            }
            Err(e) if rows.is_empty() => return Err(e),
            Err(_) => {
                index.partial(
                    "A later page could not be read. Check the service and inspect again.",
                );
                break;
            }
        };
        let entries = ogc_collections(&object);
        if object
            .get("collections")
            .and_then(|v| v.as_array())
            .map(Vec::len)
            != Some(entries.len())
        {
            index.partial("A page was missing a collection list or a collection ID.");
        }
        if let Some(total) = object.get("numberMatched") {
            match total.as_u64() {
                None => index.partial("The service reported an invalid collection count."),
                Some(n) if matched.is_some_and(|prior| prior != n) => {
                    index.partial("The collection count changed between pages. Inspect again.");
                }
                Some(n) => matched = Some(n),
            }
        }
        if object
            .get("numberReturned")
            .is_some_and(|n| n.as_u64() != Some(entries.len() as u64))
        {
            index.partial("A page did not contain the reported number of collections.");
        }
        let room = MAX_LISTED - rows.len();
        if entries.len() > room {
            index.partial("Showing the first 512 collections. Use a more specific address.");
        }
        rows.extend(entries.into_iter().take(room));
        let Some(link) = object
            .get("links")
            .and_then(|v| v.as_array())
            .and_then(|links| links.iter().find(|l| l["rel"] == "next"))
        else {
            if matched.is_some_and(|n| n != rows.len() as u64) {
                index.partial(
                    "The listing did not match the reported collection count. Inspect again.",
                );
            }
            break;
        };
        let Some(url) = link["href"]
            .as_str()
            .and_then(|v| next_page(&endpoint, v))
            .filter(|_| link.get("method").is_none_or(|v| v == "GET"))
        else {
            index.partial("The next page needs a different address or unsupported parameters. Review it separately.");
            break;
        };
        page = url;
    }
    Ok(rows)
}

/// Host-authored inspection after the user confirms contact. No document,
/// session, credentials, file grants or catalog mutation are involved.
pub fn inspect_service(
    url: &str,
    collection: Option<&str>,
    limits: &AcquisitionLimits,
    cancel: &AtomicBool,
) -> Result<ServiceInspection, SessionError> {
    if url.len() > 4096 || collection.is_some_and(|s| !usable(s)) {
        return Err(invalid(
            "/url",
            "format",
            "Enter a shorter address and a valid collection ID.",
        ));
    }
    let (mut base, named) = service_target(url)?;
    if !url::Url::parse(&base).is_ok_and(|u| public_path(u.path())) {
        return Err(invalid(
            "/url",
            "credentials",
            "Use a public service address without embedded credentials.",
        ));
    }
    if let Some(root) = base.strip_suffix("/collections") {
        base = root.to_string();
    }
    if named
        .as_deref()
        .is_some_and(|s| !usable(s) || collection.is_some_and(|v| v != s))
    {
        return Err(invalid(
            "/collection",
            "mismatch",
            "Review the collection named by this address.",
        ));
    }
    let only = collection.or(named.as_deref());
    let mut bytes = BODY_BUDGET;
    let mut requests = 0;
    let mut index = Index::default();
    let origin = url::Url::parse(&base)
        .map_err(|_| invalid("/url", "format", "Check the service address."))?
        .origin();
    let mut fetch = |at: &str, limit: usize| {
        if cancel.load(std::sync::atomic::Ordering::Acquire) {
            return Err(SessionError::Cancelled);
        }
        if !url::Url::parse(at).is_ok_and(|u| {
            u.origin() == origin
                && public_path(u.path())
                && u.username().is_empty()
                && u.password().is_none()
                && u.fragment().is_none()
        }) {
            return Err(invalid(
                "/url",
                "origin",
                "Review the new service origin before contacting it.",
            ));
        }
        if bytes == 0 || requests >= MAX_REQUESTS {
            return Err(invalid(
                "/url",
                "limit",
                "Inspection budget reached. Enter a collection URL.",
            ));
        }
        requests += 1;
        let limit = limit.min(bytes);
        let request = HttpRequest {
            url: at,
            range: None,
            if_match: None,
            bearer: None,
            limit,
            timeout: limits.request_timeout,
        };
        // Charge the reservation before I/O, including failed requests.
        bytes -= limit;
        let response = carto_data::http::fetch_one(&request, cancel).map_err(|e| match e {
            HttpError::Cancelled => SessionError::Cancelled,
            HttpError::TooLarge { .. } => invalid("/url","limit","Response exceeds the inspection limit. Use a collection URL."),
            _ => invalid("/url","unreachable","Could not reach this service. Check the address, connection and origin. A new host needs separate review."),
        })?;
        bytes += limit.saturating_sub(response.bytes.len());
        if (300..400).contains(&response.status) {
            return Err(invalid(
                "/url",
                "redirect",
                "The service redirected this request. Review and enter its final address separately.",
            ));
        }
        Ok(response)
    };
    let description = if let Some(kind) = crate::catalog_imagery::imagery_kind_hint(url) {
        let result = crate::catalog_imagery::describe_imagery(
            &base,
            kind,
            crate::catalog_imagery::imagery_version_hint(url).as_deref(),
            only,
            &utc_today(),
            &mut fetch,
            Some(&mut index),
        )
        .map_err(ServiceFault::into_describe_error)?;
        if only.is_some() && result.datasets.len() + result.unsupported.len() != 1 {
            return Err(invalid(
                "/collection",
                "stale",
                "Inspect the layer list again before choosing a named map layer.",
            ));
        }
        result
    } else {
        describe_indexed(&base, only, &utc_today(), &mut fetch, Some(&mut index))?
    };
    if cancel.load(std::sync::atomic::Ordering::Acquire) {
        return Err(SessionError::Cancelled);
    }
    Ok(ServiceInspection {
        description,
        uninspected: index.pending,
        incomplete: index.incomplete,
    })
}

impl Session {
    /// Accept only explicitly checked, inspected descriptors. Unsupported
    /// entries and omissions carry no removal authority. On a stale or failed
    /// Save, restore the window catalog as well as leaving the library alone.
    pub fn catalog_register_selection(
        &mut self,
        description: &ServiceDescription,
        selected: &[String],
        save: Option<(&str, &str)>,
    ) -> Result<bool, SessionError> {
        let ids: HashSet<_> = selected.iter().collect();
        let mut subset = description.clone();
        subset.unsupported.clear();
        subset.datasets.retain(|d| ids.contains(&d.id));
        if ids.is_empty()
            || ids.len() > 64
            || ids.len() != selected.len()
            || subset.datasets.len() != ids.len()
            || subset
                .datasets
                .iter()
                .map(|d| &d.id)
                .collect::<HashSet<_>>()
                != ids
        {
            return Err(invalid(
                "/datasets",
                "mismatch",
                "Choose one to 64 distinct inspected collections.",
            ));
        }
        let canonical = canonical_service_url(&subset.service_url)?;
        for d in &subset.datasets {
            let matches = |endpoint: &carto_catalog::ServiceEndpoint| {
                endpoint.kind == subset.kind
                    && endpoint.service_url == canonical
                    && usable(&endpoint.collection)
            };
            let same_source = d.provider_id == subset.kind.provider_id()
                && d.service.as_ref().is_some_and(matches)
                && self.catalog().describe(&d.id).is_none_or(|old| {
                    old.service.as_ref().is_some_and(|endpoint| {
                        matches(endpoint)
                            && d.service
                                .as_ref()
                                .is_some_and(|s| s.collection == endpoint.collection)
                    })
                });
            if !same_source {
                return Err(invalid(
                    "/datasets",
                    "mismatch",
                    "Inspect this service again before saving.",
                ));
            }
        }
        // A reviewed release descriptor always wins over live metadata.
        // Other protocols can expose namesakes at the same OWS endpoint.
        subset
            .datasets
            .retain(|d| Catalog::bundled().describe(&d.id).is_none());
        let previous = self.acquisition_catalog.clone();
        if !subset.datasets.is_empty() {
            self.replace_service_descriptors(|kind, existing| {
                if kind != subset.kind {
                    return existing.to_vec();
                }
                existing
                    .iter()
                    .filter(|d| !ids.contains(&d.id))
                    .cloned()
                    .chain(subset.datasets.iter().cloned())
                    .collect()
            })?;
        }
        let Some((scope, version)) = save else {
            return Ok(false);
        };
        let result = self.catalog_library_edit(
            scope,
            version,
            carto_catalog::library::LibraryEdit::Save {
                dataset_ids: selected.to_vec(),
            },
        );
        if result.is_err() {
            self.acquisition_catalog = previous;
        }
        result
    }
}
