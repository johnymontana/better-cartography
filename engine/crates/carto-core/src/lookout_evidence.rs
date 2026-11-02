//! Source-attributed observations attached to local geographic records. A recorded building,
//! a staffing episode and a physical site have independent identities and time semantics.
use crate::terrain::VerticalUnit;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DateQualifier {
    Reported,
    Approximate,
    Before,
    After,
}

/// Missing month/day are lower precision. A date with unknown year is represented by None.
/// Calendar bounds describe the precision of a source, not an inferred operating interval.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EvidenceDate {
    pub year: u16,
    pub month: Option<u8>,
    pub day: Option<u8>,
    pub qualifier: DateQualifier,
}
impl EvidenceDate {
    pub fn calendar_bounds(&self) -> Result<([u16; 3], [u16; 3]), String> {
        if self.year == 0 || self.year > 9999 || self.day.is_some() && self.month.is_none() {
            return Err(
                "Choose a year, an optional month and an optional day in that month.".into(),
            );
        }
        let max_day = match self.month {
            None => 31,
            Some(2) => {
                if self.year.is_multiple_of(4)
                    && (!self.year.is_multiple_of(100) || self.year.is_multiple_of(400))
                {
                    29
                } else {
                    28
                }
            }
            Some(4 | 6 | 9 | 11) => 30,
            Some(1..=12) => 31,
            Some(_) => return Err("Month must be between 1 and 12.".into()),
        };
        if self.day.is_some_and(|d| d == 0 || d > max_day) {
            return Err("The specified day does not exist in this month.".into());
        }
        Ok((
            [
                self.year,
                self.month.unwrap_or(1).into(),
                self.day.unwrap_or(1).into(),
            ],
            [
                self.year,
                self.month.unwrap_or(12).into(),
                self.day.unwrap_or(max_day).into(),
            ],
        ))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Confidence {
    Documented,
    Probable,
    Uncertain,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Citation {
    pub citation: String,
    pub url: Option<String>,
    pub observed: Option<EvidenceDate>,
    pub confidence: Confidence,
    pub reviewer_note: Option<String>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StructureStatus {
    Standing,
    Destroyed,
    Removed,
    Replaced,
    Unknown,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum OperationalStatus {
    Staffed,
    Standby,
    Unstaffed,
    Closed,
    Unknown,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LookoutStructure {
    pub status: StructureStatus,
    pub as_of: Option<EvidenceDate>,
    pub citation_id: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OperatingEpisode {
    pub structure_id: Option<String>,
    pub status: OperationalStatus,
    pub first_operated: Option<EvidenceDate>,
    pub last_operated: Option<EvidenceDate>,
    /// Distinguishes a source attesting to one dated observation from a continuous interval.
    pub observed_on: Option<EvidenceDate>,
    pub continuous: bool,
    pub citation_id: String,
}
pub type CalendarWindow = ([u16; 3], [u16; 3]);

impl OperatingEpisode {
    fn continuous_bounds(&self) -> Option<(CalendarWindow, CalendarWindow)> {
        if !self.continuous {
            return None;
        }
        let (first, last) = (self.first_operated?, self.last_operated?);
        if first.qualifier != DateQualifier::Reported || last.qualifier != DateQualifier::Reported {
            return None;
        }
        Some((first.calendar_bounds().ok()?, last.calendar_bounds().ok()?))
    }

    /// Only the inner interval is guaranteed for every possible pair of boundary dates.
    pub fn documented_interval(&self) -> Option<CalendarWindow> {
        let (first, last) = self.continuous_bounds()?;
        (first.1 <= last.0).then_some((first.1, last.0))
    }

    pub fn reported_observations(&self) -> impl Iterator<Item = CalendarWindow> {
        [
            self.observed_on,
            self.first_operated
                .filter(|_| self.status == OperationalStatus::Staffed),
            self.last_operated
                .filter(|_| self.status == OperationalStatus::Staffed),
        ]
        .into_iter()
        .flatten()
        .filter(|d| d.qualifier == DateQualifier::Reported)
        .filter_map(|d| d.calendar_bounds().ok())
    }

    /// The review queue includes possible overlaps at the source's precision. Endpoints
    /// without an explicit continuous status do not supply observations between them.
    fn possible_windows(&self) -> impl Iterator<Item = CalendarWindow> {
        let interval = self
            .continuous_bounds()
            .map(|(first, last)| (first.0, last.1));
        interval.into_iter().chain(self.reported_observations())
    }
    pub fn possibly_contradicts(&self, other: &Self) -> bool {
        self.status != OperationalStatus::Unknown
            && other.status != OperationalStatus::Unknown
            && self.status != other.status
            && (self.structure_id.is_none()
                || other.structure_id.is_none()
                || self.structure_id == other.structure_id)
            && self
                .possible_windows()
                .any(|(a, b)| other.possible_windows().any(|(c, d)| a <= d && c <= b))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum HeightReference {
    GroundToPlatform,
    GroundToEye,
    PlatformToEye,
    Unknown,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LookoutHeight {
    /// Original reported decimal, preserved before any analytical unit conversion.
    pub value: Option<String>,
    pub unit: VerticalUnit,
    pub reference: HeightReference,
    pub structure_id: Option<String>,
    pub episode_id: Option<String>,
    pub citation_id: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CoordinateCorrection {
    pub previous_geometry_wkt: String,
    pub corrected_geometry_wkt: String,
    pub reason: String,
    pub citation_id: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LookoutRecord {
    pub site_id: String,
    pub duplicate_candidate_of: Option<String>,
    pub reviewer_note: Option<String>,
    pub citations: BTreeMap<String, Citation>,
    pub structures: BTreeMap<String, LookoutStructure>,
    pub episodes: BTreeMap<String, OperatingEpisode>,
    pub heights: BTreeMap<String, LookoutHeight>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CuratedLookout {
    pub record: LookoutRecord,
    /// Per-original-record hashes. Materialized source equality must be re-established after a refresh.
    pub original_generation: uuid::Uuid,
    pub original_records: BTreeMap<String, String>,
    pub corrections: Vec<CoordinateCorrection>,
    pub reconciliations: Vec<SourceReconciliation>,
}

fn text(s: &str, limit: usize) -> bool {
    !s.trim().is_empty() && s.len() <= limit && !s.chars().any(char::is_control)
}
fn optional(s: &Option<String>, limit: usize) -> bool {
    s.as_ref().is_none_or(|s| text(s, limit))
}
fn date(v: Option<EvidenceDate>) -> Result<(), String> {
    v.map(|d| d.calendar_bounds()).transpose().map(|_| ())
}
impl LookoutRecord {
    pub fn validate(&self) -> Result<(), String> {
        if !text(&self.site_id, 256)
            || !optional(&self.duplicate_candidate_of, 256)
            || self.duplicate_candidate_of.as_ref() == Some(&self.site_id)
            || !optional(&self.reviewer_note, 4096)
        {
            return Err("Invalid site identity, duplicate candidate or reviewer note.".into());
        }
        if [
            self.citations.len(),
            self.structures.len(),
            self.episodes.len(),
            self.heights.len(),
        ]
        .into_iter()
        .any(|l| l > 128)
            || self
                .citations
                .keys()
                .chain(self.structures.keys())
                .chain(self.episodes.keys())
                .chain(self.heights.keys())
                .any(|k| !text(k, 256))
        {
            return Err("Each evidence collection supports 128 named, stable records.".into());
        }
        let cited = |id: &String| {
            if self.citations.contains_key(id) {
                Ok(())
            } else {
                Err("Choose a saved citation for each assertion.".to_owned())
            }
        };
        for c in self.citations.values() {
            if !text(&c.citation, 4096)
                || !optional(&c.reviewer_note, 4096)
                || c.url.as_ref().is_some_and(|u| {
                    !text(u, 2048)
                        || !["https://", "http://"]
                            .iter()
                            .any(|scheme| u.strip_prefix(scheme).is_some_and(|s| !s.is_empty()))
                        || u.chars().any(char::is_whitespace)
                })
            {
                return Err(
                    "Enter a citation and, if supplied, an HTTP or HTTPS source link.".into(),
                );
            }
            date(c.observed)?;
        }
        for s in self.structures.values() {
            cited(&s.citation_id)?;
            date(s.as_of)?;
        }
        for e in self.episodes.values() {
            cited(&e.citation_id)?;
            date(e.observed_on)?;
            date(e.first_operated)?;
            date(e.last_operated)?;
            if e.structure_id
                .as_ref()
                .is_some_and(|k| !self.structures.contains_key(k))
            {
                return Err("An episode refers to an unknown structure.".into());
            }
            if let (Some(a), Some(b)) = (e.first_operated, e.last_operated)
                && matches!(a.qualifier, DateQualifier::Reported | DateQualifier::After)
                && matches!(b.qualifier, DateQualifier::Reported | DateQualifier::Before)
                && a.calendar_bounds()?.0 > b.calendar_bounds()?.1
            {
                return Err("The episode ends before its first possible start.".into());
            }
            if e.continuous && (e.first_operated.is_none() || e.last_operated.is_none()) {
                return Err("A documented continuous interval needs both boundaries.".into());
            }
        }
        for h in self.heights.values() {
            cited(&h.citation_id)?;
            if h.structure_id
                .as_ref()
                .is_some_and(|k| !self.structures.contains_key(k))
                || h.episode_id
                    .as_ref()
                    .is_some_and(|k| !self.episodes.contains_key(k))
            {
                return Err("A height refers to an unknown structure or operating episode.".into());
            }
            if let Some(value) = &h.value
                && (value.len() > 64
                    || !value
                        .parse::<f64>()
                        .is_ok_and(|v| v.is_finite() && v >= 0.0))
            {
                return Err(
                    "A reported height must be a finite nonnegative value or unknown.".into(),
                );
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EvidenceReason {
    pub reason: String,
    pub citation_id: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SourceReconciliation {
    pub previous_generation: uuid::Uuid,
    pub incoming_generation: uuid::Uuid,
    pub previous_records: BTreeMap<String, String>,
    pub incoming_records: BTreeMap<String, String>,
    pub decision: EvidenceReason,
}
impl EvidenceReason {
    pub fn validate(&self, record: &LookoutRecord) -> Result<(), String> {
        if !text(&self.reason, 4096) || !record.citations.contains_key(&self.citation_id) {
            return Err("Record a reason and a saved citation for this decision.".into());
        }
        Ok(())
    }
}

impl CuratedLookout {
    pub fn consistent_source_history(&self) -> bool {
        self.reconciliations.windows(2).all(|pair| {
            pair[0].incoming_generation == pair[1].previous_generation
                && pair[0].incoming_records == pair[1].previous_records
        }) && self.reconciliations.last().is_none_or(|last| {
            last.incoming_generation == self.original_generation
                && last.incoming_records == self.original_records
        })
    }

    pub fn hash_for(&self, generation: uuid::Uuid, source_key: &str) -> Option<&str> {
        let hashes = std::iter::once((self.original_generation, &self.original_records)).chain(
            self.reconciliations.iter().flat_map(|r| {
                [
                    (r.previous_generation, &r.previous_records),
                    (r.incoming_generation, &r.incoming_records),
                ]
            }),
        );
        hashes
            .filter(|(id, _)| *id == generation)
            .find_map(|(_, records)| records.get(source_key).map(String::as_str))
    }
}
