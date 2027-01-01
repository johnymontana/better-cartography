//! Convert one public metadata response into inert records. A URL is only
//! used to classify a published distribution and disclose its host. It
//! cannot become a request, redirect, bookmark, executable action or prompt.
use super::*;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use url::Url;

pub(super) fn bounded(text: &str, cap: usize) -> Option<String> {
    let text = text.trim();
    if text.is_empty() || text.contains(['<', '>', '@', '/', '\\', '=']) || text.contains("://") {
        return None;
    }
    let label: String = text
        .chars()
        .filter(|c| c.is_alphanumeric() || " _-().,'’%:|+".contains(*c))
        .take(cap)
        .collect();
    (!label.trim().is_empty()).then_some(label)
}

fn label(v: &Value, fallback: &str) -> String {
    v.as_str()
        .and_then(|s| bounded(s, 128))
        .unwrap_or_else(|| fallback.into())
}

pub(super) fn stable_id(v: &Value) -> Option<&str> {
    let s = v.as_str()?;
    (!s.is_empty()
        && s.len() <= 100
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)))
    .then_some(s)
}

pub(super) fn host(url: &str) -> Option<String> {
    let u = Url::parse(url).ok()?;
    if u.scheme() != "https"
        || !u.username().is_empty()
        || u.password().is_some()
        || u.port().is_some()
    {
        return None;
    }
    u.domain()
        .filter(|h| h.contains('.') && h.len() <= 160)
        .map(str::to_owned)
}

fn classification(raw: &str, url: &str) -> (DistributionKind, String) {
    let path = Url::parse(url)
        .ok()
        .map(|u| u.path().to_ascii_lowercase())
        .unwrap_or_default();
    for (path_type, name) in [
        ("mapserver", "MapServer"),
        ("featureserver", "FeatureServer"),
        ("imageserver", "ImageServer"),
    ] {
        if path.split('/').any(|part| part == path_type) {
            return (DistributionKind::Service, name.into());
        }
    }
    let format = bounded(raw, 32).unwrap_or_else(|| "Metadata".into());
    let kind = match format.to_ascii_lowercase().as_str() {
        "wfs" | "wms" | "wmts" | "esri rest" | "ogc api" | "feature service" | "map service" => {
            DistributionKind::Service
        }
        "zip" | "shp" | "geojson" | "csv" | "gpkg" | "tif" | "geotiff" | "parquet" | "kml" => {
            DistributionKind::File
        }
        "html" | "web map" | "web mapping application" | "web" => DistributionKind::Web,
        _ => DistributionKind::Metadata,
    };
    (kind, format)
}

