//! Bounded expanded JSON-LD subset for the Irish DCAT feed. Resolve node
//! references strictly within this response. No remote contexts, linked
//! resources, service endpoints, or other RDF serializations are loaded.
use super::*;

const DCT: &str = "http://purl.org/dc/terms/";
const DCAT: &str = "http://www.w3.org/ns/dcat#";
const FOAF: &str = "http://xmlns.com/foaf/0.1/";
const HYDRA: &str = "http://www.w3.org/ns/hydra/core#";
const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
type Nodes<'a> = BTreeMap<&'a str, &'a Value>;

fn items<'a>(v: &'a Value, ns: &str, key: &str) -> &'a [Value] {
    v[format!("{ns}{key}")]
        .as_array()
        .map_or(&[], Vec::as_slice)
}
fn is(v: &Value, ns: &str, class: &str) -> bool {
    let iri = format!("{ns}{class}");
    v["@type"]
        .as_array()
        .is_some_and(|a| a.iter().take(8).any(|t| t == &iri))
}
fn literal(v: &Value) -> Option<&str> {
    v["@value"]
        .as_str()
        .or_else(|| v["@id"].as_str())
        .filter(|s| s.len() <= 2048)
}
fn first<'a>(v: &'a Value, ns: &str, key: &str) -> Option<&'a str> {
    literal(items(v, ns, key).first()?)
}
fn resolve<'a>(nodes: &Nodes<'a>, pointer: &'a Value) -> &'a Value {
    pointer["@id"]
        .as_str()
        .and_then(|key| nodes.get(key).copied())
        .unwrap_or(pointer)
}

fn source_id(v: &Value) -> Option<&str> {
    if let Some(id) = items(v, DCT, "identifier")
        .first()
        .and_then(|val| stable_id(&val["@value"]))
    {
        return Some(id);
    }
    let iri = v["@id"].as_str()?;
    if !iri.starts_with("https://") || iri.contains(['?', '#', '@']) || iri.len() > 512 {
        return None;
    }
    let s = iri.trim_end_matches('/').rsplit('/').next()?;
    (!s.is_empty()
        && s.len() <= 100
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)))
    .then_some(s)
}

fn format<'a>(nodes: &Nodes<'a>, v: &'a Value) -> Option<&'a str> {
    let f = items(v, DCAT, "mediaType")
        .first()
        .or_else(|| items(v, DCT, "format").first())?;
    first(resolve(nodes, f), RDF, "value").or_else(|| {
        literal(f).map(|s| {
            s.strip_prefix("http://publications.europa.eu/resource/authority/file-type/")
                .unwrap_or(s)
        })
    })
}

fn distributions<'a>(nodes: &Nodes<'a>, v: &'a Value, out: &mut PublicRecord, partial: &mut bool) {
    let dist = items(v, DCAT, "distribution");
    *partial |= dist.len() > MAX_CHOICES;
    for pointer in dist.iter().take(MAX_CHOICES) {
        let d = resolve(nodes, pointer);
        if !is(d, DCAT, "Distribution") {
            *partial = true;
            continue;
        }
        let raw_format = format(nodes, d).unwrap_or(UNKNOWN);
        let files = items(d, DCAT, "downloadURL");
        let services = items(d, DCAT, "accessService");
        *partial |= files.len() > 6 || services.len() > 6;
        let mut add = |target: &Value, kind, raw_format: &str, href: &str| {
            let key = target["@id"].as_str().filter(|s| {
                s.starts_with("https://") && s.len() <= 512 && !s.contains(['?', '#', '@'])
            });
            let choice = Choice {
                key,
                publisher_id: source_id(target),
                kind,
                raw_format,
                href,
                // Never transfer rights between a Distribution and its DataService.
                terms: first(target, DCT, "license").and_then(rights),
            };
            *partial |= !choice.append(out);
        };
        for file in files.iter().take(6) {
            add(
                d,
                DistributionKind::File,
                raw_format,
                literal(file).unwrap_or_default(),
            );
        }
        for service in services.iter().take(6) {
            let target = resolve(nodes, service);
            let endpoint = if is(target, DCAT, "DataService") {
                first(target, DCAT, "endpointURL").unwrap_or_default()
            } else {
                ""
            };
            add(
                target,
                DistributionKind::Service,
                format(nodes, target).unwrap_or("Data service"),
                endpoint,
            );
        }
        if files.is_empty() && services.is_empty() {
            // An accessURL can be a landing page. It is not evidence of
            // either a direct file download or a DataService.
            add(
                d,
                DistributionKind::Web,
                raw_format,
                first(d, DCAT, "accessURL").unwrap_or_default(),
            );
        }
    }
}

