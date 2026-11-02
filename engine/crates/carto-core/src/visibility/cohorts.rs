//! Evidence questions over physical sites. A dated observation attests to a point in time.
//! A continuous operating interval must be explicitly documented in its source.
use crate::LayerId;
use crate::lookout_evidence::{
    Confidence, DateQualifier, EvidenceDate, LookoutRecord, OperatingEpisode, OperationalStatus,
    StructureStatus,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CalendarDay {
    pub year: u16,
    pub month: u8,
    pub day: u8,
}
type Day = [u16; 3];
impl CalendarDay {
    fn checked(self) -> Result<Day, String> {
        EvidenceDate {
            year: self.year,
            month: Some(self.month),
            day: Some(self.day),
            qualifier: DateQualifier::Reported,
        }
        .calendar_bounds()
        .map(|d| d.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum CohortQuestion {
    AllDocumentedSites,
    StandingInObservation,
    OperatingOn {
        date: CalendarDay,
    },
    OperatingDuring {
        start: CalendarDay,
        end: CalendarDay,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum UnknownMembership {
    KeepUncertain,
    ExcludeWithReason,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CohortDefinition {
    pub source_fork: LayerId,
    pub purpose: String,
    pub question: CohortQuestion,
    pub unknown: UnknownMembership,
    /// None examines every row. An explicitly empty selection includes no rows.
    /// Excluded rows and their reasons remain in the membership ledger.
    pub selected_features: Option<BTreeSet<String>>,
}
impl CohortDefinition {
    pub fn validate(&self) -> Result<(), String> {
        if self.source_fork.0.is_nil()
            || self.purpose.trim().is_empty()
            || self.purpose.len() > 2048
            || self.purpose.chars().any(char::is_control)
        {
            return Err("Choose a source layer and explain the purpose of this scenario.".into());
        }
        if let Some(ids) = &self.selected_features
            && (ids.len() > 50_000
                || ids
                    .iter()
                    .any(|id| id.is_empty() || id.len() > 256 || id.chars().any(char::is_control)))
        {
            return Err("Choose at most 50,000 stable local feature IDs.".into());
        }
        self.question.window()?;
        Ok(())
    }
}
impl CohortQuestion {
    fn window(self) -> Result<Option<(Day, Day)>, String> {
        let (start, end) = match self {
            Self::OperatingOn { date } => (date, date),
            Self::OperatingDuring { start, end } => (start, end),
            _ => return Ok(None),
        };
        let (start, end) = (start.checked()?, end.checked()?);
        if start > end {
            return Err("The historical period ends before it begins.".into());
        }
        Ok(Some((start, end)))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Membership {
    Included,
    Excluded,
    Uncertain,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct MembershipDecision {
    pub membership: Membership,
    pub reason: String,
    pub episode_ids: BTreeSet<String>,
    pub structure_ids: BTreeSet<String>,
    pub citation_ids: BTreeSet<String>,
}

#[derive(Default)]
struct EvidenceHits {
    episodes: BTreeSet<String>,
    structures: BTreeSet<String>,
    citations: BTreeSet<String>,
}
impl EvidenceHits {
    fn decision(self, membership: Membership, reason: &str) -> MembershipDecision {
        MembershipDecision {
            membership,
            reason: reason.into(),
            episode_ids: self.episodes,
            structure_ids: self.structures,
            citation_ids: self.citations,
        }
    }
    fn add_episode(&mut self, id: &str, e: &OperatingEpisode) {
        self.episodes.insert(id.into());
        self.structures.extend(e.structure_id.iter().cloned());
        self.citations.insert(e.citation_id.clone());
    }
}

fn documented_interval(e: &OperatingEpisode) -> Option<(Day, Day)> {
    if !e.continuous {
        return None;
    }
    let (first, last) = (e.first_operated?, e.last_operated?);
    if first.qualifier != DateQualifier::Reported || last.qualifier != DateQualifier::Reported {
        return None;
    }
    // Only the inner interval is guaranteed for every possible pair of boundary dates.
    Some((
        first.calendar_bounds().ok()?.1,
        last.calendar_bounds().ok()?.0,
    ))
}

fn reported_observations(e: &OperatingEpisode) -> impl Iterator<Item = (Day, Day)> {
    // Endpoints themselves attest to operation; an intervening year is a separate question.
    [
        e.observed_on,
        e.first_operated
            .filter(|_| e.status == OperationalStatus::Staffed),
        e.last_operated
            .filter(|_| e.status == OperationalStatus::Staffed),
    ]
    .into_iter()
    .flatten()
    .filter(|d| d.qualifier == DateQualifier::Reported)
    .filter_map(|d| d.calendar_bounds().ok())
}

type Window = (Day, Day);

/// A day or range containing an attested observation. Do not treat imprecise
/// observation dates as a continuous shift.
fn staffing_witnesses(e: &OperatingEpisode, window: Window) -> impl Iterator<Item = Window> {
    let (start, end) = window;
    let interval = documented_interval(e).and_then(|(a, b)| {
        let overlap = (a.max(start), b.min(end));
        (overlap.0 <= overlap.1).then_some(overlap)
    });
    interval
        .into_iter()
        .chain(reported_observations(e).filter(move |&(a, b)| a >= start && b <= end))
}

/// A single non-staffing observation can rule out a single reported day.
/// Ruling out a span of days requires an explicitly continuous record.
fn rules_out(e: &OperatingEpisode, (start, end): Window) -> bool {
    documented_interval(e).is_some_and(|(a, b)| a <= start && b >= end)
        || (start == end && reported_observations(e).any(|(a, b)| a == start && b == end))
}

impl CohortDefinition {
    /// Source identity changes must be reconciled before selecting that site's observations.
    /// Null evidence is retained as uncertainty even when the site has a familiar name.
    pub fn decide(
        &self,
        feature: &str,
        record: Option<&LookoutRecord>,
        source_changed: bool,
    ) -> Result<MembershipDecision, String> {
        use Membership::*;
        let empty = EvidenceHits::default;
        if self
            .selected_features
            .as_ref()
            .is_some_and(|ids| !ids.contains(feature))
        {
            return Ok(empty().decision(Excluded, "Outside the explicit selection."));
        }
        let unresolved = |hits: EvidenceHits, reason: &str| match self.unknown {
            UnknownMembership::KeepUncertain => hits.decision(Uncertain, reason),
            UnknownMembership::ExcludeWithReason => hits.decision(
                Excluded,
                &format!("Uncertain; excluded by the declared policy. {reason}"),
            ),
        };
        let Some(r) = record else {
            return Ok(unresolved(empty(), "No curated physical-site evidence."));
        };
        if source_changed {
            return Ok(unresolved(
                empty(),
                "The original record changed and its identity needs reconciliation.",
            ));
        }
        if r.duplicate_candidate_of.is_some() {
            return Ok(unresolved(
                empty(),
                "A possible duplicate physical site requires review.",
            ));
        }
        let confirmed = |c: &str| {
            r.citations
                .get(c)
                .is_some_and(|c| c.confidence == Confidence::Documented)
        };
        if self.question == CohortQuestion::AllDocumentedSites {
            let mut hits = empty();
            hits.citations
                .extend(r.citations.keys().filter(|c| confirmed(c)).cloned());
            return Ok(if hits.citations.is_empty() {
                unresolved(hits, "No documented source for this physical site.")
            } else {
                hits.decision(Included, "The physical site has a documented source.")
            });
        }
        if self.question == CohortQuestion::StandingInObservation {
            let mut hits = empty();
            for (id, s) in &r.structures {
                if s.status == StructureStatus::Standing && confirmed(&s.citation_id) {
                    hits.structures.insert(id.clone());
                    hits.citations.insert(s.citation_id.clone());
                }
            }
            return Ok(if hits.structures.is_empty() {
                unresolved(hits, "No documented observation of a standing structure.")
            } else {
                hits.decision(Included,"A source records a standing structure. Staffing is unspecified by this question.")
            });
        }
        let window = self
            .question
            .window()?
            .ok_or("Choose an operating date or historical period.")?;
        // Closing an old cab does not close its replacement. A site-wide report
        // can apply to any structure, and an unspecified positive may conflict
        // with a report about a named structure.
        let nonstaffed: Vec<_> = r
            .episodes
            .iter()
            .filter(|(_, e)| {
                confirmed(&e.citation_id)
                    && matches!(
                        e.status,
                        OperationalStatus::Closed
                            | OperationalStatus::Standby
                            | OperationalStatus::Unstaffed
                    )
            })
            .collect();
        let mut positive = empty();
        let mut conflicts = empty();
        for (id, e) in &r.episodes {
            if e.status != OperationalStatus::Staffed || !confirmed(&e.citation_id) {
                continue;
            }
            for witness in staffing_witnesses(e, window) {
                let mut disputed = false;
                for &(other_id, other) in &nonstaffed {
                    let same_structure = other.structure_id.is_none()
                        || e.structure_id.is_none()
                        || other.structure_id == e.structure_id;
                    if same_structure && rules_out(other, witness) {
                        disputed = true;
                        conflicts.add_episode(other_id, other);
                    }
                }
                if disputed {
                    conflicts.add_episode(id, e);
                } else {
                    positive.add_episode(id, e);
                }
            }
        }
        let mut negative = empty();
        let mut site_wide = false;
        for (id, e) in nonstaffed {
            if rules_out(e, window) {
                negative.add_episode(id, e);
                site_wide |= e.structure_id.is_none();
            }
        }
        if !positive.episodes.is_empty() {
            Ok(positive.decision(
                Included,
                match self.question {
                    CohortQuestion::OperatingOn { .. } => "Documented staffing on the as-of date.",
                    _ => {
                        "Documented staffing during the historical period (union of observations)."
                    }
                },
            ))
        } else if !conflicts.episodes.is_empty() {
            Ok(unresolved(
                conflicts,
                "The documented staffing observation conflicts with a non-staffing report for the same site or structure.",
            ))
        } else if site_wide
            || (!r.structures.is_empty()
                && r.structures
                    .keys()
                    .all(|id| negative.structures.contains(id)))
        {
            Ok(negative.decision(
                Excluded,
                "A source records non-staffing throughout the requested window for the site or every identified structure.",
            ))
        } else {
            let mut hits = empty();
            for (id, e) in &r.episodes {
                hits.add_episode(id, e)
            }
            Ok(unresolved(
                hits,
                "The observations do not establish operating status for this window.",
            ))
        }
    }
}

/// The original cohort table remains available for inspection when an input changes.
/// Editing a scenario creates another generation of the same output layer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CohortReceipt {
    pub version: u32,
    pub generation: uuid::Uuid,
    pub source_revision: u64,
    pub definition: CohortDefinition,
    pub source_sha256: String,
    pub snapshot: super::VisibilitySnapshot,
    pub source_crs: crate::Crs,
    pub included: u64,
    pub excluded: u64,
    pub uncertain: u64,
}
impl CohortReceipt {
    pub fn validate(&self) -> Result<(), String> {
        self.definition.validate()?;
        if self.version != 1
            || self.generation.is_nil()
            || !self.snapshot.valid()
            || self.source_sha256.len() != 64
            || !self
                .source_sha256
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            || self.snapshot.layer_id == self.definition.source_fork
            || self
                .included
                .saturating_add(self.excluded)
                .saturating_add(self.uncertain)
                > 50_000
        {
            return Err("Invalid cohort version, identities, checksum or member counts.".into());
        }
        Ok(())
    }
    pub fn table(&self) -> String {
        crate::derived::result_table(self.generation, "output")
    }
}
