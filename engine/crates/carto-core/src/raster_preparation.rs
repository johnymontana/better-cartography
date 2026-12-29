//! Versioned, reproducible local raster preparation (#450). Grid coordinates
//! are conventional GIS x/y and identify outer pixel edges, never centres.
use crate::{Bbox, LayerId, terrain::ResolvedHorizontalOperation};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub const MAX_OUTPUT_BYTES: u64 = 96 * 1024 * 1024;
pub const TILE: u32 = 128;
pub const MAX_BANDS: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RasterPrecision {
    #[serde(rename = "uint8")]
    UInt8,
    Int16,
    Float32,
    Float64,
}
impl RasterPrecision {
    pub fn bytes(self) -> u64 {
        match self {
            Self::UInt8 => 1,
            Self::Int16 => 2,
            Self::Float32 => 4,
            Self::Float64 => 8,
        }
    }
    /// Return the actual stored value or reject overflow. Integer results
    /// round ties away from zero. Never saturate finite out-of-range values.
    pub fn convert(self, value: f64) -> Option<f64> {
        if !value.is_finite() {
            return None;
        }
        match self {
            Self::UInt8 if (0.0..=255.).contains(&value) => Some(value.round()),
            Self::Int16 if (-32768.0..=32767.).contains(&value) => Some(value.round()),
            Self::Float32 if (value as f32).is_finite() => Some(f64::from(value as f32)),
            Self::Float64 => Some(value),
            _ => None,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RasterSampling {
    Nearest,
    Bilinear,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RasterScaling {
    Preserve,
    Apply,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RasterRequest {
    pub source: LayerId,
    pub name: String,
    /// Selected one-based source band numbers in output order.
    pub bands: Vec<u32>,
    pub target_epsg: u32,
    /// Top-left outer pixel edge, in target units.
    pub origin: [f64; 2],
    /// Positive x and y pixel sizes. Rows go south.
    pub resolution: [f64; 2],
    /// Columns, rows. Together with origin and resolution fixes the extent.
    pub size: [u32; 2],
    /// One simple open polygon ring in the target CRS. Omit for a rectangle.
    #[serde(default)]
    pub polygon: Option<Vec<[f64; 2]>>,
    pub categorical: bool,
    /// Categorical inputs default to nearest. Required on continuous inputs.
    #[serde(default)]
    pub resampling: Option<RasterSampling>,
    pub datatype: RasterPrecision,
    pub scaling: RasterScaling,
    /// Shared sentinel. A collision with any valid output is refused.
    pub nodata: f64,
    /// Additionally write an internal shared GeoTIFF validity mask.
    pub write_mask: bool,
}

impl RasterRequest {
    pub fn extent(&self) -> Bbox {
        Bbox::new(
            self.origin[0],
            self.origin[1] - self.resolution[1] * f64::from(self.size[1]),
            self.origin[0] + self.resolution[0] * f64::from(self.size[0]),
            self.origin[1],
        )
    }

    pub fn affine(&self) -> [f64; 6] {
        [
            self.origin[0],
            self.resolution[0],
            0.,
            self.origin[1],
            0.,
            -self.resolution[1],
        ]
    }

    /// Conservative uncompressed tiled footprint, including directory,
    /// mask and compression overhead. Staging and adoption each need one copy.
    pub fn validate(&self) -> Result<u64, String> {
        if self.name.trim().is_empty()
            || self.name.len() > 256
            || self.name.chars().any(char::is_control)
        {
            return Err("Use a result name of 1 to 256 printable bytes".into());
        }
        if self.bands.is_empty()
            || self.bands.len() > MAX_BANDS
            || self
                .bands
                .iter()
                .enumerate()
                .any(|(i, b)| *b == 0 || self.bands[..i].contains(b))
        {
            return Err("Select one to four distinct bands, numbered from one".into());
        }
        if self.target_epsg == 0
            || self.size.iter().any(|n| !(1..=65536).contains(n))
            || self.resolution.iter().any(|v| !v.is_finite() || *v <= 0.)
            || !self.extent().is_valid()
            || self.origin[0] + self.resolution[0] == self.origin[0]
            || self.origin[1] - self.resolution[1] == self.origin[1]
        {
            return Err("Use a valid target EPSG code and a finite north-up grid with 1 to 65536 columns and rows".into());
        }
        let e = self.extent();
        if self.target_epsg == 4326
            && (e.min_x < -180. || e.max_x > 180. || e.min_y < -90. || e.max_y > 90.)
        {
            return Err("EPSG:4326 grid edges must fit in longitude and latitude bounds".into());
        }
        if self.categorical
            && (self.resampling == Some(RasterSampling::Bilinear)
                || self.scaling != RasterScaling::Preserve)
        {
            return Err("Category codes require nearest sampling and preserved raw values".into());
        }
        if !self.categorical && self.resampling.is_none() {
            return Err("Choose nearest or bilinear explicitly for continuous data".into());
        }
        if self.datatype.convert(self.nodata) != Some(self.nodata) {
            return Err(
                "Choose an exactly representable finite nodata value for the output type".into(),
            );
        }
        if let Some(points) = &self.polygon {
            validate_ring(points)?;
        }
        let padded = self.size.map(|n| u64::from(n.div_ceil(TILE) * TILE));
        let bytes = padded[0]
            * padded[1]
            * (self.bands.len() as u64 * self.datatype.bytes() + u64::from(self.write_mask));
        let estimate = bytes + bytes / 16 + (1 << 20);
        if estimate > MAX_OUTPUT_BYTES {
            return Err(
                "Estimated GeoTIFF exceeds the 96 MiB managed raster limit. Choose a smaller grid."
                    .into(),
            );
        }
        Ok(estimate)
    }
}

fn validate_ring(points: &[[f64; 2]]) -> Result<(), String> {
    if !(3..=256).contains(&points.len())
        || points
            .iter()
            .flatten()
            .any(|v| !v.is_finite() || v.abs() > 1e12)
    {
        return Err("A mask needs 3 to 256 finite target-coordinate vertices".into());
    }
    let n = points.len();
    let cross = |a: [f64; 2], b: [f64; 2], p: [f64; 2]| {
        (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])
    };
    for i in 0..n {
        let (a, b) = (points[i], points[(i + 1) % n]);
        if cross(a, b, points[(i + 2) % n]) == 0. {
            return Err("Omit repeated, closing and collinear mask vertices".into());
        }
        for j in i + 2..n {
            if i == 0 && j == n - 1 {
                continue;
            }
            let (c, d) = (points[j], points[(j + 1) % n]);
            if (0..2).all(|k| a[k].min(b[k]) <= c[k].max(d[k]) && c[k].min(d[k]) <= a[k].max(b[k]))
                && cross(a, b, c) * cross(a, b, d) <= 0.
                && cross(c, d, a) * cross(c, d, b) <= 0.
            {
                return Err("Mask edges may not cross or touch".into());
            }
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RasterBandFacts {
    pub band: u32,
    pub datatype: String,
    /// Includes NaN when declared by the source.
    pub nodata: Option<String>,
    pub scale: f64,
    pub offset: f64,
    pub unit: String,
    pub masked: bool,
    pub alpha: bool,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RasterSourceFacts {
    pub epsg: u32,
    pub size: [u32; 2],
    pub affine: [f64; 6],
    pub bands: Vec<RasterBandFacts>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RasterPreparation {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class_legend: Option<crate::raster_style::ClassLegend>,
    pub request: RasterRequest,
    pub input: RasterSourceFacts,
    pub source_sha256: String,
    pub output_sha256: String,
    pub valid_pixels: u64,
    pub rounded_samples: u64,
    pub operation: Option<ResolvedHorizontalOperation>,
}
impl RasterPreparation {
    pub fn validate_for(&self, layer: &crate::Layer) -> Result<(), String> {
        self.request.validate()?;
        if self
            .class_legend
            .as_ref()
            .is_some_and(|l| !l.valid() || !self.request.categorical)
        {
            return Err("A class legend requires a categorical grid and valid codes.".into());
        }
        let crate::LayerKind::Raster {
            source:
                crate::RasterSource::File {
                    managed: Some(file),
                    path,
                },
            ..
        } = &layer.kind
        else {
            return Err("A prepared raster needs a managed GeoTIFF".into());
        };
        if self.request.source == layer.id
            || self.source_sha256.len() != 64
            || !self.source_sha256.bytes().all(|c| c.is_ascii_hexdigit())
            || file.bytes == 0
            || file.bytes > MAX_OUTPUT_BYTES
            || self.output_sha256 != file.sha256
            || file.path != format!("assets/rasters/{}.tif", file.sha256)
            || std::path::Path::new(&file.path) != path
            || self.valid_pixels == 0
            || self.valid_pixels > u64::from(self.request.size[0]) * u64::from(self.request.size[1])
            || self.input.epsg == 0
            || self.input.size.contains(&0)
            || self.input.affine.iter().any(|v| !v.is_finite())
            || self.input.bands.len() > 64
            || self.request.bands.iter().any(|n| {
                self.input
                    .bands
                    .get(*n as usize - 1)
                    .is_none_or(|b| b.band != *n || b.alpha)
            })
            || self.input.bands.iter().any(|b| {
                !b.scale.is_finite()
                    || !b.offset.is_finite()
                    || b.unit.len() > 128
                    || b.datatype.len() > 32
                    || b.nodata.as_ref().is_some_and(|s| s.len() > 64)
            })
        {
            return Err("Invalid prepared raster input or output identity".into());
        }
        match &self.operation {
            Some(op)
                if op.source_crs
                    == (crate::Crs::Epsg {
                        code: self.input.epsg,
                    })
                    && op.processing_crs
                        == (crate::Crs::Epsg {
                            code: self.request.target_epsg,
                        }) =>
            {
                op.validate().map_err(|e| e.to_string())
            }
            None if self.input.epsg == self.request.target_epsg => Ok(()),
            _ => Err("Prepared raster coordinate operation does not match its grid".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Layer, LayerSource, Project, RasterSource, RasterStyle,
        command::{AddLayer, History},
        terrain::ManagedTerrainFile,
    };
    fn request() -> RasterRequest {
        RasterRequest {
            source: LayerId::new(),
            name: "Survey".into(),
            bands: vec![1],
            target_epsg: 4326,
            origin: [-110., 41.],
            resolution: [0.01, 0.01],
            size: [8, 8],
            polygon: None,
            categorical: true,
            resampling: None,
            datatype: RasterPrecision::UInt8,
            scaling: RasterScaling::Preserve,
            nodata: 255.,
            write_mask: true,
        }
    }
    #[test]
    fn reject_invalid_or_ambiguous_grid_and_storage() {
        let mut r = request();
        assert!(r.validate().is_ok());
        r.polygon = Some(vec![[0., 0.], [1., 1.], [0., 1.], [1., 0.]]);
        assert!(r.validate().is_err());
        r.polygon = None;
        r.categorical = false;
        assert!(r.validate().is_err());
        r.resampling = Some(RasterSampling::Nearest);
        r.nodata = 999.;
        assert!(r.validate().is_err());
        r.nodata = 0.;
        r.size = [8192, 8192];
        assert!(r.validate().is_err());
        r.size = [8, 8];
        r.bands = vec![1, 1];
        assert!(r.validate().is_err());
        r.bands = vec![1];
        r.resolution[0] = f64::NAN;
        assert!(r.validate().is_err());
        assert_eq!(RasterPrecision::Int16.convert(-2.5), Some(-3.));
        assert_eq!(RasterPrecision::UInt8.convert(-0.1), None);
    }

    #[test]
    fn prepared_raster_requires_reader_26_even_inside_group() {
        let mut p = Project::new("Survey");
        let mut h = History::new();
        let hash = "a".repeat(64);
        let file = ManagedTerrainFile {
            path: format!("assets/rasters/{hash}.tif"),
            sha256: hash.clone(),
            bytes: 100,
        };
        let mut layer = Layer::raster(
            "Survey",
            RasterSource::File {
                path: file.path.clone().into(),
                managed: Some(file),
            },
            RasterStyle::default(),
        );
        let r = request();
        let input = RasterSourceFacts {
            epsg: r.target_epsg,
            size: r.size,
            affine: r.affine(),
            bands: vec![RasterBandFacts {
                band: 1,
                datatype: "Byte".into(),
                nodata: None,
                unit: String::new(),
                scale: 1.,
                offset: 0.,
                masked: false,
                alpha: false,
            }],
        };
        layer.source = Some(LayerSource::RasterPreparationV1 {
            catalog_snapshot: None,
            recipe: Box::new(RasterPreparation {
                class_legend: None,
                request: r,
                input,
                source_sha256: "b".repeat(64),
                output_sha256: hash,
                valid_pixels: 64,
                rounded_samples: 0,
                operation: None,
            }),
        });
        h.execute(
            &mut p,
            Box::new(AddLayer {
                layer: Layer::group("Results", vec![layer]),
                index: None,
            }),
        )
        .unwrap();
        let schema = serde_json::to_value(crate::schema::project()).unwrap();
        let validator = jsonschema::validator_for(&schema).unwrap();
        let mut saved = serde_json::to_value(&p).unwrap();
        assert_eq!(p.schema_version, 26);
        assert!(validator.is_valid(&saved));
        assert_eq!(Project::from_json(&saved.to_string()).unwrap(), p);
        saved["schema_version"] = 23.into();
        assert!(!validator.is_valid(&saved));
        assert!(Project::from_json(&saved.to_string()).is_err());
        h.undo(&mut p).unwrap();
        assert_eq!(p.schema_version, 6);
        h.redo(&mut p).unwrap();
        assert_eq!(p.schema_version, 26);
    }
}
