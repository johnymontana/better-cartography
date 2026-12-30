//! National Census boundary editions. The ZIP directory includes each member's
//! name, size, offset and CRC-32. Its measured SHA-256 identifies the edition,
//! independently of any (often absent) HTTP validator. The job also checks all
//! CRCs, bounds, schema and identities, and records a whole-file SHA-256.

use std::sync::OnceLock;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{
    BundledProvider, CatalogError, Column, Coverage, CredentialNeed, DatasetDescriptor, FeatureKey,
    GeographicBounds, Geometry, Licence, LicenceStatus, NetworkDisclosure, Release, ResolvedAsset,
};

const BASE: &str = "https://www2.census.gov/geo/tiger";
const PRECISION: &str = "Use detailed TIGER/Line for statistical geography. Generalized files simplify edges and coasts for display only. Stay at the stated scale or smaller. Avoid area, perimeter, geocoding and precise spatial analysis.";
const LEVELS: &str = "Choose county or state boundaries.";

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Archive {
    pub level: String,
    pub vintage: u16,
    pub product: String,
    pub bytes: u64,
    pub features: u64,
    pub bounds: [f64; 4],
    pub directory_bytes: u64,
    pub directory_sha256: String,
    pub sha256: Option<String>,
}

pub fn index() -> &'static [Archive] {
    static INDEX: OnceLock<Vec<Archive>> = OnceLock::new();
    INDEX.get_or_init(|| {
        serde_json::from_str(include_str!("../assets/census.json")).expect("Census archive index")
    })
}

pub fn archive(id: &str) -> Option<&'static Archive> {
    let slug = id.strip_prefix("census.")?;
    index().iter().find(|a| a.slug() == slug)
}

impl Archive {
    fn slug(&self) -> String {
        format!("{}-{}-{}", self.level, self.vintage, self.product)
    }

    pub fn stem(&self) -> String {
        if self.product == "tiger" {
            format!("tl_{}_us_{}", self.vintage, self.level)
        } else {
            format!("cb_{}_us_{}_{}", self.vintage, self.level, self.product)
        }
    }

    pub fn url(&self) -> String {
        let dir = if self.product == "tiger" {
            format!("TIGER{}/{}", self.vintage, self.level.to_uppercase())
        } else {
            format!("GENZ{}/shp", self.vintage)
        };
        format!("{BASE}/{dir}/{}.zip", self.stem())
    }

