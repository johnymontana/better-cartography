//! Reviewed regional distributions. A public record, service URL or
//! alternate format carries no grant to fetch or to republish a file.
use crate::GeographicBounds;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::OnceLock;

pub const QC: &str = "qc.bassins";
pub const NZ: &str = "linz.rivers-50327";
pub const AU: &str = "dea.shorelines";
pub const AFRICA: &str = "deafrica.clear-2023";
pub const BRASIL: &str = "mapbiomas.cover-11";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RegionalSource {
    pub dataset_id: String,
    pub title: String,
    pub aliases: String,
    pub language: String,
    pub publisher: String,
    pub edition: String,
    pub delivery: String,
    pub host: String,
    pub limits: String,
    pub bounds: GeographicBounds,
    pub terms: String,
    pub credit: String,
}

pub fn sources() -> &'static [RegionalSource] {
    static LIST: OnceLock<Vec<RegionalSource>> = OnceLock::new();
    LIST.get_or_init(|| {
        serde_json::from_str(include_str!("../assets/regions.json"))
            .expect("reviewed regional inventory")
    })
}

pub fn source(id: &str) -> Option<&'static RegionalSource> {
    sources().iter().find(|r| r.dataset_id == id)
}

/// The reviewed single-feature extracts. Other pilots require user selection.
pub fn sample(id: &str) -> Option<&'static [u8]> {
    match id {
        QC => Some(include_bytes!("../assets/regional-ca-file.geojson")),
        AU => Some(include_bytes!("../assets/regional-au-data.geojson")),
        _ => None,
    }
}

/// The installed basin and shoreline are a polygon and a multi-line string.
/// Both contain one level of parts above the WGS84 coordinate pairs.
fn read_sample(id: &str) -> Option<(String, GeographicBounds)> {
    let bytes = sample(id)?;
    let file: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let parts = file["features"][0]["geometry"]["coordinates"].as_array()?;
    let mut b = GeographicBounds {
        west: 180.,
        south: 90.,
        east: -180.,
        north: -90.,
    };
    for part in parts {
        for point in part.as_array()? {
            let (x, y) = (point[0].as_f64()?, point[1].as_f64()?);
            b.west = b.west.min(x);
            b.south = b.south.min(y);
            b.east = b.east.max(x);
            b.north = b.north.max(y);
        }
    }
    if !b.is_valid() {
        return None;
    }
    Some((format!("{:x}", Sha256::digest(bytes)), b))
}

fn sample_evidence(id: &str) -> Option<&'static (String, GeographicBounds)> {
    type Evidence = OnceLock<Option<(String, GeographicBounds)>>;
    static BASIN: Evidence = OnceLock::new();
    static COAST: Evidence = OnceLock::new();
    let cache = match id {
        QC => &BASIN,
        AU => &COAST,
        _ => return None,
    };
    cache.get_or_init(|| read_sample(id)).as_ref()
}

