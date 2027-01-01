//! Edition-specific use decisions (#1144). Access to a file and permission
//! to publish it are independent. No profile or payment data belongs here.

use crate::{Catalog, DatasetDescriptor, LicenceStatus, OgcImageryStorageMode, SourceSnapshot};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Publication evidence entered by the host after reading the service's terms.
/// Omitted or null decisions have not been reviewed. They do not allow export.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PublicationReview {
    pub release_id: String,
    pub printing: Option<bool>,
    pub embedding: Option<bool>,
    pub redistribution: Option<bool>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum UseDecision {
    Allowed,
    Conditional,
    Blocked,
    #[default]
    Unknown,
}

impl UseDecision {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Allowed => "allowed",
            Self::Conditional => "conditional",
            Self::Blocked => "blocked",
            Self::Unknown => "unknown",
        }
    }
}

impl From<Option<bool>> for UseDecision {
    fn from(value: Option<bool>) -> Self {
        match value {
            None => Self::Unknown,
            Some(true) => Self::Allowed,
            Some(false) => Self::Blocked,
        }
    }
}

/// The accompanying release and licence hold the edition, terms, credit,
/// review date, restrictions and evidence. A conditional print needs the
/// exact credit on the exported page. Conditional data uses require
/// verification of the specific export conditions.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EditionRights {
    pub viewing: UseDecision,
    pub processing: UseDecision,
    pub caching: UseDecision,
    pub printing: UseDecision,
    pub embedding: UseDecision,
    pub redistribution: UseDecision,
    pub notice: Option<String>,
}

impl DatasetDescriptor {
    /// Review the installed descriptor, never a plan supplied by a caller.
    pub fn edition_rights(&self) -> EditionRights {
        use UseDecision::*;
        if self.provider_id == "gadm" {
            return EditionRights {
                viewing: Blocked,
                processing: Blocked,
                caching: Blocked,
                printing: Blocked,
                embedding: Blocked,
                redistribution: Blocked,
                notice: self.unavailable.clone(),
            };
        }
        if self.licence.status != LicenceStatus::Known {
            return EditionRights {
                notice: Some("Review the terms for this edition in Catalog before adding or exporting. A connection does not clear missing rights.".into()),
                ..Default::default()
            };
        }
        let mut rights = EditionRights {
            viewing: Allowed,
            processing: Allowed,
            caching: Allowed,
            ..Default::default()
        };
        if self.provider_id == crate::osm::LOCAL {
            rights.caching = Unknown;
            rights.apply_osm_print_review(crate::osm::reviewed_selection(self));
            return rights;
        }
        if self
            .service
            .as_ref()
            .is_some_and(|s| s.ogc_imagery.is_some())
            && crate::imagery_storage(self).mode == OgcImageryStorageMode::Live
        {
            rights.caching = Blocked;
        }
        // Bundled editions are curated, never inferred by parsing the name
        // of a user-entered licence or a provider's untrusted marketing text.
        let bundled = Catalog::bundled().describe(&self.id).is_some_and(|d| {
            d.provider_id == self.provider_id
                && d.release.id == self.release.id
                && d.licence == self.licence
        });
        if self.provider_id == crate::FIXTURE_PROVIDER_ID
            || bundled && matches!(self.provider_id.as_str(), "natural-earth" | "usgs" | "gnis")
        {
            rights.printing = Allowed;
            rights.embedding = Allowed;
            rights.redistribution = Allowed;
        } else if bundled && self.id == "overture.addresses" {
            // G-NAF, NAD and individual address providers have distinct
            // notices. A generic Overture credit cannot clear those terms.
            rights.printing = Blocked;
            rights.embedding = Blocked;
            rights.redistribution = Blocked;
            rights.notice = Some("Local inspection and processing only. Address sources have different publication and use conditions.".into());
        } else if bundled {
            rights.printing = Conditional;
            rights.embedding = Conditional;
            rights.redistribution = Conditional;
            rights.notice = Some(if crate::gebco::Product::for_id(&self.id).is_some() {
                "Print with a visible page credit. Only the verified numeric GeoTIFF can be exported with its embedded GEBCO credit and limitations. Never use it for navigation. Embedding and other redistribution are unavailable.".into()
            } else {
                "Print from a page with a visible attribution block. Review source-specific conditions before embedding or redistributing data. Those uses are unavailable in this build.".into()
            });
        } else {
            // A reviewed working copy is distinct from a permanent cache
            // of source files. That additional use needs explicit evidence.
            if rights.caching != Blocked
                && !self
                    .licence
                    .restrictions
                    .iter()
                    .any(|r| r == crate::STORAGE_PERMITTED_BY_USER)
            {
                rights.caching = Unknown;
            }
            if let Some(review) = &self.licence.publication
                && self.service.is_some()
                && review.release_id == self.release.id
            {
                rights.printing = match review.printing {
                    Some(true) => Conditional,
                    other => other.into(),
                };
                rights.embedding = review.embedding.into();
                rights.redistribution = review.redistribution.into();
            }
            rights.notice = Some("In Catalog, record this service edition’s permitted uses. Printing also requires the exact credit in a visible page attribution block.".into());
        }
        rights
    }
}

