//! Two fixed JSON feed profiles. Neither JSON-LD identifiers nor resource
//! links are request targets. Only a bounded forward page at the reviewed
//! endpoint can produce a new ticket, consumed by a separate user action.
use super::metadata::{bounded, host, stable_id};
use super::*;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

mod dcat;
mod records;

pub(super) const UNSUPPORTED: &str =
    "Unsupported feed format. Choose OGC API Records JSON or expanded DCAT JSON-LD.";
const UNKNOWN: &str = "Unknown";
const TERMS: &str = "Check publisher terms";
const MAX_ITEMS: usize = 128;

#[cfg(test)]
mod tests;
const MAX_CHOICES: usize = 32;
const MAX_LANGUAGES: usize = 8;

pub(super) fn check_media(p: Portal, header: Option<&str>) -> Result<(), &'static str> {
    let media = header
        .unwrap_or_default()
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    match (p, media.as_str()) {
        (Portal::OgcRecords, "application/json" | "application/geo+json")
        | (Portal::Dcat, "application/ld+json" | "application/json") => Ok(()),
        _ => Err(UNSUPPORTED),
    }
}

fn language(raw: &str) -> Option<String> {
    if raw.is_empty()
        || raw.len() > 35
        || !raw.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return None;
    }
    Some(raw.to_ascii_lowercase())
}

fn rights(text: &str) -> Option<String> {
    if let Some(s) = bounded(text, 120) {
        return Some(s);
    }
    // Preserve the licence identity without passing through arbitrary
    // URLs, signed query strings, or publisher-supplied markup.
    if let Some(path) = text
        .strip_prefix("https://creativecommons.org/licenses/")
        .or_else(|| text.strip_prefix("http://creativecommons.org/licenses/"))
    {
        let (id, version) = path.trim_end_matches('/').split_once('/')?;
        if matches!(
            id,
            "by" | "by-sa" | "by-nc" | "by-nd" | "by-nc-nd" | "by-nc-sa"
        ) && matches!(version, "1.0" | "2.0" | "2.5" | "3.0" | "4.0")
        {
            return Some(format!("CC {} {version}", id.to_ascii_uppercase()));
        }
    }
    None
}

struct FeedPage {
    records: Vec<PublicRecord>,
    total: Option<u64>,
    next: Option<u32>,
    partial: bool,
}

impl FeedPage {
    fn add(&mut self, mut record: PublicRecord) {
        // Multiple locales of the same authority, revision and identifier
        // describe a single edition. Never deduplicate on title alone.
        if let Some(old) = self.records.iter_mut().find(|r| r.id == record.id) {
            for (lang, text) in record.titles {
                if old.titles.len() >= MAX_LANGUAGES {
                    self.partial = true;
                    break;
                }
                old.titles.entry(lang).or_insert(text);
            }
            for lang in record.languages {
                if !old.languages.contains(&lang) && old.languages.len() < MAX_LANGUAGES {
                    old.languages.push(lang);
                }
            }
            for item in record.distributions {
                self.partial |= !add_choice(old, item);
            }
        } else {
            record
                .distributions
                .sort_by_key(|d| d.kind != DistributionKind::File);
            self.records.push(record);
        }
    }
}

fn add_choice(record: &mut PublicRecord, item: Distribution) -> bool {
    if let Some(prior) = record.distributions.iter_mut().find(|d| d.id == item.id) {
        for host in item.hosts {
            if !prior.hosts.contains(&host) {
                if prior.hosts.len() >= 6 {
                    return false;
                }
                prior.hosts.push(host);
            }
        }
        return true;
    }
    if record.distributions.len() >= MAX_CHOICES {
        return false;
    }
    record.distributions.push(item);
    true
}

