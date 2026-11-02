//! Authoritative point coordinates sample one numeric band of an immutable raster.
//! Values retain the band's units. No vertical datum transformation is inferred.
use crate::{
    Crs,
    raster_preparation::{
        PreparedBandInfo, RasterAlphaPolicy, RasterInterpolation, RasterValueMode,
    },
    terrain::{ResolvedHorizontalOperation, VerticalReference},
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PointSampling {
    pub band: u32,
    pub method: RasterInterpolation,
    pub values: RasterValueMode,
    pub alpha: RasterAlphaPolicy,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum SampleMissing {
    OutsideCoverage,
    Nodata,
    MissingTile,
    TransformFailure,
    MissingPoint,
    NonfiniteSample,
}
impl SampleMissing {
    pub fn field_value(self) -> &'static str {
        match self {
            Self::OutsideCoverage => "outside_coverage",
            Self::Nodata => "nodata",
            Self::MissingTile => "missing_tile",
            Self::TransformFailure => "transform_failure",
            Self::MissingPoint => "missing_point",
            Self::NonfiniteSample => "nonfinite_sample",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum PointValue {
    Valid { value: f64 },
    Missing { reason: SampleMissing },
}
impl From<SampleMissing> for PointValue {
    fn from(reason: SampleMissing) -> Self {
        Self::Missing { reason }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PointSampleEvidence {
    pub source_sha256: String,
    pub source_bytes: u64,
    pub raster_size: [u32; 2],
    pub affine: [f64; 6],
    pub points_crs: Crs,
    pub raster_crs: Crs,
    pub operation: ResolvedHorizontalOperation,
    pub band: PreparedBandInfo,
    pub sampling: PointSampling,
    /// Named only when supplied by the corresponding, verified terrain source.
    pub vertical_reference: VerticalReference,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SampleFieldCollision {
    Refuse,
    NumberedPrefix,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SampleFields {
    pub prefix: String,
    pub collision: SampleFieldCollision,
}

impl SampleFields {
    pub fn validate(&self) -> Result<(), String> {
        if self.prefix.is_empty()
            || self.prefix.len() > 48
            || !self.prefix.as_bytes()[0].is_ascii_alphabetic()
            || !self
                .prefix
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            return Err("Use a field prefix of up to 48 ASCII letters, digits and underscores, starting with a letter".into());
        }
        Ok(())
    }
    /// Use one common stem for the value, boolean and reason so fields remain
    /// identifiable as a group when an imported name already occupies a slot.
    pub fn resolve(
        &self,
        existing: &[crate::derived::DerivedField],
    ) -> Result<[String; 3], String> {
        self.validate()?;
        for i in 0..=existing.len() {
            let stem = if i == 0 {
                self.prefix.clone()
            } else {
                format!("{}_{}", self.prefix, i + 1)
            };
            let names = ["value", "valid", "reason"].map(|role| format!("{stem}_{role}"));
            if names
                .iter()
                .all(|n| !existing.iter().any(|f| f.name.eq_ignore_ascii_case(n)))
            {
                return Ok(names);
            }
            if self.collision == SampleFieldCollision::Refuse {
                break;
            }
        }
        Err("Sample field names conflict with existing attributes. Change the prefix or choose numbered prefixes.".into())
    }
}

#[derive(Default, Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SampleCounts {
    pub valid: u64,
    pub missing: std::collections::BTreeMap<SampleMissing, u64>,
}
impl SampleCounts {
    pub fn observe(&mut self, sample: PointValue) {
        match sample {
            PointValue::Valid { .. } => self.valid += 1,
            PointValue::Missing { reason } => *self.missing.entry(reason).or_default() += 1,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PointSamplingRecord {
    pub key_column: String,
    pub fields: SampleFields,
    pub evidence: PointSampleEvidence,
    pub terrain: Option<crate::raster_preparation::TerrainRasterIdentity>,
    pub counts: SampleCounts,
}
impl PointSamplingRecord {
    pub fn validate(&self) -> Result<(), String> {
        let e = &self.evidence;
        self.fields.validate()?;
        crate::derived::DerivedOperation::ExtractByKeyV1 {
            key_column: self.key_column.clone(),
            selection: crate::derived::DerivedSelection::All,
        }
        .validate()?;
        e.operation.validate().map_err(|e| e.to_string())?;
        if e.sampling.band == 0
            || e.sampling.band != e.band.source_band
            || e.source_bytes == 0
            || e.raster_size.contains(&0)
            || e.affine.iter().any(|v| !v.is_finite())
            || !(e.affine[1] * e.affine[5] - e.affine[2] * e.affine[4]).is_finite()
            || e.affine[1] * e.affine[5] == e.affine[2] * e.affine[4]
            || e.operation.source_crs != e.raster_crs
            || e.operation.processing_crs != e.points_crs
            || !e.band.scale.is_finite()
            || !e.band.offset.is_finite()
            || self.counts.missing.values().any(|v| *v == 0)
            || self
                .counts
                .missing
                .contains_key(&SampleMissing::MissingTile)
        {
            return Err("Invalid sampled-point grid, band, CRS or count receipt".into());
        }
        let expected = self
            .terrain
            .as_ref()
            .filter(|t| t.elevation_band.band == e.sampling.band)
            .map(|t| &t.elevation_band.vertical_reference)
            .unwrap_or(&crate::terrain::VerticalReference::Unknown);
        if expected != &e.vertical_reference {
            return Err("Sample vertical reference disagrees with its source-band receipt".into());
        }
        Ok(())
    }
}
