//! Transcribed source facts. Matching a roster name to a physical station is a
//! separate curatorial decision. This manifest never sets project membership.
use carto_core::lookout_evidence::{DateQualifier, EvidenceDate, OperationalStatus};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SeasonSource {
    pub title: String,
    pub url: String,
    pub locator: String,
    pub sha256: String,
    pub retrieved: String,
    pub limits: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PublishedPosition {
    pub source: String,
    pub longitude: f64,
    pub latitude: f64,
    pub datum: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SeasonObservation {
    pub id: String,
    pub name: String,
    pub jurisdiction: String,
    pub source: String,
    pub year: u16,
    pub status: OperationalStatus,
    pub candidate_ids: Vec<String>,
    pub start: Option<String>,
    pub end: Option<String>,
    pub state_lead: Option<String>,
    pub note: Option<String>,
    pub position: Option<PublishedPosition>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SeasonManifest {
    pub version: u32,
    pub title: String,
    pub scope: String,
    pub gaps: Vec<String>,
    pub sources: BTreeMap<String, SeasonSource>,
    pub observations: Vec<SeasonObservation>,
}
fn day(s: &str) -> Option<EvidenceDate> {
    let mut parts = s.split('-');
    let (year, month, day) = (parts.next()?, parts.next()?, parts.next()?);
    if (year.len(), month.len(), day.len()) != (4, 2, 2) || parts.next().is_some() {
        return None;
    }
    let d = EvidenceDate {
        year: year.parse().ok()?,
        month: Some(month.parse().ok()?),
        day: Some(day.parse().ok()?),
        qualifier: DateQualifier::Reported,
    };
    d.calendar_bounds().ok()?;
    Some(d)
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SeasonLinkDraft {
    pub observation_id: String,
    pub identity_reason: String,
    pub record: carto_core::lookout_evidence::LookoutRecord,
}
impl SeasonManifest {
    /// Attach a fact to an explicitly identified local draft. Only the geographic
    /// curation command can publish it. Do not infer a continuous shift or an eye height.
    pub fn propose(
        &self,
        draft: SeasonLinkDraft,
    ) -> Result<carto_core::lookout_evidence::LookoutRecord, String> {
        use carto_core::lookout_evidence::{Citation, Confidence, OperatingEpisode};
        let fact = self
            .observations
            .iter()
            .find(|r| r.id == draft.observation_id)
            .ok_or("Choose a published season observation.")?;
        let source = self
            .sources
            .get(&fact.source)
            .ok_or("The observation has no source citation.")?;
        let reason = draft.identity_reason.trim();
        if reason.is_empty() {
            return Err("Record how you identified this physical site.".into());
        }
        let id = format!("reference.{}", fact.id);
        let mut record = draft.record;
        if record.episodes.contains_key(&id) || record.citations.contains_key(&id) {
            return Err(
                "This source observation is already present. Inspect the existing citation.".into(),
            );
        }
        record.citations.insert(
            id.clone(),
            Citation {
                citation: format!(
                    "{}. {} Station {}. Retrieved {}. SHA-256 {}",
                    source.title, source.locator, fact.name, source.retrieved, source.sha256
                ),
                url: Some(source.url.clone()),
                observed: None,
                confidence: Confidence::Documented,
                reviewer_note: Some(reason.to_owned()),
            },
        );
        record.episodes.insert(
            id.clone(),
            OperatingEpisode {
                structure_id: None,
                status: fact.status,
                first_operated: fact.start.as_deref().and_then(day),
                last_operated: fact.end.as_deref().and_then(day),
                observed_on: Some(EvidenceDate {
                    year: fact.year,
                    month: None,
                    day: None,
                    qualifier: DateQualifier::Reported,
                }),
                continuous: false,
                citation_id: id,
            },
        );
        record.validate()?;
        Ok(record)
    }
    fn validate(&self) -> Result<(), String> {
        if self.version != 1
            || self.scope.is_empty()
            || self.title.is_empty()
            || self.gaps.is_empty()
        {
            return Err("Missing season manifest scope or coverage limits.".into());
        }
        let inventory = crate::lookout::bundled_extract().verified_inventory()?;
        let candidates: BTreeSet<_> = inventory
            .records
            .iter()
            .map(|r| r.site_id.as_str())
            .collect();
        for source in self.sources.values() {
            if source.title.is_empty()
                || source.locator.is_empty()
                || source.limits.is_empty()
                || !source.url.starts_with("https://")
                || source.sha256.len() != 64
                || !source
                    .sha256
                    .bytes()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
                || day(&source.retrieved).is_none()
            {
                return Err(format!("Incomplete source citation for {}", source.title));
            }
        }
        let mut ids = BTreeSet::new();
        for r in &self.observations {
            let dates = match (&r.start, &r.end) {
                (None, None) => true,
                (Some(a), Some(b)) => {
                    a <= b
                        && [a, b]
                            .iter()
                            .all(|s| day(s).is_some_and(|v| v.year == r.year))
                }
                _ => false,
            };
            if r.id.is_empty()
                || !ids.insert(&r.id)
                || r.name.is_empty()
                || r.jurisdiction.is_empty()
                || !self.sources.contains_key(&r.source)
                || !(1..=9999).contains(&r.year)
                || !dates
                || !matches!(
                    r.status,
                    OperationalStatus::Staffed | OperationalStatus::Unstaffed
                )
                || r.candidate_ids
                    .iter()
                    .any(|id| !candidates.contains(id.as_str()))
                || r.position.as_ref().is_some_and(|p| {
                    !self.sources.contains_key(&p.source)
                        || p.datum.is_empty()
                        || !(-180.0..=180.0).contains(&p.longitude)
                        || !(-90.0..=90.0).contains(&p.latitude)
                })
            {
                return Err(format!(
                    "Incomplete or contradictory season observation {}",
                    r.id
                ));
            }
        }
        Ok(())
    }
}
pub fn documented_seasons() -> Result<&'static SeasonManifest, String> {
    static SEASONS: LazyLock<Result<SeasonManifest, String>> = LazyLock::new(|| {
        let manifest: SeasonManifest = serde_json::from_str(include_str!(
            "../assets/lookouts/montana-staffing-seasons.json"
        ))
        .map_err(|e| e.to_string())?;
        manifest.validate()?;
        Ok(manifest)
    });
    SEASONS.as_ref().map_err(Clone::clone)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn real_season_manifest_keeps_undated_shifts_and_unlocated_stations() {
        let m = documented_seasons().unwrap();
        let historical: Vec<_> = m.observations.iter().filter(|r| r.year == 1966).collect();
        assert_eq!(historical.len(), 21);
        assert!(historical.iter().all(|r| r.start.is_none()
            && r.end.is_none()
            && r.status == OperationalStatus::Staffed));
        assert_eq!(
            historical
                .iter()
                .filter(|r| r.candidate_ids.is_empty())
                .count(),
            7
        );
        assert_eq!(
            historical.iter().filter(|r| r.position.is_some()).count(),
            6
        );
        let b: Vec<_> = m
            .observations
            .iter()
            .filter(|r| r.source == "bnf24")
            .collect();
        assert_eq!(
            b.iter()
                .filter(|r| r.start.is_some() && r.status == OperationalStatus::Staffed)
                .count(),
            9
        );
        assert_eq!(
            b.iter()
                .filter(|r| r.status == OperationalStatus::Unstaffed)
                .count(),
            1
        );
        assert_eq!(
            b.iter()
                .filter(|r| r.state_lead.as_deref() == Some("ID"))
                .count(),
            3
        );
        let st = b
            .iter()
            .find(|r| r.id == "bitterroot-2024-saint-marys-peak")
            .unwrap();
        assert_eq!(st.start.as_deref(), Some("2024-07-18"));
        assert_eq!(st.end.as_deref(), Some("2024-08-26"));
        assert!(st.candidate_ids.is_empty());
        let mut bad = m.clone();
        bad.observations[0]
            .candidate_ids
            .push("gnis:made-up".into());
        assert!(bad.validate().is_err());
    }
}