fn record<'a>(
    nodes: &Nodes<'a>,
    v: &'a Value,
    now: u64,
    partial: &mut bool,
) -> Option<PublicRecord> {
    let portal = Portal::Dcat;
    let publisher_id = source_id(v)?;
    let publisher = items(v, DCT, "publisher")
        .first()
        .and_then(|p| first(resolve(nodes, p), FOAF, "name").or_else(|| literal(p)))
        .and_then(|s| bounded(s, 96))
        .unwrap_or_else(|| UNKNOWN.into());
    let edition = first(v, DCT, "modified")
        .or_else(|| first(v, DCAT, "version"))
        .and_then(|s| bounded(s, 40))
        .unwrap_or_else(|| UNKNOWN.into());
    let terms = first(v, DCT, "license")
        .and_then(rights)
        .unwrap_or_else(|| TERMS.into());
    let iri = v["@id"]
        .as_str()
        .filter(|s| s.len() <= 512 && !s.starts_with("_:"))
        .unwrap_or(publisher_id);
    let id = sha256_hex(
        format!(
            "{}\n{iri}\n{publisher_id}\n{publisher}\n{edition}\n{terms}",
            portal.host()
        )
        .as_bytes(),
    );
    let mut languages = BTreeSet::new();
    let mut titles = BTreeMap::new();
    let labels = items(v, DCT, "title");
    *partial |= labels.len() > MAX_LANGUAGES;
    for label in labels.iter().take(MAX_LANGUAGES) {
        let code = label["@language"]
            .as_str()
            .and_then(language)
            .unwrap_or_else(|| "und".into());
        if let Some(text) = literal(label).and_then(|s| bounded(s, 128)) {
            if code != "und" {
                languages.insert(code.clone());
            }
            titles.insert(code, text);
        }
    }
    for l in items(v, DCT, "language").iter().take(MAX_LANGUAGES) {
        if let Some(code) = literal(l).and_then(|s| language(s.rsplit('/').next()?)) {
            languages.insert(code);
        }
    }
    let title = titles
        .get("en")
        .or_else(|| titles.values().next())
        .cloned()
        .unwrap_or_else(|| publisher_id.into());
    let mut out = PublicRecord {
        id,
        portal,
        publisher_id: publisher_id.into(),
        publisher,
        title,
        titles,
        languages: languages.into_iter().collect(),
        description: first(v, DCT, "description").and_then(|s| bounded(s, 240)),
        edition,
        terms,
        distributions: vec![],
        retrieved_at: now,
        stale: false,
    };
    distributions(nodes, v, &mut out, partial);
    Some(out)
}

/// Only the next consecutive page of this exact feed, with no extra
/// query parameters or credentials. Never reuse the server's URL.
fn next(q: &DirectoryQuery, offset: u32, href: &str) -> Option<u32> {
    let n = offset.checked_add(1)?;
    if n >= PAGE_LIMIT {
        return None;
    }
    let base = metadata::request(q, Portal::Dcat, offset);
    let url = base.join(href).ok()?;
    (url == metadata::request(q, Portal::Dcat, n)).then_some(n)
}

pub(super) fn parse(
    q: &DirectoryQuery,
    offset: u32,
    v: &Value,
    now: u64,
) -> Result<FeedPage, &'static str> {
    if v.get("@context").is_some() {
        return Err(UNSUPPORTED);
    }
    let graph = v
        .as_array()
        .or_else(|| v["@graph"].as_array())
        .ok_or(UNSUPPORTED)?;
    if graph.len() > 8192 {
        return Err("Too many linked nodes in this metadata page.");
    }
    let mut nodes = Nodes::new();
    let mut catalog = None;
    let mut pages = None;
    for node in graph {
        if node.get("@context").is_some() {
            return Err(UNSUPPORTED);
        }
        if let Some(key) = node["@id"].as_str().filter(|s| s.len() <= 2048)
            && nodes.insert(key, node).is_some()
        {
            return Err(UNSUPPORTED);
        }
        if is(node, DCAT, "Catalog") && catalog.replace(node).is_some() {
            return Err(UNSUPPORTED);
        }
        if (is(node, HYDRA, "PagedCollection") || is(node, HYDRA, "PartialCollectionView"))
            && pages.replace(node).is_some()
        {
            return Err(UNSUPPORTED);
        }
    }
    let links = items(catalog.ok_or(UNSUPPORTED)?, DCAT, "dataset");
    let mut page = FeedPage {
        records: vec![],
        total: None,
        next: None,
        partial: links.len() > MAX_ITEMS,
    };
    if let Some(info) = pages {
        page.total = items(info, HYDRA, "totalItems")
            .first()
            .and_then(|v| v["@value"].as_u64());
        let primary = items(info, HYDRA, "next");
        let alternate = items(info, HYDRA, "nextPage");
        if !primary.is_empty() || !alternate.is_empty() {
            if primary.len() <= 1 && alternate.len() <= 1 && !links.is_empty() {
                let a = primary.first().and_then(literal);
                let b = alternate.first().and_then(literal);
                if primary.is_empty() || alternate.is_empty() || a == b {
                    page.next = a.or(b).and_then(|href| next(q, offset, href));
                }
            }
            page.partial |= page.next.is_none();
        }
        if let Some(total) = page.total {
            // A final short page does not tell us the size of earlier pages.
            let size = items(info, HYDRA, "itemsPerPage")
                .first()
                .and_then(|v| v["@value"].as_u64())
                .filter(|s| *s > 0);
            let count = links.len() as u64;
            let end = u64::from(offset)
                .saturating_mul(size.unwrap_or(0))
                .saturating_add(count);
            if size.is_some_and(|s| count > s)
                || end > total
                || (end == total && page.next.is_some())
                || (end < total && page.next.is_none() && (offset == 0 || size.is_some()))
            {
                page.partial = true;
                page.next = None;
            }
        }
    }
    for pointer in links.iter().take(MAX_ITEMS) {
        let value = resolve(&nodes, pointer);
        if is(value, DCAT, "Dataset")
            && let Some(row) = record(&nodes, value, now, &mut page.partial)
        {
            page.add(row);
        } else {
            page.partial = true
        }
    }
    Ok(page)
}