fn words(s: &str) -> Vec<String> {
    // These six pilots use Latin names. Fold both NFC and decomposed
    // keyboard input before splitting, and keep dotted versions intact.
    let folded: String = icu_normalizer::DecomposingNormalizer::new_nfd()
        .normalize_iter(s.chars())
        .filter(|c| !('\u{0300}'..='\u{036f}').contains(c))
        .collect();
    folded
        .split(|c: char| !c.is_alphanumeric() && c != '.')
        .map(|s| s.trim_matches('.'))
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// Only a name can identify a pilot. Every remaining word must describe
/// that same distribution, including any requested layer, band or edition.
fn matches_request(row: &RegionalSource, tokens: &[String]) -> bool {
    let labels = words(&format!("{} {} {}", row.title, row.aliases, row.publisher));
    let qualifiers = match row.dataset_id.as_str() {
        QC => "canadian basins watershed ckan geojson 2026",
        crate::swiss::ID => "swiss production stac survey surveys",
        NZ => "geojson export 50327 448226 2026",
        AU => "australian digital earth shoreline coastline geojson nt02 1999 3.1.0",
        AFRICA => "african summary annual counts observation geotiff 2023",
        BRASIL => "brazilian cover classes class annual geotiff 11 2024",
        _ => return false,
    };
    let mut named = false;
    let mut it = tokens.iter().map(String::as_str);
    while let Some(word) = it.next() {
        match word {
            "find" | "get" | "show" | "me" | "the" | "please" | "in" | "from" | "for" | "of"
            | "data" | "dataset" | "a" | "de" | "du" | "au" | "en" | "pour" | "do" | "no"
            | "em" => {}
            "collection" | "colecao" if row.dataset_id == BRASIL && it.next() == Some("11") => {}
            // A version number or publication year cannot select a layer.
            "layer" if row.dataset_id == NZ && it.next() == Some("50327") => {}
            "version" if row.dataset_id == NZ && it.next() == Some("448226") => {}
            "version" if row.dataset_id == AU && it.next() == Some("3.1.0") => {}
            "epsg" => {
                let Some((_, crs)) = row.delivery.split_once("EPSG:") else {
                    return false;
                };
                if it.next() != crs.split(|c: char| !c.is_ascii_digit()).next() {
                    return false;
                }
            }
            _ if !word.bytes().all(|b| b.is_ascii_digit()) && labels.iter().any(|s| s == word) => {
                named |= word.len() > 2
                    && !matches!(word, "new" | "digital" | "earth" | "use" | "annual");
            }
            _ if qualifiers.split_whitespace().any(|s| s == word) => {}
            _ => return false,
        }
    }
    named
}

/// A unique regional result is required. Never guess an edition or accept a
/// URL supplied in place of a distribution. The host asks separately for Add.
pub fn lookup(terms: &str) -> Result<&'static RegionalSource, &'static str> {
    // The installed LINZ title includes the map scale "1:50k". Only an
    // exact trusted title can bypass the punctuation check for free text.
    if let Some(row) = sources().iter().find(|row| row.title == terms) {
        return Ok(row);
    }
    if terms.len() > 200
        || terms.contains(['?', ':', '/', '\\', '@', '=', '&', '%'])
        || terms.chars().any(char::is_control)
    {
        return Err("Search by region and product, without a URL or credentials.");
    }
    if let Some(row) = source(terms) {
        return Ok(row);
    }
    let tokens = words(terms);
    let mut found = sources().iter().filter(|r| matches_request(r, &tokens));
    let first = found
        .next()
        .ok_or("No verified regional distribution matches this request.")?;
    if found.next().is_some() {
        return Err("Choose one region before reviewing a distribution.");
    }
    Ok(first)
}

impl RegionalSource {
    pub fn verify(&self, distribution: &str, area: &GeographicBounds) -> Result<(), &'static str> {
        if source(&self.dataset_id) != Some(self) || self.delivery != distribution {
            return Err(
                "Only the reviewed distribution and terms are permitted. Metadata cannot authorize acquisition.",
            );
        }
        if !area.is_valid() || !self.bounds.contains(area) {
            return Err("The selection extends beyond this pilot. Choose a smaller area.");
        }
        Ok(())
    }
}

#[test]
fn regional_discovery_checks_each_distribution_and_edge() {
    for (phrase, id) in [
        ("Get hydrographie in Québec", QC),
        ("Höhenmodell", crate::swiss::ID),
        ("awa", NZ),
        ("Australian shorelines", AU),
        ("eau Afrique", AFRICA),
        ("Get WOfS count_clear 2023", AFRICA),
        ("WOfS annual observations EPSG 6933", AFRICA),
        ("Get DEAfrica", AFRICA),
        ("Get Digital Earth Africa water", AFRICA),
        ("Get DEA Coastlines", AU),
        ("Get hydrographie from Québec", QC),
        ("Get MapBiomas land cover", BRASIL),
        ("MapBiomas Brasil Coleção 11 2024", BRASIL),
        ("cobertura", BRASIL),
    ] {
        let r = lookup(phrase).unwrap();
        assert_eq!(r.dataset_id, id);
        assert!(r.verify(&r.delivery, &r.bounds).is_ok());
        assert!(r.verify("HTML", &r.bounds).is_err());
        let mut outside = r.bounds;
        outside.west -= 0.0001;
        assert!(r.verify(&r.delivery, &outside).is_err());
        let mut tampered = r.clone();
        tampered.terms.clear();
        assert!(tampered.verify(&r.delivery, &r.bounds).is_err());
    }
    assert!(lookup("https://example.invalid/?token=hidden").is_err());
    for terms in [
        "WOfS https%3A%2F%2Fexample.invalid",
        r"LINZ C\files\lines",
        "WOfS count_wet",
        "DEAfrica frequency",
        "Water Observations 2022",
        "MapBiomas Brasil 2023",
        "MapBiomas Collection 10",
        "Brasil Coleção 9",
    ] {
        assert!(lookup(terms).is_err(), "{terms}");
    }
    assert!(lookup("Quebec Brasil").is_err());
}

