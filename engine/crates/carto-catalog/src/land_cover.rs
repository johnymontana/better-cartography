//! Versioned single-band products. Class codes are independent of map colour.
//! WorldCover addresses 3° files in the original 1/12000 degree grid.
use crate::{Estimate, Estimates, GeographicBounds};
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

pub const HOST: &str = "esa-worldcover.s3.eu-central-1.amazonaws.com";
pub const EDGE: i32 = 36000;
const PER_DEGREE: f64 = 12000.;
const LIMIT: u64 = 4_194_304;
pub const COMPARISON: &str = "Different methods or class definitions can mimic change. Require a documented crosswalk and validation before calculating forest change.";
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Classes,
    Percent,
    Count,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Legend {
    pub id: String,
    pub title: String,
    pub kind: Kind,
    pub method: String,
    pub credit: String,
    /// Native value, RGB hex colour, display name. Continuous values use descriptive stops.
    pub classes: Vec<(u16, String, String)>,
    pub source: String,
}

pub fn legends() -> &'static [Legend] {
    static DATA: OnceLock<Vec<Legend>> = OnceLock::new();
    DATA.get_or_init(|| {
        serde_json::from_str(include_str!("../assets/land-cover.json"))
            .expect("checked land-cover profiles")
    })
}
pub fn legend(id: &str) -> Option<&'static Legend> {
    legends().iter().find(|l| l.id == id)
}
impl Legend {
    /// Only these local class editions have an installed page-print policy.
    /// The host must separately confirm the selected file and these terms.
    pub fn local_print_licence(&self, date: &str) -> Option<crate::Licence> {
        let (name, url) = match self.id.as_str() {
            "worldcover.map-2020-v100" | "worldcover.map-2021-v200" => {
                ("CC BY 4.0", "https://creativecommons.org/licenses/by/4.0/")
            }
            "annual-nlcd.conus-2023" => (
                "USGS Annual NLCD Collection 1",
                "https://www.usgs.gov/information-policies-and-instructions/copyrights-and-credits",
            ),
            "corine.clc-2018" => (
                "Copernicus Land Monitoring Service",
                "https://land.copernicus.eu/en/data-policy",
            ),
            _ => return None,
        };
        if date.len() != 10 || crate::stac::validate_datetime(&format!("{date}T00:00:00Z")).is_err()
        {
            return None;
        }
        Some(crate::Licence {
            status: crate::LicenceStatus::Known,
            name: Some(name.into()),
            url: Some(url.into()),
            attribution: Some(self.credit.clone()),
            checked_on: Some(date.into()),
            restrictions: vec![],
            note: Some("The user confirmed this local edition and its print terms. Print only with the visible edition credit. Describe modifications. The publisher of the selected file was not independently verified.".into()),
            publication: Some(crate::PublicationReview {
                release_id: self.method.clone(),
                printing: Some(true),
                embedding: None,
                redistribution: None,
            }),
        })
    }

    pub fn accepts(&self, raw: u16) -> bool {
        match self.kind {
            Kind::Classes => self.classes.iter().any(|c| c.0 == raw),
            Kind::Percent => raw <= 100,
            Kind::Count => raw < u16::MAX,
        }
    }
    pub fn comparable(&self, other: &Self) -> bool {
        self.kind == other.kind && self.method == other.method && self.classes == other.classes
    }
}

