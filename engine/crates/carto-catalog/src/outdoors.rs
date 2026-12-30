//! Public land management, designations and trail presence answer different
//! questions. The offline comparison never grants access or contacts a host.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Ord, PartialOrd, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum OutdoorSource {
    Usfs,
    Blm,
    PadUs,
}

impl OutdoorSource {
    /// The public portal reference reviewed by the host.
    pub const fn item_id(self) -> &'static str {
        match self {
            Self::Usfs => "0969eb1cbb2f4a1d861ee58fff587cc2",
            Self::Blm => "c829e6eac5584ac79846a0ac8c162731",
            Self::PadUs => "d1c464bac63d44bc88a4a059dc69d259",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum OutdoorStatus {
    Unchecked,
    Unavailable,
    DisplayOnly,
    Empty,
    QueryVerified,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OutdoorListing {
    pub source: OutdoorSource,
    pub title: String,
    pub publisher: String,
    pub item_id: String,
    pub item_date: String,
    pub service_host: String,
    pub server: String,
    pub layer_id: u32,
    pub fields: Vec<String>,
    pub evidence: String,
    pub disclaimer: String,
    pub checked_on: Option<String>,
    pub status: OutdoorStatus,
    pub message: String,
    pub dataset_id: Option<String>,
    pub release_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OutdoorComparison {
    pub listings: Vec<OutdoorListing>,
    pub access: String,
    pub overlap: String,
}

/// Identify the curated record from the installed descriptor, never
/// from the saved project. Direct ArcGIS layers keep ordinary review rules.
pub(crate) fn curated(d: &crate::DatasetDescriptor) -> bool {
    d.provider_id == "arcgis"
        && d.release
            .note
            .as_deref()
            .is_some_and(|note| note.starts_with("Portal item "))
}

/// A newly inspected curated layer can have later discovery and review
/// stamps. Require the original metadata document (including its URL and
/// digest), item, selected fields, credit and every grant. The document
/// alone grants nothing. Only the current host's review is authoritative.
pub(crate) fn review_matches(saved: &crate::SourceSnapshot, d: &crate::DatasetDescriptor) -> bool {
    use OutdoorSource::*;
    let same = d.release == saved.release && d.licence == saved.licence;
    let Some(ep) = d.service.as_ref() else {
        return false;
    };
    let Some(layer) = &ep.arcgis else {
        return false;
    };
    let Some(item) = &layer.item_id else {
        return false;
    };
    let Some(note) = &d.release.note else {
        return false;
    };
    if d.provider_id != "arcgis"
        || ep.kind != crate::ServiceKind::Arcgis
        || ![Usfs, Blm, PadUs].iter().any(|s| s.item_id() == item)
        || !note.starts_with(&format!("Portal item {item} dated "))
        || ep.service_url != d.source_location
        || ep.capabilities.location != ep.service_url
        || ep.capabilities.sha256.is_none()
        || saved.resolved_assets.first() != Some(&ep.capabilities)
        || saved.feature_key != d.feature_key
        || saved.attribution != d.licence.attribution
        || !saved
            .attribution
            .as_deref()
            .is_some_and(|credit| credit.ends_with(note))
        || saved.credential != crate::CredentialRef::None
        || (!same
            && d.licence
                .publication
                .as_ref()
                .is_none_or(|p| p.release_id != d.release.id))
    {
        return false;
    }
    let (Some(read), Some(checked), Some(new_read), Some(new_checked)) = (
        saved.release.date.as_deref(),
        saved.licence.checked_on.as_deref(),
        d.release.date.as_deref(),
        d.licence.checked_on.as_deref(),
    ) else {
        return false;
    };
    let dates = [read, checked, &saved.retrieved_on, new_read, new_checked];
    // Add can follow the original review on another day. Only a new
    // review must also postdate the acquisition of the saved copy.
    if read > checked
        || checked > saved.retrieved_on.as_str()
        || (!same && saved.retrieved_on.as_str() > new_read)
        || new_read > new_checked
        || dates.iter().any(|day| {
            day.len() != 10
                || !day.is_ascii()
                || crate::rfc3339_seconds(&format!("{day}T00:00:00Z")).is_none()
        })
        || saved.release.verified_on != saved.release.date
        || d.release.verified_on != d.release.date
        || d.release.pinned
    {
        return false;
    }
    if same {
        return true;
    }
    let mut release = saved.release.clone();
    release.date.clone_from(&d.release.date);
    release.verified_on.clone_from(&d.release.verified_on);
    let mut licence = saved.licence.clone();
    let Some(prefix) = saved
        .licence
        .note
        .as_deref()
        .and_then(|n| n.strip_suffix(&format!("entered by the user on {checked}")))
        .filter(|p| p.is_empty() || p.ends_with("; "))
    else {
        return false;
    };
    licence.checked_on.clone_from(&d.licence.checked_on);
    licence.note = Some(format!("{prefix}entered by the user on {new_checked}"));
    release == d.release && licence == d.licence
}