impl EditionRights {
    fn apply_osm_print_review(&mut self, matched: bool) {
        self.notice = Some(if matched {
            self.printing = UseDecision::Conditional;
            "The file matches the reviewed Liechtenstein edition. Print with the visible OpenStreetMap credit. Embedding and database redistribution require separate review.".into()
        } else {
            "Printing is unverified for this local selection. For credited printing use the reviewed Liechtenstein snapshot on its own.".into()
        });
    }
}

impl SourceSnapshot {
    /// A saved snapshot documents past evidence. It cannot grant new uses.
    /// Match the installed edition again, including after opening a project
    /// on a different host. A local copy remains viewable during re-review.
    pub fn edition_rights(&self, catalog: &Catalog) -> EditionRights {
        if let Some(rights) = crate::regional::rights(self) {
            return rights;
        }
        if let Some(rights) = crate::land_cover::local_print_rights(self) {
            return rights;
        }
        if self.provider_id == crate::osm::LOCAL {
            let mut rights = EditionRights::default();
            if self.licence.status == LicenceStatus::Known {
                rights.viewing = UseDecision::Allowed;
            }
            rights.apply_osm_print_review(crate::osm::reviewed_snapshot(self, catalog));
            return rights;
        }
        if let Some(d) = catalog.describe(&self.dataset_id)
            && d.provider_id == self.provider_id
            && d.licence.status == LicenceStatus::Known
            && if crate::outdoors::curated(d) {
                crate::outdoors::review_matches(self, d)
            } else {
                d.release == self.release && d.licence == self.licence
            }
        {
            return d.edition_rights();
        }
        if let Some(d) = catalog.describe(&self.dataset_id)
            && reviewed_service_print(self, d)
        {
            return EditionRights {
                viewing: UseDecision::Allowed,
                printing: UseDecision::Conditional,
                notice: Some("Print with the exact service credit in a visible page attribution block. Other uses require separate review.".into()),
                ..Default::default()
            };
        }
        EditionRights {
            viewing: if self.licence.status == LicenceStatus::Known {
                UseDecision::Allowed
            } else {
                UseDecision::Unknown
            },
            notice: Some("The installed edition or its terms no longer match. Keep the saved copy. Reconnect the service and review this edition in Catalog, or preview a refresh.".into()),
            ..Default::default()
        }
    }
}