    pub fn regions(&self) -> &'static str {
        if self.product == "20m" {
            "Includes the 50 states, DC and Puerto Rico only."
        } else {
            "Includes the 50 states, DC, Puerto Rico, US Virgin Islands, American Samoa, Guam and Northern Mariana Islands."
        }
    }

    /// A conservative regional index. Candidate polygons are intersected
    /// locally after validation, even for the rectangular keep-whole rule.
    pub fn meets(&self, area: &GeographicBounds) -> bool {
        let region = |west, south, east, north| {
            GeographicBounds {
                west,
                south,
                east,
                north,
            }
            .meets(area)
        };
        region(-125.5, 24., -66., 50.)
            || region(-180., 50., -129., 72.)
            || region(170., 50., 180., 55.)
            || region(-179., 18., -154., 29.)
            || region(-68.1, 17.7, -65.1, 18.7)
            || self.product != "20m"
                && (region(-65.1, 17.5, -64.4, 18.6)
                    || region(-172., -15., -168., -10.)
                    || region(144., 13., 147., 21.))
    }

    pub fn width(&self) -> usize {
        if self.level == "county" { 5 } else { 2 }
    }

    fn label(&self) -> &'static str {
        match self.product.as_str() {
            "tiger" => "TIGER/Line · detailed",
            "500k" => "Cartographic Boundary · 1:500,000",
            "5m" => "Cartographic Boundary · 1:5,000,000",
            "20m" => "Cartographic Boundary · 1:20,000,000",
            _ => unreachable!("unrecognized Census edition"),
        }
    }

    fn fields(&self) -> &'static str {
        match (self.level.as_str(), self.product.as_str()) {
            ("county", "tiger") => {
                "STATEFP COUNTYFP COUNTYNS GEOID GEOIDFQ NAME NAMELSAD LSAD CLASSFP MTFCC CSAFP CBSAFP METDIVFP FUNCSTAT ALAND AWATER INTPTLAT INTPTLON"
            }
            ("state", "tiger") => {
                "REGION DIVISION STATEFP STATENS GEOID GEOIDFQ STUSPS NAME LSAD MTFCC FUNCSTAT ALAND AWATER INTPTLAT INTPTLON"
            }
            ("county", _) => {
                "STATEFP COUNTYFP COUNTYNS GEOIDFQ GEOID NAME NAMELSAD STUSPS STATE_NAME LSAD ALAND AWATER"
            }
            ("state", _) => "STATEFP STATENS GEOIDFQ GEOID STUSPS NAME LSAD ALAND AWATER",
            _ => unreachable!("unrecognized Census geography"),
        }
    }

    /// Full original DBF rows from the two measured national ZIPs.
    /// Never substitute records from a different year or scale.
    fn sample_rows(&self) -> Vec<serde_json::Map<String, serde_json::Value>> {
        let sample = match (self.vintage, self.product.as_str(), self.level.as_str()) {
            (2025, "20m", "county") => serde_json::json!({
                "STATEFP":"01","COUNTYFP":"001","COUNTYNS":"00161526","GEOIDFQ":"0500000US01001",
                "GEOID":"01001","NAME":"Autauga","NAMELSAD":"Autauga County","STUSPS":"AL",
                "STATE_NAME":"Alabama","LSAD":"06","ALAND":1539631460,"AWATER":25677536
            }),
            (2025, "20m", "state") => serde_json::json!({
                "STATEFP":"01","STATENS":"01779775","GEOIDFQ":"0400000US01","GEOID":"01",
                "STUSPS":"AL","NAME":"Alabama","LSAD":"00","ALAND":131186429591_i64,"AWATER":4580729056_i64
            }),
            _ => return Vec::new(),
        };
        vec![sample.as_object().expect("Census example record").clone()]
    }

    pub(crate) fn descriptor(&self) -> DatasetDescriptor {
        let level = if self.level == "county" {
            "Counties"
        } else {
            "States"
        };
        let title = format!("{level} · {} · {}", self.vintage, self.label());
        let [west, south, east, north] = self.bounds;
        let columns = self
            .fields()
            .split_whitespace()
            .map(|name| Column {
                name: name.into(),
                data_type: if matches!(name, "ALAND" | "AWATER") {
                    "BIGINT"
                } else {
                    "VARCHAR"
                }
                .into(),
                doc: match name {
                    "ALAND" => Some("Land area in m², whole geography".into()),
                    "AWATER" => Some("Water area in m², whole geography".into()),
                    "GEOID" => Some(format!(
                        "{}-digit FIPS text including leading zeros",
                        self.width()
                    )),
                    _ => None,
                },
            })
            .collect();
        let restriction = if self.product == "tiger" {
            "Statistical boundaries only. Do not treat these lines as legal descriptions or survey coordinates.".into()
        } else {
            format!(
                "{} for display at this scale or smaller. Avoid geographic analysis and geocoding.",
                self.label()
            )
        };
        DatasetDescriptor {
            id: format!("census.{}", self.slug()),
            natural_earth: None,
            boundary: None,
            product: self.slug(),
            provider_id: "census".into(),
            provider_name: "US Census Bureau".into(),
            summary: format!(
                "Geography only. For population, review a separate {} {} table with VINTAGE, GEOLEVEL and {}-digit GEOID text. {} {}",
                self.vintage,
                self.level,
                self.width(),
                PRECISION,
                self.regions()
            ),
            geometry: Geometry::Polygons,
            coverage: Coverage::Bounds(GeographicBounds {
                west,
                south,
                east,
                north,
            }),
            release: Release {
                id: format!("{}-{}", self.stem(), self.directory_sha256),
                date: None,
                pinned: true,
                verified_on: Some("2026-12-29".into()),
                note: Some(format!(
                    "National ZIP directory and counts verified. {}",
                    self.regions()
                )),
            },
            licence: Licence {
                publication: None,
                status: LicenceStatus::Known,
                name: Some("US Census Bureau · acknowledgement required".into()),
                url: Some(self.url()),
                attribution: Some(format!("U.S. Census Bureau, {title}")),
                checked_on: Some("2026-12-29".into()),
                restrictions: vec![restriction],
                note: Some(format!(
                    "The use constraints in {}.shp.iso.xml require source credit in products and publications.",
                    self.stem()
                )),
            },
            attribution_required: true,
            columns,
            sample_rows: self.sample_rows(),
            elevation: None,
            detail: Some(format!("{title} · NAD83 (EPSG:4269)")),
            title,
            source_location: self.url(),
            network: NetworkDisclosure {
                destination_host: "www2.census.gov".into(),
                sends:
                    "National ZIP filename for this year, level and product. The area stays local."
                        .into(),
                can_reveal_area: false,
            },
            credential: CredentialNeed::None,
            feature_key: Some(FeatureKey {
                column: "GEOID".into(),
                scope: format!("{} {} geography", self.vintage, self.level),
                stability: format!(
                    "Match {}-digit text within this level and vintage only. Review a crosswalk before switching years.",
                    self.width()
                ),
            }),
            keywords: vec![
                self.level.clone(),
                "FIPS".into(),
                "boundaries".into(),
                "geography".into(),
                if self.product == "tiger" {
                    "detailed"
                } else {
                    "generalized"
                }
                .into(),
            ],
            estimate_basis:
                "Measured national ZIP bytes and DBF records before local intersection.".into(),
            pinned_assets: vec![ResolvedAsset {
                location: self.url(),
                bytes: Some(self.bytes),
                sha256: self.sha256.clone(),
                etag: None,
                last_modified: None,
                bbox: None,
                pinned: None,
                published_checksum: None,
                item: None,
            }],
            feature_count: Some(self.features),
            xyz: None,
            parts: None,
            part_index: vec![],
            service: None,
            unavailable: None,
        }
    }
}