fn record(p: Portal, v: &Value, now: u64) -> Option<PublicRecord> {
    let publisher_id = stable_id(&v["id"])?;
    let (publisher, edition, terms) = match p {
        Portal::OgcRecords | Portal::Dcat => return None,
        Portal::Canada => (
            label(&v["organization"]["title"], "Canada"),
            label(&v["metadata_modified"], "Unknown"),
            label(&v["license_title"], "Review publisher terms"),
        ),
        Portal::Arcgis => (
            label(&v["owner"], "ArcGIS"),
            v["modified"]
                .as_u64()
                .map(|s| s.to_string())
                .unwrap_or_else(|| "Unknown".into()),
            label(&v["licenseInfo"], "Review publisher terms"),
        ),
        Portal::EarthSearch => (
            label(&v["providers"][0]["name"], "Earth Search"),
            label(&v["version"], "Unknown"),
            label(&v["license"], "Review publisher terms"),
        ),
    };
    let title = label(&v["title"], publisher_id);
    let id = sha256_hex(format!("{}\n{publisher_id}\n{edition}", p.host()).as_bytes());
    let mut rows = BTreeMap::new();
    let mut add = |key: &str, kind: DistributionKind, format: String, h: Option<String>| {
        let ident = sha256_hex(format!("{id}\n{key}\n{kind:?}\n{format}").as_bytes());
        let row = rows.entry(ident.clone()).or_insert_with(|| Distribution {
            id: ident,
            kind,
            format,
            hosts: vec![],
            saved: false,
            publisher_id: None,
            terms: None,
            access: None,
        });
        if let Some(h) = h
            && !row.hosts.contains(&h)
            && row.hosts.len() < 6
        {
            row.hosts.push(h);
        }
    };
    match p {
        Portal::OgcRecords | Portal::Dcat => return None,
        Portal::Canada => {
            for r in v["resources"].as_array().into_iter().flatten().take(64) {
                let Some(key) = stable_id(&r["id"]) else {
                    continue;
                };
                let url = r["url"].as_str().unwrap_or_default();
                let (kind, format) =
                    classification(r["format"].as_str().unwrap_or("Metadata"), url);
                add(key, kind, format, host(url));
            }
        }
        Portal::Arcgis => {
            let url = v["url"].as_str().unwrap_or_default();
            let (kind, format) = classification(v["type"].as_str().unwrap_or("Metadata"), url);
            add(publisher_id, kind, format, host(url));
        }
        Portal::EarthSearch => add(
            publisher_id,
            DistributionKind::Collection,
            "STAC".into(),
            Some(p.host().into()),
        ),
    }
    let mut distributions = rows.into_values().collect::<Vec<_>>();
    if distributions.is_empty() {
        distributions.push(Distribution {
            id: sha256_hex(id.as_bytes()),
            kind: DistributionKind::Metadata,
            format: "Publisher record".into(),
            hosts: vec![p.host().into()],
            saved: false,
            publisher_id: None,
            terms: None,
            access: None,
        });
    }
    distributions.sort_by_key(|d| d.kind);
    Some(PublicRecord {
        id,
        portal: p,
        publisher_id: publisher_id.into(),
        publisher,
        title,
        titles: BTreeMap::new(),
        languages: vec![],
        description: None,
        edition,
        terms,
        distributions,
        retrieved_at: now,
        stale: false,
    })
}

pub(super) fn request(q: &DirectoryQuery, p: Portal, offset: u32) -> Url {
    let mut url = Url::parse(match p {
        Portal::Canada => "https://open.canada.ca/data/api/3/action/package_search",
        Portal::Arcgis => "https://www.arcgis.com/sharing/rest/search",
        Portal::EarthSearch => "https://earth-search.aws.element84.com/v1/collections",
        Portal::OgcRecords => "https://demo.pygeoapi.io/master/collections/dutch-metadata/items",
        Portal::Dcat => "https://data.gov.ie/catalog.jsonld",
    })
    .expect("fixed catalog endpoint");
    let mut pairs = url.query_pairs_mut();
    match p {
        Portal::Canada => {
            pairs
                .append_pair("q", &q.terms)
                .append_pair("rows", &PAGE_SIZE.to_string())
                .append_pair("start", &offset.to_string());
        }
        Portal::Arcgis => {
            pairs
                .append_pair("f", "json")
                .append_pair("q", &q.terms)
                .append_pair("num", &PAGE_SIZE.to_string())
                .append_pair("start", &(offset + 1).to_string());
        }
        Portal::Dcat => {
            pairs.append_pair("page", &(offset + 1).to_string());
        }
        Portal::OgcRecords | Portal::EarthSearch => {
            if p == Portal::OgcRecords {
                pairs.append_pair("f", "json");
            }
            pairs.append_pair("limit", &PAGE_SIZE.to_string());
            if offset > 0 {
                pairs.append_pair("offset", &offset.to_string());
            }
        }
    }
    if let Some(b) = q.bounds
        && !p.is_feed()
    {
        let bounds = format!("{},{},{},{}", b.west, b.south, b.east, b.north);
        pairs.append_pair(
            if p == Portal::Canada {
                "ext_bbox"
            } else {
                "bbox"
            },
            &bounds,
        );
    }
    drop(pairs);
    url
}