#[test]
fn regional_names_keep_the_requested_place_band_and_edition() {
    for row in sources() {
        assert_eq!(lookup(&row.title), Ok(row));
        assert_eq!(lookup(&row.dataset_id), Ok(row));
    }
    for (phrase, id) in [
        ("Hydrographie à Que\u{301}bec", QC),
        ("Find Ho\u{308}henmodell", crate::swiss::ID),
        ("Modèle numérique de terrain Suisse", crate::swiss::ID),
        ("Get LINZ layer 50327 version 448226", NZ),
        ("LINZ 50327", NZ),
        ("LINZ Layer 50327", NZ),
        ("Toitu Te Whenua awa", NZ),
        ("Digital Earth Australia Coastlines 1999", AU),
        ("DEA shorelines version 3.1.0", AU),
        ("Água África 2023", AFRICA),
        ("WOfS annual summary count_clear 2023", AFRICA),
        ("MapBiomas Collection 11 2024", BRASIL),
        (
            "Cobertura e Uso da Terra do Brasil Colec\u{327}a\u{303}o 11",
            BRASIL,
        ),
    ] {
        assert_eq!(
            lookup(phrase).map(|r| r.dataset_id.as_str()),
            Ok(id),
            "{phrase}"
        );
    }
    for phrase in [
        "Get hydrographie in Ontario",
        "Get roads in Québec",
        "Hydrographie Québec 2024",
        "Hydrographie Québec HTML",
        "Get OSM shorelines",
        "Get Swiss rivers",
        "LINZ 50328",
        "LINZ layer 448226",
        "LINZ layer 2026 version 448226",
        "LINZ layer 50327 layer 448226",
        "LINZ layer",
        "LINZ version 50327",
        "LINZ 50327 version 448225",
        "NZ River Centrelines (Topo, 1:50k) https://example.invalid",
        "DEA Coastlines 2023",
        "DEA shorelines version 3.0.1",
        "WOfS count_total",
        "WOfS EPSG 4326",
        "WOfS EPSG 693",
        "MapBiomas Coleção v10",
        "MapBiomas Collection 11.1",
        "MapBiomas Collection 2024",
        "MapBiomas Collection 11 2022",
        "2024",
    ] {
        assert!(lookup(phrase).is_err(), "{phrase}");
    }
}

impl RegionalSource {
    /// Rights come from the installed edition. The user identifies exported
    /// chips, whose original publication cannot be proved from a value range.
    pub fn licence(&self) -> crate::Licence {
        crate::Licence {
            publication: None,
            status: crate::LicenceStatus::Known,
            name: Some(self.terms.clone()),
            attribution: Some(self.credit.clone()),
            url: Some("https://creativecommons.org/licenses/by/4.0/".into()),
            checked_on: Some("2026-12-29".into()),
            restrictions: vec![],
            note: Some(format!(
                "Only {} · {} from {}. Retain credit and indicate changes.",
                self.edition, self.delivery, self.host
            )),
        }
    }

    pub fn plan_id(&self, digest: &str) -> String {
        format!(
            "{:x}",
            Sha256::digest(format!("{}:{digest}", self.dataset_id))
        )
    }

    // Recheck the original input receipt, never a local path. A matching
    // digest binds this declaration to the reviewed chip, not its publisher.
    fn matches_input(&self, snapshot: &crate::SourceSnapshot) -> bool {
        let digest = match self.dataset_id.as_str() {
            NZ => snapshot
                .transformations
                .get(1)
                .and_then(|line| line.strip_prefix(&format!("{} · SHA-256 ", self.host))),
            BRASIL | AFRICA => snapshot
                .transformations
                .first()
                .and_then(|line| line.strip_prefix("Local source SHA-256 ")),
            _ => None,
        };
        digest.is_some_and(|value| {
            value.len() == 64
                && value
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                && snapshot.plan_id == self.plan_id(value)
        })
    }

