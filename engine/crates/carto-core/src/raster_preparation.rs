//! The numeric contract for a materialized raster. Grid coordinates are
//! outer pixel edges, in traditional GIS x/y order in the declared CRS.
use crate::{
    Bbox, Crs,
    terrain::{ResolvedHorizontalOperation, TerrainBand, TerrainProvenance, TerrainSourceId},
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RasterGrid {
    pub crs: Crs,
    /// A shared lattice anchor. The output may start many pixels away.
    pub origin: [f64; 2],
    /// Positive [pixel width, pixel height]; rows run from north to south.
    pub resolution: [f64; 2],
    pub extent: Bbox,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RasterGridLayout {
    pub size: [u32; 2],
    pub affine: [f64; 6],
}

impl RasterGrid {
    pub fn layout(&self) -> Result<RasterGridLayout, String> {
        if !self.extent.is_valid() || !self.extent.has_finite_bounds() {
            return Err(
                "Raster extent must have finite edges and positive width and height".into(),
            );
        }
        if !self.origin.iter().all(|x| x.is_finite())
            || !self.resolution.iter().all(|&x| x.is_finite() && x > 0.)
        {
            return Err("Grid origin must be finite and both resolutions must be positive".into());
        }
        let pixel_edge = |value: f64, axis: usize| -> Result<i64, String> {
            let n = (value - self.origin[axis]) / self.resolution[axis];
            // Allow coordinate subtraction/roundoff, capped well below a pixel.
            // If the actual coordinate is too coarse to resolve this grid, refuse.
            let units = value.abs().max(self.origin[axis].abs()) / self.resolution[axis];
            let tolerance = 16. * f64::EPSILON * units.max(n.abs()).max(1.);
            if !tolerance.is_finite()
                || tolerance > 1e-5
                || !n.is_finite()
                || (n - n.round()).abs() > tolerance
                || n.abs() > 9_007_199_254_740_991.
            {
                return Err("Extent edges must fall on the declared origin and resolution; choose an aligned grid or a coarser resolution".into());
            }
            Ok(n.round() as i64)
        };
        let x0 = pixel_edge(self.extent.min_x, 0)?;
        let x1 = pixel_edge(self.extent.max_x, 0)?;
        let y0 = pixel_edge(self.extent.min_y, 1)?;
        let y1 = pixel_edge(self.extent.max_y, 1)?;
        let dimension = |a: i64, b: i64| {
            u32::try_from(b - a)
                .ok()
                .filter(|&n| n > 0 && n <= i32::MAX as u32)
                .ok_or_else(|| "Raster dimensions must fit a nonempty GDAL grid".to_owned())
        };
        let [dx, dy] = self.resolution;
        Ok(RasterGridLayout {
            size: [dimension(x0, x1)?, dimension(y0, y1)?],
            affine: [
                (x0 as f64).mul_add(dx, self.origin[0]),
                dx,
                0.,
                (y1 as f64).mul_add(dy, self.origin[1]),
                0.,
                -dy,
            ],
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RasterMeaning {
    Categorical,
    Continuous,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RasterInterpolation {
    Nearest,
    Bilinear,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RasterValueMode {
    PreserveRaw,
    ApplyScaleOffset,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RasterSampleType {
    Uint8,
    Int16,
    Uint16,
    Int32,
    Uint32,
    Float32,
    Float64,
}
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum RasterMissing {
    Nan,
    Value { value: f64 },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RasterAlphaPolicy {
    /// Alpha is presentation. Its samples are available as an ordinary
    /// selected band. The source nodata and ordinary validity mask still apply.
    Separate,
    /// Alpha contributes GDAL source coverage, including fractional opacity.
    Coverage,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RasterPreparation {
    pub grid: RasterGrid,
    /// One-based band numbers in requested output order.
    pub bands: Vec<u32>,
    pub meaning: RasterMeaning,
    pub resampling: Option<RasterInterpolation>,
    pub output_type: RasterSampleType,
    pub output_nodata: RasterMissing,
    pub values: RasterValueMode,
    pub alpha: RasterAlphaPolicy,
    /// Explicit consent to representable rounding, recorded with the actual
    /// count of changed samples and maximum absolute loss. Overflow always fails.
    #[serde(default)]
    pub allow_rounding: bool,
    /// An optional polygon or multipolygon in the output grid CRS. Rasterized
    /// against destination pixel centres, with every ring/hole retained.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub polygon_wkt: Option<String>,
}

impl RasterSampleType {
    pub fn bytes(self) -> u64 {
        match self {
            Self::Uint8 => 1,
            Self::Int16 | Self::Uint16 => 2,
            Self::Int32 | Self::Uint32 | Self::Float32 => 4,
            Self::Float64 => 8,
        }
    }
    /// Exact value the declared band can store. An out-of-range conversion
    /// is refused before GDAL could silently clamp it.
    pub fn quantize(self, value: f64) -> Option<f64> {
        if !value.is_finite() {
            return None;
        }
        let integer = |lo: f64, hi: f64| (value >= lo && value <= hi).then(|| value.round());
        match self {
            Self::Uint8 => integer(0., f64::from(u8::MAX)),
            Self::Uint16 => integer(0., f64::from(u16::MAX)),
            Self::Int16 => integer(f64::from(i16::MIN), f64::from(i16::MAX)),
            Self::Uint32 => integer(0., f64::from(u32::MAX)),
            Self::Int32 => integer(f64::from(i32::MIN), f64::from(i32::MAX)),
            Self::Float32 => {
                let x = value as f32;
                x.is_finite().then(|| f64::from(x))
            }
            Self::Float64 => Some(value),
        }
    }
}

impl RasterPreparation {
    pub fn validate(&self) -> Result<(RasterGridLayout, RasterInterpolation), String> {
        let grid = self.grid.layout()?;
        if self.bands.is_empty()
            || self.bands.len() > 32
            || self.bands.contains(&0)
            || self.bands.iter().collect::<BTreeSet<_>>().len() != self.bands.len()
        {
            return Err("Select between 1 and 32 distinct one-based bands".into());
        }
        let sampling = match (self.meaning, self.resampling) {
            (RasterMeaning::Categorical, None | Some(RasterInterpolation::Nearest)) => {
                RasterInterpolation::Nearest
            }
            (RasterMeaning::Categorical, Some(RasterInterpolation::Bilinear)) => {
                return Err("Bilinear interpolation cannot preserve category identities".into());
            }
            (RasterMeaning::Continuous, Some(mode)) => mode,
            (RasterMeaning::Continuous, None) => {
                return Err("Choose nearest or bilinear for continuous data".into());
            }
        };
        match self.output_nodata {
            RasterMissing::Nan
                if !matches!(
                    self.output_type,
                    RasterSampleType::Float32 | RasterSampleType::Float64
                ) =>
            {
                return Err("Choose a representable missing value for an integer band".into());
            }
            RasterMissing::Value { value } if self.output_type.quantize(value) != Some(value) => {
                return Err(
                    "The requested nodata value is not represented exactly by the output type"
                        .into(),
                );
            }
            _ => {}
        }
        if self
            .polygon_wkt
            .as_ref()
            .is_some_and(|w| w.is_empty() || w.len() > 4 * 1024 * 1024)
        {
            return Err("Supply a polygon within the 4 MiB mask geometry limit".into());
        }
        Ok((grid, sampling))
    }

    pub fn staging_bytes(&self) -> Result<u64, String> {
        let (grid, _) = self.validate()?;
        let [w, h] = grid.size;
        // Include tiled edge padding, Float64 analytical staging, final data,
        // one conversion window and a conservative quota for TIFF metadata.
        let working_width = if self.alpha == RasterAlphaPolicy::Coverage {
            16
        } else {
            8
        };
        let pixels = u64::from(w).div_ceil(256) * u64::from(h).div_ceil(256);
        pixels
            .checked_mul(256 * 256)
            .and_then(|n| n.checked_mul(self.bands.len() as u64))
            .and_then(|n| n.checked_mul(working_width + 2 * self.output_type.bytes()))
            .and_then(|n| n.checked_add(n.div_ceil(20)))
            .and_then(|n| n.checked_add(8 * 1024 * 1024))
            .ok_or_else(|| "Raster staging byte estimate overflowed".into())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PreparedBandInfo {
    pub source_band: u32,
    pub data_type: String,
    pub description: String,
    pub units: String,
    pub scale: f64,
    pub offset: f64,
    pub nodata: Option<RasterMissing>,
    pub color_interpretation: String,
    /// Auxiliary GDAL band metadata domains not copied to the output (for
    /// example source statistics, which no longer describe a cropped grid).
    pub omitted_metadata: Vec<String>,
    pub mask: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PreparedRasterInfo {
    pub source_sha256: String,
    pub source_bytes: u64,
    pub source_size: [u32; 2],
    pub source_affine: [f64; 6],
    pub source_crs: Crs,
    pub grid: RasterGridLayout,
    pub operation: ResolvedHorizontalOperation,
    pub bands: Vec<PreparedBandInfo>,
    pub staging_bytes: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct BandResult {
    pub valid: u64,
    pub missing: u64,
    pub rounded: u64,
    pub max_rounding_error: f64,
    pub stored_range: Option<[f64; 2]>,
}

/// Durable sample evidence from the exact input snapshot and materialization.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RasterPreparationRecord {
    pub spec: RasterPreparation,
    pub input: PreparedRasterInfo,
    pub terrain: Option<TerrainRasterIdentity>,
    pub samples: Vec<BandResult>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TerrainRasterIdentity {
    pub source_id: TerrainSourceId,
    pub elevation_band: TerrainBand,
    pub provenance: TerrainProvenance,
}

impl RasterPreparationRecord {
    pub fn validate(&self) -> Result<(), String> {
        let (grid, _) = self.spec.validate()?;
        let cells = u64::from(grid.size[0]) * u64::from(grid.size[1]);
        let input = &self.input;
        if grid != input.grid
            || input.source_size.contains(&0)
            || input.source_bytes == 0
            || input.source_affine.iter().any(|x| !x.is_finite())
            || input.staging_bytes < input.source_bytes
            || input.source_sha256.len() != 64
            || !input
                .source_sha256
                .bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
            || self.spec.bands.len() != input.bands.len()
            || self.samples.len() != input.bands.len()
            || input.operation.source_crs != input.source_crs
            || input.operation.processing_crs != self.spec.grid.crs
        {
            return Err("Raster evidence differs from its grid or selected bands".into());
        }
        input.operation.validate().map_err(|e| e.to_string())?;
        for ((number, band), sample) in self.spec.bands.iter().zip(&input.bands).zip(&self.samples)
        {
            if *number != band.source_band
                || !band.scale.is_finite()
                || !band.offset.is_finite()
                || sample.valid.checked_add(sample.missing) != Some(cells)
                || sample.rounded > sample.valid
                || sample.rounded > 0 && !self.spec.allow_rounding
                || !sample.max_rounding_error.is_finite()
                || sample.max_rounding_error < 0.
                || (sample.rounded > 0) != (sample.max_rounding_error > 0.)
                || (sample.valid > 0) != sample.stored_range.is_some()
                || sample
                    .stored_range
                    .is_some_and(|[a, b]| !a.is_finite() || !b.is_finite() || a > b)
            {
                return Err(
                    "Inconsistent raster band metadata, validity, rounding or range".into(),
                );
            }
        }
        Ok(())
    }
}
