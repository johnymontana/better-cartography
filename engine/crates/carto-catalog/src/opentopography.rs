//! Local review of the OpenTopography USGS raster service. No transport
//! or account activation. The public specification describes one GET over
//! the WGS 84 envelope and no polling resource or stable job/asset ID.
//! Checked https://portal.opentopography.org/apidocs/openapi.json,
//! https://opentopography.org/developers and /usageterms on 2026-12-29.

use crate::{Area, Blocker, Estimate, Estimates};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub const PROVIDER: &str = "opentopography";
pub const DATASET: &str = "opentopography.usgs-1m";
pub const DIRECT: &str = "usgs.3dep-1m";
const LIMIT_KM2: u64 = 250;
const ACCESS: &str = "OpenTopography restricts USGS 1 m to academic users. Commercial integration needs an Enterprise agreement and explicit USGS 1 m permission. A personal key cannot enable access.";
const QUOTA: &str = "Enterprise quota and remaining allowance are unconfirmed. Free limits of 200 academic or 50 other calls per 24 hours do not authorize integration.";
const PROCESSING: &str = "The API returns a subset. USGS project edition, resampling, CRS, vertical datum, units and gaps are unverified. Direct USGS lists the original project tiles separately.";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OpenTopographyReview {
    pub checked_on: String,
    pub product: String,
    pub catalog_id: String,
    pub resolution_m: u64,
    pub output_formats: Vec<String>,
    pub limit_km2: u64,
    /// A local spherical approximation, not a provider acceptance.
    pub envelope_km2: Option<f64>,
    pub within_limit: Option<bool>,
    /// One nominal Float32 sample per square metre, before compression,
    /// projection, edge padding and gaps. No download is requested.
    pub estimated_raw_bytes: Option<u64>,
    /// Profile metadata only. None when no store was consulted.
    pub profile_present: Option<bool>,
    pub eligible: bool,
    pub access: String,
    pub quota: String,
    pub processing: String,
    pub direct_dataset_id: String,
    pub api_documentation: String,
}

impl OpenTopographyReview {
    pub(crate) fn new(area: &Area) -> Self {
        Self::from_size(Some(area.envelope_km2()))
    }

    pub(crate) fn from_size(size: Option<f64>) -> Self {
        Self {
            checked_on: "2026-12-29".into(),
            product: "USGS1m".into(),
            catalog_id: "OTNED.012021.4269.3".into(),
            resolution_m: 1,
            output_formats: vec!["GTiff".into(), "AAIGrid".into(), "HFA".into()],
            limit_km2: LIMIT_KM2,
            envelope_km2: size,
            within_limit: size.map(|v| v <= LIMIT_KM2 as f64),
            estimated_raw_bytes: size.map(|v| (v * 1_000_000.).ceil() as u64 * 4),
            profile_present: None,
            eligible: false,
            access: ACCESS.into(),
            quota: QUOTA.into(),
            processing: PROCESSING.into(),
            direct_dataset_id: DIRECT.into(),
            api_documentation: "https://opentopography.org/developers".into(),
        }
    }

    pub fn summary(&self) -> String {
        let size = match (
            self.envelope_km2,
            self.within_limit,
            self.estimated_raw_bytes,
        ) {
            (Some(km2), Some(within), Some(bytes)) => format!(
                "WGS 84 envelope ≈ {km2:.3} km², {} the {} km² request limit. About {bytes} bytes at 1 m Float32 before compression.",
                if within { "within" } else { "above" },
                self.limit_km2
            ),
            _ => format!(
                "Envelope unknown. The request limit is {} km².",
                self.limit_km2
            ),
        };
        format!(
            "{} {size} {} {} No calls, splitting or automatic fallback. Separate option for review: USGS direct ({}).",
            self.access, self.quota, self.processing, self.direct_dataset_id
        )
    }

    pub(crate) fn blockers(&self) -> Vec<Blocker> {
        let mut reasons = vec![Blocker::ProviderUnavailable {
            owner: format!("{} {}", self.access, self.quota),
        }];
        if self.within_limit == Some(false) {
            reasons.push(Blocker::AreaUnsupported { reason: format!(
                "The WGS 84 envelope exceeds {} km². Choose a smaller area. Requests cannot be split to bypass the limit.",self.limit_km2) });
        }
        reasons
    }
}

pub(crate) fn estimates() -> Estimates {
    Estimates {
        download_bytes: Estimate::known(0),
        requests: Estimate::known(0),
        disk_bytes: Estimate::known(0),
        ..Estimates::unknown("Eligibility review only")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn opentopography_limit_is_inclusive_and_never_authorizes_a_call() {
        let at = OpenTopographyReview::from_size(Some(250.));
        assert_eq!(at.estimated_raw_bytes, Some(1_000_000_000));
        assert_eq!(at.within_limit, Some(true));
        assert!(!at.eligible && at.blockers().len() == 1);
        let above = OpenTopographyReview::from_size(Some(250.000_001));
        assert_eq!(above.within_limit, Some(false));
        assert!(!above.eligible && above.blockers().len() == 2);
    }
}