    /// The host records the scope of the import in both the release and the
    /// delivery. Editing a receipt cannot turn an excerpt into a full release.
    pub fn vector_detail(&self) -> &'static str {
        if self.dataset_id == NZ {
            "Local export selected by the user. Provider identity and edition are user declarations."
        } else {
            "One feature excerpt. This is not complete regional coverage."
        }
    }

    fn matches_vector(&self, snapshot: &crate::SourceSnapshot) -> bool {
        let area = &snapshot.requested_area;
        if snapshot.class_legend.is_some()
            || snapshot.delivered_detail.as_deref() != Some(self.vector_detail())
            || snapshot.release.note != snapshot.delivered_detail
            || area.source_extent != area.bounds.to_bbox()
            || snapshot.transformations.len() != 2
            || snapshot.transformations[0] != self.limits
        {
            return false;
        }
        if self.dataset_id == NZ {
            let count_ok = matches!(snapshot.delivered_count, Some(1..=2000));
            return count_ok && self.matches_input(snapshot);
        }
        let Some((digest, b)) = sample_evidence(&self.dataset_id) else {
            return false;
        };
        // Allow the last decimal places to round differently in GDAL and JSON.
        let a = &area.bounds;
        snapshot.delivered_count == Some(1)
            && snapshot.plan_id == self.plan_id(digest)
            && snapshot.transformations[1] == format!("{} · SHA-256 {}", self.host, digest)
            && (a.west - b.west).abs() < 1e-10
            && (a.south - b.south).abs() < 1e-10
            && (a.east - b.east).abs() < 1e-10
            && (a.north - b.north).abs() < 1e-10
    }

    fn matches_delivery(&self, snapshot: &crate::SourceSnapshot) -> bool {
        let crs = if self.dataset_id == AFRICA {
            "EPSG:6933"
        } else {
            "EPSG:4326"
        };
        let area = &snapshot.requested_area;
        let crate::AreaKind::Place {
            name,
            provider,
            bounds,
        } = &area.kind
        else {
            return false;
        };
        let expected = match self.dataset_id.as_str() {
            QC | AU | NZ => self.title.as_str(),
            _ => "Local chip",
        };
        if area.source_crs != crs
            || area.footprint.is_some()
            || provider != "manual"
            || name != expected
            || *bounds != area.bounds
        {
            return false;
        }
        match self.dataset_id.as_str() {
            QC | AU | NZ => self.matches_vector(snapshot),
            BRASIL | AFRICA => {
                self.matches_input(snapshot)
                    && snapshot.delivered_count.is_none()
                    && snapshot.delivered_detail.as_deref() == Some(self.edition.as_str())
                    && match (&snapshot.class_legend, self.dataset_id.as_str()) {
                        (Some(saved), BRASIL) => {
                            saved.dataset_id == BRASIL
                                && crate::land_cover::legend(BRASIL)
                                    .is_some_and(|l| l.classes == saved.classes)
                        }
                        (None, AFRICA) => true,
                        _ => false,
                    }
            }
            _ => false,
        }
    }
}

/// The Swiss survey already carries a descriptor and follows the standard
/// installed-edition check. Local extracts may only print with the exact credit.
pub(crate) fn rights(snapshot: &crate::SourceSnapshot) -> Option<crate::EditionRights> {
    use crate::UseDecision::{Allowed, Conditional};
    let r = source(&snapshot.dataset_id)?;
    let area = snapshot.delivered_area.as_ref()?;
    if r.dataset_id.split_once('.')?.0 != snapshot.provider_id
        || r.verify(snapshot.requested_detail.as_deref()?, area)
            .is_err()
        || !snapshot.requested_area.is_canonical()
        || snapshot.requested_area.bounds != *area
        || !r.matches_delivery(snapshot)
        || !snapshot.release.pinned
        || snapshot.release.id != r.edition
        || snapshot.licence != r.licence()
        || snapshot.attribution.as_deref() != Some(r.credit.as_str())
        || snapshot.completeness != crate::Completeness::Complete
        || snapshot.credential != crate::CredentialRef::None
        || !snapshot.resolved_assets.is_empty()
        || snapshot.feature_key.is_some()
        || snapshot.firms.is_some()
        || snapshot.overture.is_some()
        || snapshot.survey.is_some()
        || snapshot.lookout.is_some()
        || snapshot.imagery.is_some()
        || snapshot.ogc_imagery.is_some()
    {
        return None;
    }
    Some(crate::EditionRights {
        viewing: Allowed,
        processing: Allowed,
        caching: Allowed,
        printing: Conditional,
        notice: Some("Print with the visible regional credit. Verify the original edition of user-selected exports. Data redistribution is unavailable.".into()),
        ..Default::default()
    })
}

#[test]
fn regional_receipts_use_reviewed_extracts_and_legends() {
    for id in [QC, AU] {
        let data: serde_json::Value = serde_json::from_slice(sample(id).unwrap()).unwrap();
        assert_eq!(data["type"], "FeatureCollection");
        assert_eq!(data["features"].as_array().unwrap().len(), 1);
    }
    for id in [NZ, AFRICA, BRASIL, crate::swiss::ID] {
        assert!(sample(id).is_none());
    }
    let credit = &source(NZ).unwrap().credit;
    assert!(credit.contains(
        "Contains data sourced from the LINZ Data Service licensed for reuse under CC BY 4.0"
    ));
    assert!(credit.contains("Adapted to WGS84 GeoJSON"));
    for id in [AFRICA, BRASIL] {
        let r = source(id).unwrap();
        let l = crate::land_cover::legend(id).unwrap();
        assert_eq!(l.method, r.edition);
        assert_eq!(l.credit, r.credit);
        assert_eq!(l.kind == crate::land_cover::Kind::Classes, id == BRASIL);
    }
}