/// Require forward numeric continuation at the reviewed endpoint.
/// Reconstruct the entire request so a server cannot add private fields.
pub(super) fn continuation(
    q: &DirectoryQuery,
    p: Portal,
    offset: u32,
    link: &Value,
) -> Option<u32> {
    if link.get("method").is_some_and(|m| m != "GET") {
        return None;
    }
    let base = request(q, p, offset);
    let url = base.join(link["href"].as_str()?).ok()?;
    if url.origin() != base.origin()
        || url.path() != base.path()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    let mut next = None;
    let mut seen = BTreeSet::new();
    for (key, value) in url.query_pairs() {
        if !seen.insert(key.clone()) {
            return None;
        }
        if key == "offset" && next.is_none() {
            next = value.parse::<u32>().ok();
            next?;
        } else if key == "offset"
            || !base
                .query_pairs()
                .any(|pair| pair.0 == key && pair.1 == value)
        {
            return None;
        }
    }
    next.filter(|n| *n > offset)
}

pub(super) fn parse(
    q: &DirectoryQuery,
    p: Portal,
    offset: u32,
    body: &[u8],
    now: u64,
) -> Result<PortalPage, &'static str> {
    let v: Value =
        serde_json::from_slice(body).map_err(|_| "The portal did not return JSON metadata.")?;
    if p.is_feed() {
        return feeds::parse(q, p, offset, &v, now);
    }
    let invalid = "The portal did not return a recognized catalog page.";
    let (values, total) = match p {
        Portal::Canada if v["success"] == true => {
            (&v["result"]["results"], v["result"]["count"].as_u64())
        }
        Portal::Arcgis => (&v["results"], v["total"].as_u64()),
        Portal::EarthSearch => (&v["collections"], v["numberMatched"].as_u64()),
        _ => return Err(invalid),
    };
    let values = values.as_array().ok_or(invalid)?;
    let mut partial = false;
    let n = values.len().min(512);
    let mut next = match p {
        Portal::Canada if total.is_some_and(|t| t > u64::from(offset) + n as u64) && n != 0 => {
            Some(offset + n as u32)
        }
        Portal::Arcgis => v["nextStart"]
            .as_u64()
            .and_then(|a| u32::try_from(a).ok())
            .and_then(|a| a.checked_sub(1)),
        Portal::EarthSearch => {
            let next_link = v["links"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|l| l["rel"] == "next");
            let result = next_link.and_then(|l| continuation(q, p, offset, l));
            partial = next_link.is_some() && result.is_none();
            result
        }
        _ => None,
    };
    if next.is_some_and(|k| k <= offset || k >= PAGE_LIMIT * PAGE_SIZE as u32)
        || values.len() > 512
        || (next.is_none() && total.is_some_and(|t| t > u64::from(offset) + n as u64))
    {
        next = None;
        partial = true;
    }
    let mut ids = BTreeSet::new();
    let mut records = Vec::new();
    for item in values.iter().take(512) {
        let Some(rec) = record(p, item, now) else {
            partial = true;
            continue;
        };
        if !ids.insert(rec.id.clone()) {
            partial = true;
            continue;
        }
        if item["resources"].as_array().is_some_and(|r| r.len() > 64) {
            partial = true;
        }
        // Earth Search has no portable full-text collections parameter.
        // Filter the returned metadata locally, never GET child links.
        if p != Portal::EarthSearch || rec.matches(&q.terms) {
            if records.len() == 64 {
                partial = true;
                break;
            }
            records.push(rec);
        }
    }
    Ok(PortalPage {
        portal: p,
        host: p.host().into(),
        state: if partial {
            DirectoryState::Partial
        } else if records.is_empty() {
            DirectoryState::Empty
        } else {
            DirectoryState::Fresh
        },
        records,
        message: partial.then(|| {
            "Some metadata or a continuation could not be verified. Narrow the search or retry."
                .into()
        }),
        next,
        total,
    })
}