/// Recheck the exact local import, approved terms and installed palette on
/// every export. An edition name, a saved credit or a matching code is not
/// sufficient to authorize a print. Other uses receive no publication grant.
pub(crate) fn local_print_rights(source: &crate::SourceSnapshot) -> Option<crate::EditionRights> {
    use crate::UseDecision::{Allowed, Conditional};
    use sha2::{Digest, Sha256};
    let edition = legend(&source.dataset_id)?;
    let licence = edition.local_print_licence(&source.retrieved_on)?;
    let saved = source.class_legend.as_ref()?;
    let digest = source
        .transformations
        .first()?
        .strip_prefix("Local source SHA-256 ")?;
    if digest.len() != 64
        || !digest
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        || source.plan_id != format!("{:x}", Sha256::digest(format!("{}:{digest}", edition.id)))
        || source.provider_id != edition.id.split_once('.')?.0
        || source.licence != licence
        || source.attribution != licence.attribution
        || !source.release.pinned
        || source.release.id != edition.method
        || source.requested_detail.as_ref() != Some(&edition.method)
        || source.delivered_detail.as_ref() != Some(&edition.method)
        || source.completeness != crate::Completeness::Complete
        || source.credential != crate::CredentialRef::None
        || !source.resolved_assets.is_empty()
        || !source.requested_area.is_canonical()
        || source.delivered_area.as_ref() != Some(&source.requested_area.bounds)
        || saved.dataset_id != edition.id
        || saved.classes != edition.classes
    {
        return None;
    }
    Some(crate::EditionRights {
        viewing: Allowed,
        processing: Allowed,
        caching: Allowed,
        printing: Conditional,
        notice: Some("Print the page with the visible land cover credit. The local print review does not authorize embedding or redistribution.".into()),
        ..Default::default()
    })
}

/// Pixel coordinates increase east and south from (0°,0°). Bounds are half-open.
#[derive(Clone, Copy, Debug)]
pub struct Window {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}
impl Window {
    pub fn width(self) -> usize {
        (self.right - self.left) as usize
    }
    pub fn height(self) -> usize {
        (self.bottom - self.top) as usize
    }
    pub fn bounds(self) -> GeographicBounds {
        GeographicBounds {
            west: self.left as f64 / PER_DEGREE,
            north: -(self.top as f64) / PER_DEGREE,
            east: self.right as f64 / PER_DEGREE,
            south: -(self.bottom as f64) / PER_DEGREE,
        }
    }
    pub fn tiles(self) -> Vec<Window> {
        let mut result = Vec::new();
        for y in self.top.div_euclid(EDGE)..=(self.bottom - 1).div_euclid(EDGE) {
            for x in self.left.div_euclid(EDGE)..=(self.right - 1).div_euclid(EDGE) {
                result.push(Window {
                    left: x * EDGE,
                    top: y * EDGE,
                    right: (x + 1) * EDGE,
                    bottom: (y + 1) * EDGE,
                });
            }
        }
        result
    }
    pub fn asset(self, id: &str) -> Option<String> {
        let (year, version) = match id {
            "worldcover.map-2020-v100" => (2020, "v100"),
            "worldcover.map-2021-v200" => (2021, "v200"),
            _ => return None,
        };
        let (lat, lon) = (-self.bottom / 12000, self.left / 12000);
        let tile = format!(
            "{}{:02}{}{:03}",
            if lat >= 0 { 'N' } else { 'S' },
            lat.abs(),
            if lon >= 0 { 'E' } else { 'W' },
            lon.abs()
        );
        Some(format!(
            "https://{HOST}/{version}/{year}/map/ESA_WorldCover_10m_{year}_{version}_{tile}_Map.tif"
        ))
    }
}
pub fn grid(b: &GeographicBounds) -> Result<Window, &'static str> {
    if !(b.west >= -180.
        && b.east <= 180.
        && b.west < b.east
        && b.south >= -90.
        && b.north <= 90.
        && b.south < b.north)
    {
        return Err("Select a valid rectangle in longitude and latitude.");
    }
    let low = |x: f64| (x * PER_DEGREE + 1e-7).floor() as i32;
    let high = |x: f64| (x * PER_DEGREE - 1e-7).ceil() as i32;
    let w = Window {
        left: low(b.west),
        top: low(-b.north),
        right: high(b.east),
        bottom: high(-b.south),
    };
    if w.left >= w.right
        || w.top >= w.bottom
        || (w.right - w.left) > 8192
        || (w.bottom - w.top) > 8192
        || w.width() as u64 * w.height() as u64 > LIMIT
    {
        return Err(
            "Choose a nonempty extent of up to 4,194,304 WorldCover pixels and 8,192 per side.",
        );
    }
    Ok(w)
}
pub(crate) fn estimate(b: &GeographicBounds) -> Estimates {
    let w = match grid(b) {
        Ok(w) => w,
        Err(e) => return Estimates::unknown(e),
    };
    Estimates {
        tiles: Some(Estimate::known_with(
            w.tiles().len() as u64,
            "3° grid cells. Land-only tile availability is verified on Add.",
        )),
        disk_bytes: Estimate::known_with(
            (w.width() * w.height()) as u64,
            "Raw class bytes before compression and GeoTIFF metadata.",
        ),
        ..Estimates::unknown(
            "The job reads only the required GeoTIFF ranges. Their sizes depend on compression.",
        )
    }
}

