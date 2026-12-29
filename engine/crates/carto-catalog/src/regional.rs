//! Reviewed regional distributions. A public record, service URL or
//! alternate format carries no grant to fetch or to republish a file.
use crate::GeographicBounds;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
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

fn words(s: &str) -> Vec<String> {
    crate::catalog::tokens(s)
        .into_iter()
        .map(|s| {
            s.replace(['é', 'è', 'ê'], "e")
                .replace('á', "a")
                .replace('ç', "c")
        })
        .collect()
}

/// A unique regional result is required. Never guess an edition or accept a
/// URL supplied in place of a distribution. The host asks separately for Add.
pub fn lookup(terms: &str) -> Result<&'static RegionalSource, &'static str> {
    if terms.len() > 200
        || terms.contains(['?', ':', '/', '@', '=', '&'])
        || terms.chars().any(char::is_control)
    {
        return Err("Search by region and product, without a URL or credentials.");
    }
    if let Some(row) = source(terms) {
        return Ok(row);
    }
    let tokens = words(terms);
    let mut found = sources().iter().filter(|r| {
        let labels = words(&format!("{} {} {}", r.title, r.aliases, r.publisher));
        tokens.iter().any(|s| s.len() > 2 && labels.contains(s))
    });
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
    assert!(lookup("Quebec Brasil").is_err());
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
                "Only {} · {}. Retain credit and indicate changes.",
                self.edition, self.delivery
            )),
        }
    }
}

/// The Swiss survey already carries a descriptor and follows the standard
/// installed-edition check. Local extracts may only print with the exact credit.
pub(crate) fn rights(snapshot: &crate::SourceSnapshot) -> Option<crate::EditionRights> {
    use crate::UseDecision::{Allowed, Conditional};
    let r = source(&snapshot.dataset_id)?;
    let area = snapshot.delivered_area.as_ref()?;
    if !matches!(r.dataset_id.as_str(), QC | NZ | AU | AFRICA | BRASIL)
        || !r
            .dataset_id
            .starts_with(&format!("{}.", snapshot.provider_id))
        || r.verify(&r.delivery, area).is_err()
        || !snapshot.release.pinned
        || snapshot.release.id != r.edition
        || snapshot.licence != r.licence()
        || snapshot.attribution.as_deref() != Some(r.credit.as_str())
        || !snapshot.resolved_assets.is_empty()
        || snapshot.imagery.is_some()
        || snapshot.ogc_imagery.is_some()
    {
        return None;
    }
    Some(crate::EditionRights{
        viewing:Allowed,processing:Allowed,caching:Allowed,printing:Conditional,
        notice:Some("Print with the visible regional credit. Verify the original edition of user-selected exports. Data redistribution is unavailable.".into()),
        ..Default::default()
    })
}
