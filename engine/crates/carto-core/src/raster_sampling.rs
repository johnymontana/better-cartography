//! Bounded point attribution. Raster XY operations never supply a vertical
//! transformation or a datum for elevations or existing point Z coordinates.
use crate::{
    Crs, LayerId,
    derived::DerivedColumn,
    raster_preparation::{RasterSampling, RasterScaling, RasterSourceFacts},
    terrain::ResolvedHorizontalOperation,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub const MAX_SAMPLE_ROWS: usize = 4096;
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FieldCollision {
    Reject,
    Suffix,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SampleOptions {
    pub raster: LayerId,
    pub band: u32,
    pub sampling: RasterSampling,
    /// Preserve returns raw band values. Apply uses raw × scale + offset.
    pub scaling: RasterScaling,
    /// Generate prefix_value, prefix_valid, prefix_reason.
    pub prefix: String,
    pub collision: FieldCollision,
}

impl SampleOptions {
    pub fn validate(&self) -> Result<(), String> {
        if !(1..=64).contains(&self.band)
            || self.prefix.len() > 40
            || !self
                .prefix
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphabetic)
            || !self
                .prefix
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            return Err("Choose a band from 1 to 64 and a field prefix starting with a letter, using up to 40 ASCII letters, digits or underscores.".into());
        }
        Ok(())
    }
    pub fn fields(&self, columns: &[DerivedColumn]) -> Result<[String; 3], String> {
        self.validate()?;
        for n in 1..=columns.len() + 1 {
            let prefix = if n == 1 {
                self.prefix.clone()
            } else {
                format!("{}_{}", self.prefix, n)
            };
            let names = ["value", "valid", "reason"].map(|field| format!("{prefix}_{field}"));
            if !columns.iter().any(|col| {
                names
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(&col.name))
            }) {
                return Ok(names);
            }
            if self.collision == FieldCollision::Reject {
                break;
            }
        }
        Err("Sample field name already exists. Choose a new prefix or use suffixes.".into())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SampleRecipe {
    pub options: SampleOptions,
    /// Input bytes and selected-band georeferencing are independent of the
    /// source vector snapshot in DerivedDescriptor.
    pub raster_sha256: String,
    pub input: RasterSourceFacts,
    pub operation: Option<ResolvedHorizontalOperation>,
    pub fields: [String; 3],
}
impl SampleRecipe {
    pub fn validate(
        &self,
        source: LayerId,
        layer: LayerId,
        crs: &Crs,
        columns: &[DerivedColumn],
    ) -> Result<(), String> {
        self.options.validate()?;
        let Some(split) = columns.len().checked_sub(3) else {
            return Err("Missing sample fields".into());
        };
        let (original, added) = columns.split_at(split);
        let tag = self.raster_sha256.as_bytes();
        if [source, layer].contains(&self.options.raster)
            || tag.len() != 64
            || !tag
                .iter()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
            || self.options.fields(original)? != self.fields
            || added
                .iter()
                .zip(&self.fields)
                .zip(["DOUBLE", "BOOLEAN", "VARCHAR"])
                .any(|((c, name), kind)| c.name != *name || c.data_type != kind)
            || self.input.size.contains(&0)
            || self.input.epsg == 0
            || self.input.bands.len() > 64
            || self.input.affine.iter().any(|v| !v.is_finite())
            || self
                .input
                .bands
                .get(self.options.band as usize - 1)
                .is_none_or(|b| {
                    b.alpha
                        || b.band != self.options.band
                        || !b.scale.is_finite()
                        || !b.offset.is_finite()
                        || b.unit.len() > 128
                })
        {
            return Err("Invalid raster sample metadata, digest or output fields".into());
        }
        let raster = Crs::Epsg {
            code: self.input.epsg,
        };
        match &self.operation {
            Some(op) if op.source_crs == raster && op.processing_crs == *crs => {
                op.validate().map_err(|e| e.to_string())
            }
            None if raster == *crs => Ok(()),
            _ => Err("Raster sample operation does not match the two horizontal CRSs".into()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MissingSample {
    OutsideCoverage,
    Nodata,
    MissingTile,
    TransformFailure,
    MissingGeometry,
    NonFinite,
}
impl MissingSample {
    pub fn code(self) -> &'static str {
        match self {
            Self::OutsideCoverage => "outside_coverage",
            Self::Nodata => "nodata",
            Self::MissingTile => "missing_tile",
            Self::TransformFailure => "transform_failure",
            Self::MissingGeometry => "missing_geometry",
            Self::NonFinite => "non_finite",
        }
    }
}