fn media(raw: &str, kind: DistributionKind) -> (String, bool) {
    let name = raw.split(';').next().unwrap_or_default().trim();
    let format = match name.to_ascii_lowercase().as_str() {
        "application/geo+json" | "geojson" => "GeoJSON",
        "text/csv" | "csv" => "CSV",
        "application/zip" | "zip" => "ZIP",
        "application/geopackage+sqlite3" | "gpkg" => "GeoPackage",
        "image/tiff" | "geotiff" | "tif" => "TIFF",
        "shp" | "shapefile" => "Shapefile",
        "application/vnd.apache.parquet" | "parquet" => "Parquet",
        "ogc:wms" | "wms" => "WMS",
        "ogc:wfs" | "wfs" => "WFS",
        "ogc:wmts" | "wmts" => "WMTS",
        "ogc api" | "ogc api features" => "OGC API",
        _ => {
            let label = name.strip_prefix("application/").unwrap_or(name);
            return (bounded(label, 40).unwrap_or_else(|| UNKNOWN.into()), false);
        }
    };
    let service = matches!(format, "WMS" | "WFS" | "WMTS" | "OGC API");
    (
        format.into(),
        if service {
            kind == DistributionKind::Service
        } else {
            kind == DistributionKind::File
        },
    )
}

struct Choice<'a> {
    /// A publisher-supplied stable ID shared by explicit mirrors. Without
    /// one, preserve separate options by hashing the full link internally.
    key: Option<&'a str>,
    publisher_id: Option<&'a str>,
    kind: DistributionKind,
    raw_format: &'a str,
    href: &'a str,
    terms: Option<String>,
}

impl Choice<'_> {
    fn append(self, record: &mut PublicRecord) -> bool {
        let host = host(self.href).filter(|h| !h.ends_with(".local") && !h.ends_with(".localhost"));
        let (format, known) = media(self.raw_format, self.kind);
        let access = match &host {
            None => DistributionAccess::Unverified,
            Some(_) if !known => DistributionAccess::Unsupported,
            Some(h) if h != record.portal.host() => DistributionAccess::ExternalReview,
            _ => DistributionAccess::ReviewRequired,
        };
        let key = self.key.unwrap_or(self.href);
        let id = sha256_hex(
            format!(
                "{}\n{key}\n{:?}\n{format}\n{:?}\n{access:?}",
                record.id, self.kind, self.terms
            )
            .as_bytes(),
        );
        let row = Distribution {
            id,
            kind: self.kind,
            format,
            hosts: host.into_iter().collect(),
            saved: false,
            publisher_id: self.publisher_id.map(str::to_owned),
            terms: self.terms,
            access: Some(access),
        };
        add_choice(record, row)
    }
}

pub(super) fn parse(
    q: &DirectoryQuery,
    p: Portal,
    offset: u32,
    v: &Value,
    now: u64,
) -> Result<PortalPage, &'static str> {
    let mut page = match p {
        Portal::OgcRecords => records::parse(q, offset, v, now)?,
        Portal::Dcat => dcat::parse(q, offset, v, now)?,
        _ => return Err(UNSUPPORTED),
    };
    page.records.retain(|r| r.matches(&q.terms));
    for record in &mut page.records {
        if record.distributions.is_empty() {
            Choice {
                key: None,
                publisher_id: None,
                kind: DistributionKind::Metadata,
                raw_format: "Publisher record",
                href: "",
                terms: None,
            }
            .append(record);
        }
    }
    let state = if page.partial {
        DirectoryState::Partial
    } else if page.records.is_empty() {
        DirectoryState::Empty
    } else {
        DirectoryState::Fresh
    };
    let message = if page.partial {
        "Truncated results. Some records, distributions or page links could not be verified or exceeded the review limit."
    } else {
        "Filtered locally on this metadata page. Counts refer to the whole feed. Each destination requires separate review."
    };
    Ok(PortalPage {
        portal: p,
        host: p.host().into(),
        state,
        records: page.records,
        message: Some(message.into()),
        next: page.next,
        total: page.total,
    })
}
