//! Public USGS and USFWS service metadata reviewed 2026-12-29. A plan
//! freezes station identifiers and an inclusive range of calendar days in
//! UTC. Service cursors and live data are never needed to make it.

use crate::{AcquisitionPlan, AreaRule, Blocker, CatalogError};
use chrono::{DateTime, Datelike, NaiveDate};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const STATIONS: &str = "usgs-water.monitoring-locations";
pub const READINGS: &str = "usgs-water.continuous";
pub const WBD: &str = "usgs-hydro.wbd";
pub const FLOWLINES: &str = "usgs-hydro.flowlines";
pub const LEGACY: &str = "usgs-hydro.legacy-nhd";
pub const WETLANDS: &str = "fws-nwi.wetlands";
pub const IMAGERY: &str = "fws-nwi.image-dates";
pub const MAX_STATIONS: usize = 8;
pub const MAX_PAGES: usize = 64;
pub const MAX_ROWS: usize = 25000;
pub const MAX_BYTES: u64 = 32 << 20;

pub fn product(id: &str) -> bool {
    matches!(
        id,
        STATIONS | READINGS | WBD | FLOWLINES | LEGACY | WETLANDS | IMAGERY
    )
}

pub fn station_id(id: &str) -> bool {
    id.strip_prefix("USGS-")
        .is_some_and(|n| (8..=15).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit()))
}

fn date(s: &str) -> Option<NaiveDate> {
    (s.len() == 10 && s.as_bytes()[4] == b'-' && s.as_bytes()[7] == b'-')
        .then(|| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok())
        .flatten()
        .filter(|d| d.year() >= 1800 && d.to_string() == s)
}

pub fn last_month(today: &str) -> Option<(String, String)> {
    let end = date(today)?.with_day(1)?.pred_opt()?;
    Some((end.with_day(1)?.to_string(), end.to_string()))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WaterSelection {
    pub station_ids: Vec<String>,
    pub parameter_code: String,
    pub start: String,
    pub end: String,
}

impl WaterSelection {
    pub fn validate(&self) -> Result<(), CatalogError> {
        let bad = |s: &str| CatalogError::InvalidRequest(s.into());
        if self.station_ids.is_empty()
            || self.station_ids.len() > MAX_STATIONS
            || self.station_ids.iter().any(|id| !station_id(id))
            || self.station_ids.iter().collect::<BTreeSet<_>>().len() != self.station_ids.len()
        {
            return Err(bad(
                "Select one to eight distinct USGS monitoring location IDs.",
            ));
        }
        if !matches!(self.parameter_code.as_str(), "00060" | "00065") {
            return Err(bad("Select discharge (00060) or gage height (00065)."));
        }
        if !date(&self.start)
            .zip(date(&self.end))
            .is_some_and(|(start, end)| (0..31).contains(&(end - start).num_days()))
        {
            return Err(bad(
                "Choose 1–31 consecutive UTC dates in YYYY-MM-DD order.",
            ));
        }
        Ok(())
    }

    pub fn interval(&self) -> String {
        format!("{}T00:00:00Z/{}T23:59:59Z", self.start, self.end)
    }

    /// Preserve the source's timestamp and offset in addition to this
    /// instant. Two identical wall-clock times need not be simultaneous.
    pub fn instant(&self, text: &str) -> Option<i64> {
        let t = DateTime::parse_from_rfc3339(text).ok()?.to_utc();
        let day = t.date_naive();
        (day >= date(&self.start)? && day <= date(&self.end)?).then(|| t.timestamp_micros())
    }

    pub fn label(&self) -> String {
        let measurement = if self.parameter_code == "00060" {
            "Discharge (ft³/s or m³/s)"
        } else {
            "Gage height (ft or m)"
        };
        format!(
            "{measurement} · {} · {} through {} UTC · {}",
            self.parameter_code,
            self.start,
            self.end,
            self.station_ids.join(", ")
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WaterReview {
    /// Public collection names, including the entries beyond page twenty.
    pub collections: Vec<String>,
    /// Confirmed by the last matching local station layer. Never inferred
    /// from names, proximity or another agency's numbering scheme.
    pub station_ids: Vec<String>,
    pub previous_month_start: String,
    pub previous_month_end: String,
    pub previous_readings: Option<String>,
}

pub fn collections() -> Vec<String> {
    include_str!("../assets/usgs-water-collections.txt")
        .lines()
        .map(str::to_owned)
        .collect()
}

pub(crate) fn constrain(plan: &mut AcquisitionPlan) {
    if !product(&plan.dataset_id) {
        return;
    }
    let b = plan.area.bounds;
    if b.east - b.west > 2. || b.north - b.south > 2. || !plan.clip {
        plan.blockers.push(Blocker::AreaUnsupported {
            reason: "Choose a study area up to 2° wide and 2° high and keep Clip enabled.".into(),
        });
    }
    match plan.dataset_id.as_str() {
        READINGS => match plan.service_options.as_ref().and_then(|o| o.water.as_ref()) {
            Some(selection) => plan.requested_detail = Some(selection.label()),
            None => plan.blockers.push(Blocker::ProviderUnavailable {
                owner:
                    "Add monitoring locations, then confirm station IDs, measurement and UTC dates."
                        .into(),
            }),
        },
        STATIONS => {}
        _ => plan.area_rule = AreaRule::Clip,
    }
    plan.acquirable = plan.blockers.is_empty();
    plan.plan_id = plan.expected_id();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn water_dates_ids_and_time_zones_are_bound() {
        assert_eq!(collections().len(), 40);
        assert_eq!(collections()[20], "coordinate-accuracy-codes");
        let (start, end) = last_month("2024-03-18").unwrap();
        assert_eq!(end, "2024-02-29");
        assert_eq!(last_month("2025-01-03").unwrap().0, "2024-12-01");
        let mut s = WaterSelection {
            station_ids: vec!["USGS-06730200".into()],
            parameter_code: "00060".into(),
            start,
            end,
        };
        s.validate().unwrap();
        assert_eq!(
            s.instant("2024-02-02T10:00:00-07:00"),
            s.instant("2024-02-02T17:00:00Z")
        );
        assert!(s.instant("2024-02-29T21:00:00-07:00").is_none());
        assert!(s.instant("2024-02-29T21:00:00").is_none());
        s.end = "2024-02-30".into();
        assert!(s.validate().is_err());
        s.end = "2024-03-05".into();
        assert!(s.validate().is_err());
        s.end = "2024-02-03".into();
        s.station_ids.push(s.station_ids[0].clone());
        assert!(s.validate().is_err());
    }
}