/// A bounded response for inspection. A matching vocabulary alone does not
/// make two observation methods comparable.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CoverReview {
    pub legend: Legend,
    pub editions: Vec<String>,
    pub compare_with: Option<String>,
    pub comparable: Option<bool>,
    pub guidance: String,
}
pub fn review(id: &str, other: Option<&str>) -> Result<CoverReview, &'static str> {
    let missing = "Choose a listed edition with a versioned land cover or water legend.";
    let current = legend(id).ok_or(missing)?;
    let comparable = match other {
        Some(t) => Some(current.comparable(legend(t).ok_or(missing)?)),
        None => None,
    };
    Ok(CoverReview {
        legend: current.clone(),
        editions: legends().iter().map(|l| l.id.clone()).collect(),
        compare_with: other.map(str::to_owned),
        comparable,
        guidance: if comparable == Some(true) {
            "The legend and method match. Check grid alignment, observation dates and validity before comparing cells.".into()
        } else {
            COMPARISON.into()
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn land_cover_grid_edges_and_limits() {
        let mut b = GeographicBounds {
            west: -105.3,
            north: 40.02,
            east: -105.28,
            south: 40.,
        };
        let w = grid(&b).unwrap();
        assert_eq!((w.width(), w.height()), (240, 240));
        assert_eq!(
            w.tiles()[0].asset("worldcover.map-2021-v200").unwrap(),
            format!("https://{HOST}/v200/2021/map/ESA_WorldCover_10m_2021_v200_N39W108_Map.tif")
        );
        b.west = -0.01;
        b.east = 0.;
        b.north = 0.;
        b.south = -0.01;
        let t = grid(&b).unwrap().tiles();
        assert_eq!(t.len(), 1);
        assert!(
            t[0].asset("worldcover.map-2020-v100")
                .unwrap()
                .ends_with("S03W003_Map.tif")
        );
        b.east = 0.01;
        b.north = 0.01;
        assert_eq!(grid(&b).unwrap().tiles().len(), 4);
        b.east = 180.;
        assert!(grid(&b).is_err());
    }
    #[test]
    fn land_cover_profiles_preserve_domain_and_method() {
        for l in legends() {
            assert!(l.classes.windows(2).all(|t| t[0].0 < t[1].0));
            if l.kind == Kind::Classes {
                let legend = carto_core::raster_style::ClassLegend {
                    dataset_id: l.id.clone(),
                    classes: l.classes.clone(),
                };
                assert!(legend.style().is_some(), "unusable class legend: {}", l.id);
            }
            for (_, hex, label) in &l.classes {
                assert!(carto_core::style::Color::from_hex(hex).is_ok() && !label.is_empty());
            }
        }
        let wc = legend("worldcover.map-2021-v200").unwrap();
        assert!(wc.accepts(95) && !wc.accepts(0) && !wc.accepts(11));
        assert!(!wc.comparable(legend("worldcover.map-2020-v100").unwrap()));
        assert!(legend("jrc.history-2021").unwrap().accepts(0));
        assert!(!legend("jrc.occurrence").unwrap().accepts(101));
        assert!(legend("jrc.observations").unwrap().accepts(101));
        assert!(legend("corine.clc-2018").unwrap().accepts(523));
    }
}