/// The host can review the same public service again after reopening on
/// another day. Only the generated dates may differ. Retain the complete
/// capabilities evidence, including the advertised-terms suffix on the ID.
fn reviewed_service_print(saved: &SourceSnapshot, d: &DatasetDescriptor) -> bool {
    use crate::{CredentialNeed, CredentialRef, ServiceKind};
    let (Some(ep), Some(review)) = (&d.service, &d.licence.publication) else {
        return false;
    };
    if d.licence.status != LicenceStatus::Known
        || review.printing != Some(true)
        || review.release_id != d.release.id
        || d.release.id != saved.release.id
        || d.provider_id != saved.provider_id
        || d.provider_id != ep.kind.provider_id()
        || d.source_location != ep.service_url
        || d.product != crate::service_product_id(&ep.service_url, &ep.collection)
        || saved.feature_key != d.feature_key
        || saved.credential != CredentialRef::None
        || d.credential != CredentialNeed::None
        || saved.attribution != d.licence.attribution
        || saved
            .attribution
            .as_deref()
            .is_none_or(|a| a.trim().is_empty())
        || saved.resolved_assets.first() != Some(&ep.capabilities)
    {
        return false;
    }
    match (ep.kind, &ep.ogc_imagery, &saved.ogc_imagery) {
        (ServiceKind::Wms | ServiceKind::Wmts, Some(layer), Some(delivery))
            if delivery.plan.kind == ep.kind
                && delivery.plan.endpoint == ep.service_url
                && delivery.plan.version == ep.version
                && delivery.plan.layer == layer.layer
                && layer.layer == ep.collection => {}
        (ServiceKind::Wfs | ServiceKind::OgcFeatures, None, None) => {}
        _ => return false,
    }
    let Some(digest) = ep.capabilities.sha256.as_deref() else {
        return false;
    };
    if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
        return false;
    }
    let id = format!("capabilities-{}", &digest[..16]);
    if d.release.id != id {
        // Feature services can also advertise terms outside the landing page.
        let terms = d
            .release
            .id
            .strip_prefix(&id)
            .and_then(|s| s.strip_prefix('-'));
        if ep.kind.is_imagery()
            || !terms.is_some_and(|s| s.len() == 16 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return false;
        }
    }
    same_review_except_dates(saved, d, &ep.capabilities)
}

fn same_review_except_dates(
    saved: &SourceSnapshot,
    d: &DatasetDescriptor,
    capabilities: &crate::ResolvedAsset,
) -> bool {
    let (Some(read), Some(checked), Some(new_read), Some(new_check)) = (
        saved.release.date.as_deref(),
        saved.licence.checked_on.as_deref(),
        d.release.date.as_deref(),
        d.licence.checked_on.as_deref(),
    ) else {
        return false;
    };
    // The host may re-review the original inspection or inspect the service
    // again after Add. A review predating Add cannot clear a mismatch.
    let added = saved.retrieved_on.as_str();
    if ![read, checked, added, new_read, new_check]
        .into_iter()
        .all(crate::valid_survey_date)
        || read > checked
        || checked > added
        || added > new_check
        || (new_read != read && new_read < added)
        || new_read > new_check
    {
        return false;
    }
    let inspection = |day: &str| crate::Release {
        id: d.release.id.clone(),
        date: Some(day.into()),
        verified_on: Some(day.into()),
        pinned: false,
        note: Some(format!(
            "a live service has no release: the capabilities read on {day} (ETag {}, Last-Modified {})",
            capabilities.etag.as_deref().unwrap_or("none"),
            capabilities.last_modified.as_deref().unwrap_or("none"),
        )),
    };
    if saved.release != inspection(read) || d.release != inspection(new_read) {
        return false;
    }
    // Match the entire user note before the generated audit suffix. Never
    // rewrite dates within terms, credits, identifiers or restrictions.
    let Some(prefix) = saved
        .licence
        .note
        .as_deref()
        .and_then(|n| n.strip_suffix(&format!("entered by the user on {checked}")))
        .filter(|p| p.is_empty() || p.ends_with("; "))
    else {
        return false;
    };
    let mut expected = saved.licence.clone();
    expected.checked_on.clone_from(&d.licence.checked_on);
    expected.note = Some(format!("{prefix}entered by the user on {new_check}"));
    expected == d.licence
}
