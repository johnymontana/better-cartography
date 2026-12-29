//! Compare up to three datasets side by side (#779, CAT-01 / CAT-01A).
//!
//! A comparison is an inspection of the bundled descriptors and the plan of
//! each for one frozen area: it starts no fetch, sends nothing, opens no job
//! and commits nothing. Every entry carries the same fields, so a person or
//! the assistant reads native against requested against delivered detail,
//! observation date against release, licence and estimates without opening
//! each card. A value the bundle does not know stays unknown with the
//! reason ([`Estimate::unknown`]); nothing is inferred from release notes or
//! licence text. Licence, credential and area blockers are copied from the
//! plan verbatim: comparing never clears one.
//!
//! The entry carries the licence's status, name, URL and checked date, not
//! its attribution or note, so three entries stay within the assistant's
//! 8 KiB result limit; `catalog.dataset.describe` gives the full licence.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::area::{Area, AreaKind};
use crate::descriptor::{DatasetDescriptor, Geometry, LicenceStatus, Release};
use crate::plan::{AcquisitionPlan, Blocker, CredentialRef, Estimate, Estimates};

/// The fewest datasets a comparison holds.
pub const COMPARE_MIN: usize = 2;
/// The most datasets a comparison holds (CAT-01: "up to three").
pub const COMPARE_MAX: usize = 3;

/// What the caller asks to compare.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CompareRequest {
    /// 2 to 3 distinct `<provider>.<product>` ids, in column order.
    pub dataset_ids: Vec<String>,
    pub area: AreaKind,
}

/// Datasets side by side, all planned for one area.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Comparison {
    /// The one area every entry was planned for (frozen once; EPSG:4326 lon_lat).
    pub area: Area,
    pub cached_on: String,
    pub entries: Vec<ComparisonEntry>,
}

/// One column of a comparison.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComparisonEntry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boundary: Option<crate::boundary::BoundaryEdition>,
    pub dataset_id: String,
    pub title: String,
    pub provider_name: String,
    pub geometry: Geometry,
    /// "30 m", "1:10m", or unknown with a reason.
    pub native_resolution: Estimate<String>,
    /// descriptor.detail, verbatim.
    pub source_detail: Option<String>,
    /// plan.requested_detail, verbatim.
    pub requested_detail: Option<String>,
    /// What the add keeps: the same text the runner records as
    /// SourceSnapshot.delivered_detail; unknown with a reason when the
    /// runner measures it during the job.
    pub delivery: Estimate<String>,
    /// Observation date or temporal extent; unknown ("not in the bundled descriptor") otherwise.
    pub observed: Estimate<String>,
    pub release: Release,
    pub licence_status: LicenceStatus,
    pub licence_name: Option<String>,
    pub licence_url: Option<String>,
    pub licence_checked_on: Option<String>,
    pub attribution_required: bool,
    pub credential: CredentialRef,
    pub estimates: Estimates,
    pub zoom: Option<u8>,
    pub acquirable: bool,
    pub blockers: Vec<Blocker>,
}

/// The reason an observation date is unknown.
pub const OBSERVED_NOT_IN_DESCRIPTOR: &str = "not in the bundled descriptor";

/// The qualifier of a STAC collection's temporal extent.
pub const OBSERVED_COLLECTION_EXTENT: &str =
    "collection temporal extent; each scene has its own date";

