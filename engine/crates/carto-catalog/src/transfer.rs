//! Offline, redacted transfer facts (#1143). Only a completed job whose
//! snapshot still belongs to its delivered layer can supply a delivery.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The work unit the provider must validate before reuse. An advertised
/// strategy is not permission to issue a request or fall back to a full file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TransferUnit {
    FileRange,
    CogWindow,
    ParquetGroup,
    ServicePage,
    Tile,
    Image,
}

impl TransferUnit {
    pub fn for_provider(provider: &str) -> Self {
        match provider {
            "gebco"
            | "usgs"
            | "fixture"
            | "natural-earth"
            | "gnis"
            | "gbopen"
            | "osm"
            | "census"
            | crate::hydrosheds::PROVIDER => Self::FileRange,
            "stac" | "naip" | "worldcover" | "copernicus" | "swisstopo" => Self::CogWindow,
            "overture" => Self::ParquetGroup,
            "usgs-water" | "usgs-hydro" | "fws-nwi" | "wfs" | "ogc-features" | "arcgis" => {
                Self::ServicePage
            }
            "wmts" | "aws" => Self::Tile,
            _ => Self::Image,
        }
    }
}

/// Limits for one Add, including its resumes. Scratch counts transfer
/// payloads (both the private staging copy and durable blocks). Decode,
/// document storage, and transport overhead are separate from these limits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TransferBudget {
    pub requests: u64,
    pub body_bytes: u64,
    pub metadata_bytes: u64,
    pub buffer_bytes: u64,
    pub scratch_bytes: u64,
    pub approved_charge_cents: u64,
}

pub const DEFAULT_TRANSFER_CAP: u64 = 256 * 1024 * 1024;
/// Keep every validator in one bounded, atomically updated ledger.
pub const MAX_CHECKPOINT_ASSETS: usize = 64;

impl TransferBudget {
    /// The four verified components of this ZIP coexist with its staged
    /// bytes and any checkpoint blocks until document publication.
    pub fn include_archive(&mut self, descriptor: &crate::DatasetDescriptor) {
        if descriptor.provider_id == crate::hydrosheds::PROVIDER
            && let Some(a) = crate::hydrosheds::archives().get(&descriptor.product)
        {
            self.scratch_bytes = self.scratch_bytes.saturating_add(a.expanded);
        }
    }

    pub fn for_limits(cap: u64, chunk: u64) -> Self {
        TransferBudget {
            requests: 4096,
            body_bytes: cap,
            metadata_bytes: 8 * 1024 * 1024,
            buffer_bytes: chunk,
            scratch_bytes: cap.saturating_mul(2),
            approved_charge_cents: 0,
        }
    }
}

/// A tracked transfer records usage and progress when local job storage
/// is enabled. Only immutable, strongly validated ranges can be reused.
/// Mutable pages require an explicitly reviewed traversal from page one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TransferPlan {
    pub unit: TransferUnit,
    /// A lower terrain download cap applies with or without a job journal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_download_bytes: Option<u64>,
    pub checkpoint_budget: Option<TransferBudget>,
}

impl TransferPlan {
    pub fn new(
        descriptor: &crate::DatasetDescriptor,
        credential: &crate::CredentialRef,
        tiles: Option<u64>,
    ) -> Self {
        let provider = descriptor.provider_id.as_str();
        let project = crate::is_usgs_window(&descriptor.id);
        let unit = if project {
            TransferUnit::CogWindow
        } else {
            TransferUnit::for_provider(provider)
        };
        let eligible = project
            || matches!(
                unit,
                TransferUnit::FileRange | TransferUnit::ServicePage | TransferUnit::ParquetGroup
            )
            || provider == "copernicus"
            || (unit == TransferUnit::CogWindow
                && descriptor
                    .licence
                    .restrictions
                    .iter()
                    .any(|r| r == crate::STORAGE_PERMITTED_BY_USER))
            // Reviewed production OGD permits local storage of verified
            // windows. Never infer that permission for arbitrary STAC.
            || (descriptor.id == crate::swiss::ID
                && descriptor.licence.status == crate::LicenceStatus::Known
                && descriptor.network.destination_host == "data.geo.admin.ch")
            || (provider == "worldcover"
                && descriptor.edition_rights().caching == crate::UseDecision::Allowed
                && descriptor.licence.name.as_deref() == Some("CC BY 4.0")
                && descriptor.network.destination_host == crate::land_cover::HOST
                && crate::land_cover::legend(&descriptor.id).is_some())
            || (provider == "aws" && tiles.is_some_and(|n| n <= MAX_CHECKPOINT_ASSETS as u64));
        // Scale the synthetic 1,230-byte QA pack to three requests so Stop
        // can exercise a real range boundary with no external provider.
        let buffer = if provider == crate::FIXTURE_PROVIDER_ID {
            512
        } else if unit == TransferUnit::ServicePage || matches!(provider, "stac" | "swisstopo") {
            // A page or search result must fit in one bounded response.
            // The range readers still cap each data interval separately.
            4 * 1024 * 1024
        } else {
            crate::DOWNLOAD_CHUNK_BYTES
        };
        let checkpoint_budget =
            (eligible && *credential == crate::CredentialRef::None).then(|| {
                let mut budget = TransferBudget::for_limits(DEFAULT_TRANSFER_CAP, buffer);
                budget.include_archive(descriptor);
                budget
            });
        Self {
            unit,
            max_download_bytes: None,
            checkpoint_budget,
        }
    }
}

/// Counters are measured at the HTTP client boundary. A failed transport can
/// consume unobserved bytes, in which case its reservation stays charged.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TransferUsage {
    pub requests: u64,
    pub observed_body_bytes: u64,
    /// Completed HTTP exchanges, including outbound and inbound headers.
    /// Excludes TCP/TLS framing and interrupted exchanges.
    #[serde(default)]
    pub observed_wire_bytes: u64,
    /// Process high-water mark, not private memory attributed to one job.
    pub process_peak_bytes: Option<u64>,
    pub reserved_body_bytes: u64,
    pub metadata_bytes: u64,
    pub peak_buffer_bytes: u64,
    pub checkpoint_bytes: u64,
    pub reused_bytes: u64,
    pub staged_bytes: u64,
    pub final_disk_bytes: Option<u64>,
    pub charge_cents: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TransferState {
    Running,
    Paused,
    /// A crash at the publication boundary requires an inspection, never a replay.
    Publishing,
    Committed,
}

/// For a single-source Add the dataset is the role key. Hosts still have to
/// match it to their requested role, reviewed plan, document, job and revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CatalogDelivery {
    pub plan_id: String,
    pub job_id: String,
    pub snapshot_id: String,
    pub dataset_id: String,
    pub provider_id: String,
    /// For a single Add the reviewed dataset identifies the requested role.
    pub role_id: String,
    pub layer_id: String,
    pub revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TransferAttempt {
    pub job_id: String,
    pub state: TransferState,
    pub usage: TransferUsage,
    pub retry_after_unix: Option<u64>,
}

/// Local inspection. No URL, path, credential, remote text, or reusable grant.
/// An attempt describes a checkpoint record. For plans without checkpoint storage,
/// the current session can verify delivery from the completed Add and live layer alone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TransferStatus {
    pub plan_id: String,
    pub budget: TransferBudget,
    pub attempt: Option<TransferAttempt>,
    pub can_resume: bool,
    pub delivery: Option<CatalogDelivery>,
}
