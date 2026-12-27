//! A route profile is a binding on a normal M5 group. The stored samples
//! and metrics are independent of page placement, chart size and export DPI.
//! The art tree is the single rendered representation, even when offline.
use crate::{
    LayerId,
    raster_preparation::RasterSampling,
    raster_sampling::{MAX_SAMPLE_ROWS, MissingSample},
    terrain::{VerticalReference, VerticalUnit},
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProfileSource {
    pub route: LayerId,
    pub key_column: String,
    pub key: String,
    pub dem: LayerId,
    pub band: u32,
    pub interpolation: RasterSampling,
    pub interval_m: f64,
    /// Fill a missing band unit only. A contradictory declaration is refused.
    pub missing_unit: Option<VerticalUnit>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProfileUnits {
    Metric,
    Imperial,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProfileChart {
    pub title: String,
    pub size_pt: [f64; 2],
    pub units: ProfileUnits,
    pub show_totals: bool,
    pub show_fill: bool,
    pub stroke_rgb: [u8; 3],
    pub fill_rgb: [u8; 3],
    pub stroke_pt: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProfilePosition {
    /// One-based, in source part order. Distance omits the gap between parts.
    pub segment: u32,
    pub distance_m: f64,
    pub elevation_m: Option<f64>,
    pub gap: Option<MissingSample>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProfileMetrics {
    pub length_m: f64,
    pub min_m: f64,
    pub max_m: f64,
    pub segments: u32,
    pub positions: u32,
    pub missing: u32,
    /// Raw positive and negative differences on contiguous measured runs.
    pub ascent_m: Option<f64>,
    pub descent_m: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProfileLineage {
    pub source_revision: u64,
    pub route_sha256: String,
    pub raster_sha256: String,
    pub route_crs: String,
    pub raster_epsg: u32,
    pub band_unit: String,
    pub scale: f64,
    pub offset: f64,
    pub vertical_unit: VerticalUnit,
    pub vertical_reference: VerticalReference,
    /// A versioned policy, fixed by the implementation. No hidden smoothing.
    pub policy: ProfilePolicy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProfilePolicy {
    /// WGS84 ellipsoid, original part order. Restart the spacing at each
    /// part and keep both endpoints. Gaps break the profile and the totals.
    Wgs84StoredPartsRawV1,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RouteProfile {
    pub source: ProfileSource,
    pub chart: ProfileChart,
    pub lineage: ProfileLineage,
    pub positions: Vec<ProfilePosition>,
    pub metrics: ProfileMetrics,
    /// Generated child geometry and content, excluding editable paint.
    pub content_sha256: String,
}

impl ProfileSource {
    pub fn validate(&self) -> Result<(), String> {
        if self.route == self.dem
            || self.key_column.is_empty()
            || self.key_column.len() > 256
            || self.key_column.chars().any(char::is_control)
            || self.key.is_empty()
            || self.key.len() > 1024
            || self.key.chars().any(char::is_control)
            || self.band == 0
            || self.missing_unit == Some(VerticalUnit::Unknown)
        {
            return Err(
                "Choose one route key and a real DEM band with known or explicitly supplied units"
                    .into(),
            );
        }
        if !(0.1..=1_000_000.).contains(&self.interval_m) {
            return Err("Use a sample interval from 0.1 to 1,000,000 metres".into());
        }
        Ok(())
    }
}
impl ProfileChart {
    pub fn validate(&self) -> Result<(), String> {
        if self.title.trim().is_empty()
            || self.title.chars().count() > 48
            || self.title.chars().any(char::is_control)
        {
            return Err("Use a single-line profile title of 1 to 48 characters".into());
        }
        if !(240.0..=4000.0).contains(&self.size_pt[0])
            || !(118.0..=4000.0).contains(&self.size_pt[1])
            || !(0.1..=12.).contains(&self.stroke_pt)
        {
            return Err("Profile size must be at least 240 × 118 pt, at most 4000 pt per side, with a 0.1–12 pt stroke".into());
        }
        Ok(())
    }
}

pub fn metrics(samples: &[ProfilePosition], totals: bool) -> Result<ProfileMetrics, String> {
    if !(2..=MAX_SAMPLE_ROWS).contains(&samples.len()) {
        return Err("Use 2 to 4096 samples. Increase the interval for a long route.".into());
    }
    let mut min = f64::INFINITY;
    let mut max = f64::NEG_INFINITY;
    let (mut up, mut down, mut missing) = (0., 0., 0);
    let mut pairs = 0;
    let mut count = 0;
    let mut segment = 1;
    let mut distance = 0.;
    let mut previous = None::<f64>;
    for p in samples {
        if !p.distance_m.is_finite()
            || p.distance_m > 1e10
            || p.elevation_m.is_some_and(|v| !(-1e7..=1e7).contains(&v))
            || p.elevation_m.is_some() == p.gap.is_some()
        {
            return Err("Invalid profile position".into());
        }
        if p.segment != segment {
            if p.segment != segment + 1 || count < 2 {
                return Err("Invalid profile segment order".into());
            }
            segment = p.segment;
            count = 0;
            previous = None;
        }
        if count == 0 && p.distance_m != distance || count > 0 && p.distance_m <= distance {
            return Err("Invalid within-segment profile distances".into());
        }
        if let Some(v) = p.elevation_m {
            min = min.min(v);
            max = max.max(v);
            if let Some(last) = previous {
                up += (v - last).max(0.);
                down += (last - v).max(0.);
                pairs += 1;
            }
        } else {
            missing += 1;
        }
        previous = p.elevation_m;
        distance = p.distance_m;
        count += 1;
    }
    if count < 2 || pairs == 0 {
        return Err("No connected pair of valid heights. Reduce the interval or choose a DEM covering the route.".into());
    }
    Ok(ProfileMetrics {
        length_m: distance,
        min_m: min,
        max_m: max,
        segments: segment,
        positions: samples.len() as u32,
        missing,
        ascent_m: totals.then_some(up),
        descent_m: totals.then_some(down),
    })
}

impl RouteProfile {
    pub fn validate(&self) -> Result<(), String> {
        self.source.validate()?;
        self.chart.validate()?;
        let l = &self.lineage;
        let unit = VerticalUnit::from_band(&l.band_unit);
        let known = if unit == VerticalUnit::Unknown {
            self.source.missing_unit
        } else {
            Some(unit)
        };
        if known != Some(l.vertical_unit)
            || (unit == VerticalUnit::Unknown && !l.band_unit.trim().is_empty())
            || self
                .source
                .missing_unit
                .is_some_and(|u| u != l.vertical_unit)
            || l.vertical_reference != VerticalReference::Unknown
            || !l.scale.is_finite()
            || !l.offset.is_finite()
            || l.raster_epsg == 0
            || l.route_crs.is_empty()
            || l.route_crs.len() > 16384
            || l.band_unit.len() > 256
            || [&l.route_sha256, &l.raster_sha256, &self.content_sha256]
                .iter()
                .any(|h| h.len() != 64 || !h.bytes().all(|v| v.is_ascii_hexdigit()))
        {
            return Err("Invalid route profile source metadata".into());
        }
        if metrics(&self.positions, self.chart.show_totals)? != self.metrics {
            return Err("Profile totals do not match the stored samples".into());
        }
        Ok(())
    }
}