/// `30`, `0.5`, `1.0001`: up to four decimals, trailing zeros dropped (as
/// the app's `CatalogText.degrees` formats a number).
fn short_number(v: f64) -> String {
    let text = format!("{v:.4}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" {
        "0".into()
    } else {
        text.into()
    }
}

/// The descriptor's native resolution: metres of an elevation raster, the
/// source scale of anything else, or unknown with the reason.
fn native_resolution(d: &DatasetDescriptor) -> Estimate<String> {
    match (&d.elevation, &d.detail) {
        (Some(e), _) if e.native_resolution_m.is_some() => {
            let m = e.native_resolution_m.expect("checked above");
            Estimate::known(format!("{} m", short_number(m)))
        }
        (Some(_), Some(detail)) => {
            Estimate::unknown(format!("no single native resolution: {detail}"))
        }
        (Some(_), None) => Estimate::unknown("no single native resolution in the descriptor"),
        (None, Some(detail)) => Estimate::known(detail.clone()),
        (None, None) => Estimate::unknown("not in the descriptor"),
    }
}

/// Observation date, reference year or collection extent, never the build date.
fn observed(d: &DatasetDescriptor) -> Estimate<String> {
    if let Some(year) = d.boundary.as_ref().and_then(|b| b.year) {
        return Estimate::known_with(year.to_string(), "boundary reference year");
    }
    let extent = d
        .service
        .as_ref()
        .and_then(|s| s.stac.as_ref())
        .and_then(|s| s.datetime_extent.as_ref());
    match extent {
        Some((start, end)) if start.is_some() || end.is_some() => Estimate::known_with(
            format!(
                "{} to {}",
                start.as_deref().unwrap_or(".."),
                end.as_deref().unwrap_or("..")
            ),
            OBSERVED_COLLECTION_EXTENT,
        ),
        _ => Estimate::unknown(OBSERVED_NOT_IN_DESCRIPTOR),
    }
}

/// One entry of a comparison: `d`'s facts, `plan` (made for the
/// comparison's area) and `delivery`, what the add would keep, as the
/// session's runner states it.
pub fn comparison_entry(
    d: &DatasetDescriptor,
    plan: &AcquisitionPlan,
    delivery: Estimate<String>,
) -> ComparisonEntry {
    ComparisonEntry {
        boundary: d.boundary.clone(),
        dataset_id: d.id.clone(),
        title: d.title.clone(),
        provider_name: d.provider_name.clone(),
        geometry: d.geometry,
        native_resolution: native_resolution(d),
        source_detail: d.detail.clone(),
        requested_detail: plan.requested_detail.clone(),
        delivery,
        observed: observed(d),
        release: plan.release.clone(),
        licence_status: plan.licence.status,
        licence_name: plan.licence.name.clone(),
        licence_url: plan.licence.url.clone(),
        licence_checked_on: plan.licence.checked_on.clone(),
        attribution_required: d.attribution_required,
        credential: plan.credential.clone(),
        estimates: plan.estimates.clone(),
        zoom: plan.zoom,
        acquirable: plan.acquirable,
        blockers: plan.blockers.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Catalog, GeographicBounds};

    fn area() -> Area {
        let b = GeographicBounds {
            west: 7.5,
            south: 46.0,
            east: 7.7,
            north: 46.2,
        };
        Area::freeze(AreaKind::MapExtent, b, "EPSG:4326", b.to_bbox(), 3).unwrap()
    }

    fn entry(id: &str) -> ComparisonEntry {
        let catalog = Catalog::bundled();
        let d = catalog.describe(id).unwrap();
        let request = crate::PlanRequest {
            area_rule: Default::default(),
            dataset_id: id.into(),
            area: AreaKind::MapExtent,
            clip: true,
            layer_name: None,
            credential: CredentialRef::None,
            zoom: None,
            service_options: None,
            ogc_imagery: None,
        };
        let plan = catalog.plan(&request, area()).unwrap();
        comparison_entry(d, &plan, Estimate::unknown("test"))
    }

    #[test]
    fn comparison_entry_keeps_native_requested_and_unknowns_apart() {
        let glo = entry("copernicus.glo-30");
        assert_eq!(glo.native_resolution, Estimate::known("30 m".to_string()));
        assert_eq!(glo.requested_detail.as_deref(), Some("30 m (1 arc-second)"));
        assert_eq!(glo.source_detail.as_deref(), Some("30 m (1 arc-second)"));
        assert_eq!(
            glo.observed,
            Estimate::unknown(OBSERVED_NOT_IN_DESCRIPTOR.to_string())
        );
        assert_eq!(glo.release.id, "2021");
        assert!(glo.release.pinned);
        assert_eq!(glo.licence_status, LicenceStatus::Known);

        let aws = entry("aws.terrain-tiles");
        assert_eq!(aws.native_resolution.value, None);
        let reason = aws.native_resolution.reason.unwrap();
        assert!(
            reason.starts_with("no single native resolution: "),
            "{reason}"
        );
        assert!(reason.contains("varies"), "{reason}");
        assert!(!aws.release.pinned);
        assert_eq!(aws.zoom, Some(13));

        // A vector dataset's source scale is its native detail.
        let ne = entry("natural-earth.ne_10m_admin_0_countries");
        assert_eq!(ne.native_resolution, Estimate::known("1:10m".to_string()));

        // A licence to check stays a blocker, verbatim.
        let land = entry("overture.land_cover");
        assert!(!land.acquirable);
        assert!(matches!(land.blockers[0], Blocker::LicenceToCheck { .. }));
        assert_eq!(land.licence_status, LicenceStatus::Check);
    }

    #[test]
    fn short_numbers_drop_trailing_zeros() {
        assert_eq!(short_number(30.0), "30");
        assert_eq!(short_number(0.5), "0.5");
        assert_eq!(short_number(10.0), "10");
        assert_eq!(short_number(1.23456), "1.2346");
    }
}
