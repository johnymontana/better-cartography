//! Public catalog discovery (#1147). Queries and results contain no grant,
//! executable URL, layer reference, local path or arbitrary request headers.
use crate::GeographicBounds;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const PAGE_SIZE: usize = 12;
pub const PAGE_LIMIT: u32 = 32;

#[derive(
    Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Portal {
    Canada,
    Arcgis,
    EarthSearch,
}

impl Portal {
    pub fn host(self) -> &'static str {
        match self {
            Self::Canada => "open.canada.ca",
            Self::Arcgis => "www.arcgis.com",
            Self::EarthSearch => "earth-search.aws.element84.com",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DirectoryQuery {
    pub terms: String,
    pub portals: Vec<Portal>,
    #[serde(default)]
    pub bounds: Option<GeographicBounds>,
}

impl DirectoryQuery {
    /// Disclose only this exact coarse box, rounding outward to whole
    /// degrees. Never implicitly use a map, a selection or a geocoder.
    pub fn reviewed(&self) -> Result<Self, &'static str> {
        let terms = self.terms.trim();
        if terms.is_empty()
            || terms.len() > 160
            || !terms
                .chars()
                .all(|c| c.is_alphanumeric() || " -_().,'’".contains(c))
        {
            return Err(
                "Use a topic, place or publisher of up to 160 bytes without links, paths or query operators.",
            );
        }
        if self.portals.is_empty()
            || self.portals.len() > 3
            || self.portals.iter().collect::<BTreeSet<_>>().len() != self.portals.len()
        {
            return Err("Choose one or more distinct public catalogs.");
        }
        if self.bounds.is_some_and(|b| !b.is_valid()) {
            return Err("Review a single west-to-east WGS84 area or omit it.");
        }
        let bounds = self.bounds.map(|b| GeographicBounds {
            west: b.west.floor(),
            south: b.south.floor(),
            east: b.east.ceil(),
            north: b.north.ceil(),
        });
        Ok(Self {
            terms: terms.into(),
            portals: self.portals.clone(),
            bounds,
        })
    }
}

#[derive(
    Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum DistributionKind {
    Service,
    File,
    Collection,
    Web,
    Metadata,
}

/// A choice for the user to review, never an instruction to follow a link.
/// Repeated distributions on mirrors share protocol, format and publisher ID.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Distribution {
    pub id: String,
    pub kind: DistributionKind,
    pub format: String,
    pub hosts: Vec<String>,
    pub saved: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PublicRecord {
    pub id: String,
    pub portal: Portal,
    pub publisher_id: String,
    pub publisher: String,
    pub title: String,
    pub edition: String,
    pub terms: String,
    pub distributions: Vec<Distribution>,
    pub retrieved_at: u64,
    pub stale: bool,
}

impl PublicRecord {
    pub fn matches(&self, words: &str) -> bool {
        let index = format!(
            "{} {} {} {}",
            self.title, self.publisher, self.publisher_id, self.edition
        )
        .to_lowercase();
        words
            .to_lowercase()
            .split_whitespace()
            .all(|w| index.contains(w))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DirectoryState {
    Cached,
    Fresh,
    Empty,
    Partial,
    Stale,
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PortalPage {
    pub portal: Portal,
    pub host: String,
    pub state: DirectoryState,
    pub records: Vec<PublicRecord>,
    pub message: Option<String>,
    pub total: Option<u64>,
    pub next: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DirectoryPage {
    pub query: DirectoryQuery,
    pub pages: Vec<PortalPage>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directory_omits_bounds_unless_chosen_and_rounds_outward_in_either_hemisphere() {
        let mut q = DirectoryQuery {
            terms: "  trails  ".into(),
            portals: vec![Portal::Canada, Portal::Arcgis],
            bounds: None,
        };
        let reviewed = q.reviewed().unwrap();
        assert!(reviewed.bounds.is_none());
        assert_eq!(reviewed.terms, "trails");
        q.bounds = Some(GeographicBounds {
            west: -105.282,
            south: -0.52,
            east: -105.003,
            north: 0.2,
        });
        let approved = q.reviewed().unwrap();
        assert_eq!(
            approved.bounds.unwrap(),
            GeographicBounds {
                west: -106.,
                south: -1.,
                east: -105.,
                north: 1.
            }
        );
        assert_eq!(approved.reviewed().unwrap(), approved);
        q.portals.push(Portal::Canada);
        assert!(q.reviewed().is_err());
        q.portals.pop();
        for text in [
            "",
            "https://example.org/?token=secret",
            "/Users/private",
            "x&rows=90",
        ] {
            q.terms = text.into();
            assert!(q.reviewed().is_err());
        }
    }
}