/// Optional preflight evidence supplied for a separate statistics table.
/// Only facts about the key are needed. No row values are sent or echoed.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CensusTable {
    pub level: String,
    pub vintage: u16,
    pub geoid_text_width: Option<u8>,
    pub has_measure: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CensusRequest {
    pub level: String,
    pub vintage: u16,
    pub product: String,
    pub table: Option<CensusTable>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CensusChoice {
    pub dataset_id: String,
    pub product: String,
    pub label: String,
    pub bytes: u64,
    pub features: u64,
    pub coverage: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CensusReview {
    pub level: String,
    pub vintage: u16,
    pub available_years: Vec<u16>,
    pub choices: Vec<CensusChoice>,
    pub selected_id: String,
    pub precision: String,
    pub statistics: String,
    pub table_compatible: bool,
}

pub fn review(request: &CensusRequest) -> Result<CensusReview, CatalogError> {
    let invalid = |s: &str| CatalogError::InvalidRequest(s.into());
    if !matches!(request.level.as_str(), "state" | "county") {
        return Err(invalid(LEVELS));
    }
    let editions = || index().iter().filter(|a| a.level == request.level);
    let mut available_years: Vec<_> = editions().map(|a| a.vintage).collect();
    available_years.sort_unstable_by(|a, b| b.cmp(a));
    available_years.dedup();
    if !available_years.contains(&request.vintage) {
        return Err(invalid(
            "This Census vintage is missing from the offline index. Choose a listed year.",
        ));
    }
    let mut choices: Vec<_> = editions()
        .filter(|a| a.vintage == request.vintage)
        .collect();
    choices.sort_by_key(|a| std::cmp::Reverse(a.bytes));
    let selected = choices.iter().copied().find(|a| a.product == request.product)
        .ok_or_else(|| invalid("This Census product and scale are unavailable for that year. Choose a listed edition."))?;
    if let Some(table) = &request.table {
        if table.level != selected.level {
            return Err(invalid(
                "GEOID geography level mismatch. State and county keys cannot be joined.",
            ));
        }
        if table.vintage != selected.vintage {
            return Err(invalid(
                "GEOID vintage mismatch. Review a crosswalk before joining different years.",
            ));
        }
        if table.geoid_text_width.map(usize::from) != Some(selected.width()) {
            return Err(invalid(
                "GEOID must be fixed-width text including leading zeros.",
            ));
        }
        if !table.has_measure {
            return Err(invalid(
                "The separate table has no statistical measure to join.",
            ));
        }
    }
    Ok(CensusReview {
        level: selected.level.clone(),
        vintage: selected.vintage,
        available_years,
        choices: choices
            .into_iter()
            .map(|a| CensusChoice {
                dataset_id: format!("census.{}", a.slug()),
                product: a.product.clone(),
                label: a.label().into(),
                bytes: a.bytes,
                features: a.features,
                coverage: a.regions().into(),
            })
            .collect(),
        selected_id: format!("census.{}", selected.slug()),
        precision: PRECISION.into(),
        statistics: format!(
            "Boundaries contain no population measure. Review a separate {} {} statistics table with GEOLEVEL and VINTAGE fields. Join on GEOID as {}-digit text (for example {}). Keep ALAND and AWATER as separate whole-area measures in m².",
            selected.vintage,
            selected.level,
            selected.width(),
            if selected.width() == 5 { "01001" } else { "01" }
        ),
        table_compatible: request.table.is_some(),
    })
}

/// Rebase only to an explicit IPv4 loopback fixture origin. Retain all
/// release, digest and size checks for the actual ZIP.
pub fn rebased(base: &str) -> Result<BundledProvider, CatalogError> {
    let invalid = || {
        CatalogError::InvalidRequest("Census fixtures require an IPv4 loopback HTTP origin.".into())
    };
    let authority = base.strip_prefix("http://").ok_or_else(invalid)?;
    let addr = authority
        .parse::<std::net::SocketAddrV4>()
        .map_err(|_| invalid())?;
    if !addr.ip().is_loopback() || addr.port() == 0 {
        return Err(invalid());
    }
    let descriptors = index()
        .iter()
        .map(|a| {
            let mut d = a.descriptor();
            d.source_location = format!("{base}/{}.zip", a.stem());
            d.pinned_assets[0].location = d.source_location.clone();
            d.network.destination_host = authority.into();
            d
        })
        .collect();
    BundledProvider::new("census".into(), descriptors).ok_or_else(invalid)
}
