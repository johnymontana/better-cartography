use std::collections::{BTreeMap, BTreeSet};

use super::*;
use crate::{Bbox, Crs};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TerrainErrorCode {
    UnsupportedVersion,
    InvalidParameter,
    InvalidGrid,
    UnsafeReference,
    DuplicateId,
    DanglingInput,
    WrongInputType,
    Cycle,
    MissingProcessing,
    MissingSourceMetadata,
    MissingPreparation,
    UnknownUnits,
    InvalidCrs,
    LegacyNeedsResolution,
    UnsupportedRotation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TerrainDiagnostic {
    pub code: TerrainErrorCode,
    /// Stable, document-relative field path suitable for inspector focus.
    pub path: String,
    pub message: String,
}
impl std::fmt::Display for TerrainDiagnostic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.path, self.message)
    }
}
fn error(
    errors: &mut Vec<TerrainDiagnostic>,
    code: TerrainErrorCode,
    path: impl Into<String>,
    message: impl Into<String>,
) {
    errors.push(TerrainDiagnostic {
        code,
        path: path.into(),
        message: message.into(),
    });
}
fn finite(v: f64) -> bool {
    v.is_finite()
}
fn positive(v: f64) -> bool {
    v.is_finite() && v > 0.0
}
fn normalized(v: f64) -> bool {
    v.is_finite() && (0.0..=1.0).contains(&v)
}
fn range(v: [f64; 2]) -> bool {
    v.iter().all(|v| finite(*v)) && v[0] < v[1]
}
pub(super) fn sha256(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|v| v.is_ascii_hexdigit())
}
pub(super) fn text(s: &str) -> bool {
    !s.trim().is_empty() && !s.chars().any(char::is_control)
}

// A linked file is a filesystem path, not GDAL's virtual filesystem URL
// language. In particular /vsicurl?url=... can hide an encoded signed URL.
pub(super) fn local_file(s: &str) -> bool {
    text(s) && !s.contains("://") && !s.starts_with("/vsi")
}

/// Credential-bearing URLs are resolved outside the document. Deliberately
/// reject all query strings rather than guess which key names contain secrets.
pub(super) fn safe_https(s: &str) -> bool {
    s.strip_prefix("https://").is_some_and(|rest| {
        let host = rest.split('/').next().unwrap_or_default();
        !host.is_empty()
            && !host.starts_with(':')
            && !host.contains(['@', '%'])
            && !s.contains(['?', '#', '\\'])
            && !s.chars().any(|c| c.is_whitespace() || c.is_control())
    })
}
fn known_crs(crs: &Crs) -> bool {
    match crs {
        Crs::Epsg { code } => *code != 0,
        Crs::Proj { definition } => text(definition),
    }
}

impl ManagedTerrainFile {
    pub fn validate(&self) -> Result<(), TerrainDiagnostic> {
        let parts: Vec<_> = self.path.split('/').collect();
        if parts.len() < 3
            || parts[..2] != ["assets", "terrain"]
            || parts.iter().any(|p| {
                p.is_empty()
                    || *p == "."
                    || *p == ".."
                    || p.contains(['\\', ':'])
                    || p.chars().any(char::is_control)
            })
            || !sha256(&self.sha256)
            || self.bytes == 0
        {
            return Err(TerrainDiagnostic {
                code: TerrainErrorCode::UnsafeReference,
                path: "managed_file".into(),
                message: concat!(
                    "use a nonempty assets/terrain/... relative path, a SHA-256 hash and a nonzero size; ",
                    "traversal and absolute paths are forbidden",
                ).into(),
            });
        }
        Ok(())
    }
}

impl TerrainLocation {
    /// Validate durable reference safety and shared terrain XYZ limits before
    /// acquisition. This does not open files or resolve credentials.
    pub fn validate(&self) -> Result<(), TerrainDiagnostic> {
        let safe = match self {
            TerrainLocation::LinkedFile { path } => local_file(path),
            TerrainLocation::Https { url } => safe_https(url),
            TerrainLocation::Managed { file } => file.validate().is_ok(),
            TerrainLocation::TerrainTiles {
                template,
                min_zoom,
                max_zoom,
                tile_size,
                ..
            } => {
                safe_https(template)
                    && template.contains("{z}")
                    && template.contains("{x}")
                    && template.contains("{y}")
                    && min_zoom <= max_zoom
                    && *max_zoom <= 22
                    && tile_size.is_power_of_two()
                    && *tile_size <= 4096
            }
            TerrainLocation::LegacyRaster { source } => match source {
                crate::RasterSource::File { path } => {
                    safe_https(&path.to_string_lossy()) || local_file(&path.to_string_lossy())
                }
                crate::RasterSource::Pmtiles { path_or_url, .. } => {
                    safe_https(path_or_url) || local_file(path_or_url)
                }
                crate::RasterSource::Xyz { url, .. } => safe_https(url),
            },
        };

        if !safe {
            return Err(TerrainDiagnostic {
                code: TerrainErrorCode::UnsafeReference,
                path: "location".into(),
                message: "use a credential-free HTTPS/file reference; terrain tiles require {z}/{x}/{y}, ordered zooms at most 22 and a power-of-two size at most 4096".into(),
            });
        }
        Ok(())
    }
}

impl ProcessingGrid {
    /// Coordinates are accessible only after the whole grid validates.
    pub fn extent(&self) -> Result<Bbox, TerrainDiagnostic> {
        self.validate()?;
        Ok(self.extent_unchecked())
    }
    pub fn center(&self, column: i64, row: i64) -> Result<[f64; 2], TerrainDiagnostic> {
        self.validate()?;
        let c = self.center_unchecked(column, row);
        let next = self.center_unchecked(column.saturating_add(1), row.saturating_add(1));
        if column.unsigned_abs() >= (1u64 << 52)
            || row.unsigned_abs() >= (1u64 << 52)
            || !c.iter().chain(&next).all(|x| x.is_finite())
            || c[0] >= next[0]
            || c[1] <= next[1]
        {
            return Err(TerrainDiagnostic {
                code: TerrainErrorCode::InvalidGrid,
                path: "processing.grid.window".into(),
                message: "halo cell coordinates exceed exact/finite grid addressing".into(),
            });
        }
        Ok(c)
    }
    pub fn validate(&self) -> Result<(), TerrainDiagnostic> {
        // f64 cannot distinguish all adjacent integer cell addresses above 2^53.
        const MAX_CELLS_PER_AXIS: u64 = 1u64 << 52;
        let e = self.extent_unchecked();
        let c = self.center_unchecked(0, 0);
        if !known_crs(&self.crs)
            || !positive(self.resolution_m)
            || !self.origin.iter().all(|v| finite(*v))
            || self.width == 0
            || self.height == 0
            || self.width > MAX_CELLS_PER_AXIS
            || self.height > MAX_CELLS_PER_AXIS
            || self.width.checked_mul(self.height).is_none()
            || !e.is_valid()
            || ![e.min_x, e.min_y, e.max_x, e.max_y]
                .iter()
                .all(|v| finite(*v))
            || c[0] <= self.origin[0]
            || c[1] >= self.origin[1]
            || self.center_unchecked(self.width as i64 - 1, 0)[0] >= e.max_x
            || self.center_unchecked(0, self.height as i64 - 1)[1] <= e.min_y
        {
            return Err(TerrainDiagnostic {
                code: TerrainErrorCode::InvalidGrid,
                path: "processing.grid".into(),
                message: concat!(
                    "processing grid needs a CRS, positive finite metre resolution and nonzero bounded ",
                    "dimensions with representable cell centres/extent",
                ).into(),
            });
        }
        Ok(())
    }
}
impl GridWindow {
    pub fn checked_cells(&self) -> Option<usize> {
        if self.width == 0 || self.height == 0 {
            return None;
        }
        self.x.checked_add(i64::from(self.width))?;
        self.y.checked_add(i64::from(self.height))?;
        (self.width as usize).checked_mul(self.height as usize)
    }
}

/// Conservative automatic choice only: a <=3° by <=3° AOI wholly in one
/// ordinary 6° UTM zone and one hemisphere, between 80°S and 84°N. Broader,
/// polar/equator/antimeridian-crossing regions need explicit preparation.
pub fn suggest_processing_crs(aoi: Bbox) -> Result<Crs, TerrainDiagnostic> {
    let zone = |longitude: f64| (((longitude + 180.0) / 6.0).floor() as u32).saturating_add(1);
    let west = zone(aoi.min_x);
    let east = zone(aoi.max_x);
    if !aoi.is_valid()
        || aoi.min_x < -180.0
        || aoi.max_x >= 180.0
        || aoi.min_y < -80.0
        || aoi.max_y > 84.0
        || aoi.width() > 3.0
        || aoi.height() > 3.0
        || west != east
        || (aoi.min_y < 0.0 && aoi.max_y > 0.0)
        || !(1..=60).contains(&west)
    {
        return Err(TerrainDiagnostic {
            code: TerrainErrorCode::InvalidCrs,
            path: "processing.selection".into(),
            message: concat!(
                "automatic terrain CRS requires a small AOI inside one UTM zone/hemisphere ",
                "(80°S–84°N); choose and validate an explicit metric processing CRS for this extent"
            )
            .into(),
        });
    }
    Ok(Crs::Epsg {
        code: if aoi.max_y <= 0.0 {
            32700 + west
        } else {
            32600 + west
        },
    })
}

/// A native CRS inspector supplies these facts; core never infers units from
/// an EPSG number or a user-provided label. Unknown definitions return Err.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TerrainCrsFacts {
    pub projected: bool,
    pub metres_per_unit: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedTerrainPipeline {
    /// Stable topological order, ties ordered by persistent node ID.
    pub order: Vec<TerrainNodeId>,
    pub output_types: BTreeMap<TerrainNodeId, TerrainValueType>,
}

impl TerrainOperation {
    pub fn output_type(&self) -> TerrainValueType {
        use TerrainValueType::*;
        match self {
            Self::GaussianV1 { .. } | Self::BilateralV1 { .. } | Self::PeronaMalikV1 { .. } => {
                Elevation
            }
            Self::SlopeDegreesV1 { .. } => SlopeDegrees,
            Self::AspectDegreesV1 { .. } => AspectDegrees,
            Self::Classic { .. }
            | Self::Multidirectional { .. }
            | Self::LocalCurvatureLightV1 { .. }
            | Self::HorizonSkyViewV1 { .. }
            | Self::CombineShadeV1 { .. }
            | Self::ScaleBlendShadeV1 { .. }
            | Self::AerialPerspectiveV1 { .. }
            | Self::CurveV1 { .. }
            | Self::LevelsV1 { .. }
            | Self::ClampShadeV1 { .. }
            | Self::BlurShadeV1 { .. }
            | Self::UnsharpShadeV1 { .. }
            | Self::FlattenShadeV1 { .. }
            | Self::RetouchShadeV1 { .. } => ScalarShade,
            Self::ElevationMaskV1 { .. }
            | Self::SlopeMaskV1 { .. }
            | Self::AspectMaskV1 { .. }
            | Self::VectorMaskV1 { .. }
            | Self::PaintedMaskV1 { .. }
            | Self::InvertMaskV1 { .. }
            | Self::CombineMaskV1 { .. }
            | Self::FeatherMaskV1 { .. } => Mask,
            Self::TintV1 { .. }
            | Self::ModulateColorV1 { .. }
            | Self::ShadeToColorV1 { .. }
            | Self::BlendV1 { .. } => Color,
            Self::LegacyUnresolvedPipeline { .. } => Color,
            Self::LegacyUnresolved { parameters, .. } => match parameters {
                LegacyTerrainNode::Generalize { .. } => Elevation,
                _ => ScalarShade,
            },
        }
    }
    pub fn typed_inputs(&self) -> Vec<(TerrainInput, TerrainValueType)> {
        use TerrainValueType::*;
        match self {
            Self::GaussianV1 { elevation, .. }
            | Self::BilateralV1 { elevation, .. }
            | Self::PeronaMalikV1 { elevation, .. }
            | Self::SlopeDegreesV1 { elevation }
            | Self::AspectDegreesV1 { elevation }
            | Self::Classic { elevation, .. }
            | Self::Multidirectional { elevation, .. }
            | Self::LocalCurvatureLightV1 { elevation, .. }
            | Self::HorizonSkyViewV1 { elevation, .. }
            | Self::ElevationMaskV1 { elevation, .. }
            | Self::TintV1 { elevation, .. } => vec![(*elevation, Elevation)],
            Self::ScaleBlendShadeV1 { fine, coarse, .. } => {
                vec![(*fine, ScalarShade), (*coarse, ScalarShade)]
            }
            Self::SlopeMaskV1 { slope, .. } => vec![(*slope, SlopeDegrees)],
            Self::AspectMaskV1 { slope, aspect, .. } => {
                vec![(*slope, SlopeDegrees), (*aspect, AspectDegrees)]
            }
            Self::VectorMaskV1 { .. } | Self::PaintedMaskV1 { .. } => vec![],
            Self::InvertMaskV1 { mask } | Self::FeatherMaskV1 { mask, .. } => vec![(*mask, Mask)],
            Self::CombineMaskV1 { left, right, .. } => vec![(*left, Mask), (*right, Mask)],
            Self::FlattenShadeV1 { shade, mask } => vec![(*shade, ScalarShade), (*mask, Mask)],
            Self::CombineShadeV1 { inputs } => {
                inputs.iter().map(|x| (x.input, ScalarShade)).collect()
            }
            Self::AerialPerspectiveV1 {
                shade, elevation, ..
            } => vec![(*shade, ScalarShade), (*elevation, Elevation)],
            Self::RetouchShadeV1 { shade, .. }
            | Self::CurveV1 { shade, .. }
            | Self::LevelsV1 { shade, .. }
            | Self::ClampShadeV1 { shade, .. }
            | Self::BlurShadeV1 { shade, .. }
            | Self::UnsharpShadeV1 { shade, .. }
            | Self::ShadeToColorV1 { shade } => {
                vec![(*shade, ScalarShade)]
            }
            Self::ModulateColorV1 { color, shade, .. } => {
                vec![(*color, Color), (*shade, ScalarShade)]
            }
            Self::BlendV1 {
                bottom, top, mask, ..
            } => {
                let mut inputs = vec![(*bottom, Color), (*top, Color)];
                if let Some(mask) = mask {
                    inputs.push((*mask, Mask));
                }
                inputs
            }
            Self::LegacyUnresolved { input, .. } => vec![(*input, self.output_type())],
            Self::LegacyUnresolvedPipeline { .. } => {
                vec![(TerrainInput::OriginalElevation, Elevation)]
            }
        }
    }
    /// Only these operations semantically depend on the stored map scale.
    pub fn depends_on_map_scale(&self) -> bool {
        matches!(self, Self::ScaleBlendShadeV1 { .. })
    }
    pub fn algorithm_id(&self) -> &'static str {
        match self {
            Self::GaussianV1 { .. } => "gaussian/1",
            Self::LocalCurvatureLightV1 { .. } => "local-quadratic-curvature-light/1",
            Self::HorizonSkyViewV1 { .. } => "finite-horizon-solid-angle-sky-view/1",
            Self::BilateralV1 { .. } => "bilateral/1",
            Self::PeronaMalikV1 { .. } => "perona-malik/1",
            Self::ScaleBlendShadeV1 { .. } => "log-scale-shade-blend/1",
            Self::SlopeDegreesV1 { .. } => "horn-slope-degrees/1",
            Self::AspectDegreesV1 { .. } => "horn-aspect-degrees/1",
            Self::Classic {
                algorithm: ClassicAlgorithm::HornLambertV1,
                ..
            } => "horn-lambert/1",
            Self::Classic {
                algorithm: ClassicAlgorithm::LegacyHornLambertV0,
                ..
            } => "legacy-horn-lambert/0",
            Self::Multidirectional {
                algorithm: MultidirectionalAlgorithm::MarkV1,
                ..
            } => "mark-multidirectional/1",
            Self::Multidirectional {
                algorithm: MultidirectionalAlgorithm::LegacyEqualFourV0,
                ..
            } => "legacy-equal-four/0",
            Self::CombineShadeV1 { .. } => "weighted-shade/1",
            Self::AerialPerspectiveV1 { .. } => "aerial-perspective/1",
            Self::CurveV1 { .. } => "linear-curve/1",
            Self::LevelsV1 { .. } => "scalar-levels/1",
            Self::ClampShadeV1 { .. } => "scalar-clamp/1",
            Self::BlurShadeV1 { .. } => "scalar-gaussian-blur/1",
            Self::UnsharpShadeV1 { .. } => "scalar-unsharp/1",
            Self::ElevationMaskV1 { .. } => "elevation-mask/1",
            Self::SlopeMaskV1 { .. } => "slope-mask/1",
            Self::AspectMaskV1 { .. } => "aspect-mask/1",
            Self::VectorMaskV1 { .. } => "vector-coverage-4x4/1",
            Self::RetouchShadeV1 { .. } => "georeferenced-shade-retouch/1",
            Self::PaintedMaskV1 { .. } => "georeferenced-painted-mask/1",
            Self::InvertMaskV1 { .. } => "invert-mask/1",
            Self::CombineMaskV1 { .. } => "combine-mask/1",
            Self::FeatherMaskV1 { .. } => "gaussian-mask-3sigma/1",
            Self::FlattenShadeV1 { .. } => "flatten-shade/1",
            Self::TintV1 { .. } => "linear-srgb-tint/1",
            Self::ModulateColorV1 { .. } => "premultiplied-color-shade-modulation/1",
            Self::ShadeToColorV1 { .. } => "linear-grey/1",
            Self::BlendV1 { .. } => "premultiplied-linear-blend/1",
            Self::LegacyUnresolved { .. } => "unresolved-legacy/0",
            Self::LegacyUnresolvedPipeline { .. } => "unresolved-legacy-pipeline/0",
        }
    }
    /// Parameter-only authoring preflight. Graph references and physical support
    /// are checked separately by pipeline validation and the execution planner.
    pub fn valid_parameters(&self) -> bool {
        let light = |a: f64, z: f64| positive(a) && a <= 90.0 && positive(z);
        let curve = |p: &[[f64; 2]]| {
            p.len() >= 2
                && p.len() <= 4096
                && p.iter().flatten().all(|v| normalized(*v))
                && p.windows(2).all(|w| w[0][0] < w[1][0])
        };
        match self {
            Self::GaussianV1 {
                sigma_m,
                truncate_sigma,
                ..
            } => positive(*sigma_m) && positive(*truncate_sigma) && *truncate_sigma <= 8.0,
            Self::BilateralV1 {
                spatial_sigma_m,
                range_sigma_m,
                truncate_sigma,
                ..
            } => {
                positive(*spatial_sigma_m)
                    && positive(*range_sigma_m)
                    && positive(*truncate_sigma)
                    && *truncate_sigma <= 8.0
            }
            Self::PeronaMalikV1 {
                diffusion_sigma_m,
                gradient_threshold,
                ..
            } => positive(*diffusion_sigma_m) && positive(*gradient_threshold),
            Self::ScaleBlendShadeV1 { scale_anchors, .. } => {
                range(*scale_anchors) && positive(scale_anchors[0])
            }
            Self::Classic {
                azimuth_deg,
                altitude_deg,
                z_factor,
                ..
            } => finite(*azimuth_deg) && light(*altitude_deg, *z_factor),
            Self::Multidirectional {
                altitude_deg,
                z_factor,
                ..
            } => light(*altitude_deg, *z_factor),
            Self::LocalCurvatureLightV1 {
                radius_m,
                curvature_scale_per_m,
                azimuth_deg,
                altitude_deg,
                z_factor,
                max_turn_deg,
                strength,
                ..
            } => {
                positive(*radius_m)
                    && positive(*curvature_scale_per_m)
                    && finite(*azimuth_deg)
                    && light(*altitude_deg, *z_factor)
                    && (-45.0..=45.0).contains(max_turn_deg)
                    && normalized(*strength)
            }
            Self::HorizonSkyViewV1 {
                radius_m,
                preview,
                final_sampling,
                ..
            } => preview.validate_nested(*final_sampling, *radius_m).is_ok(),
            Self::CombineShadeV1 { inputs } => {
                !inputs.is_empty()
                    && inputs.len() <= 256
                    && inputs.iter().all(|i| finite(i.weight) && i.weight >= 0.0)
                    && positive(inputs.iter().map(|i| i.weight).sum())
            }
            Self::AerialPerspectiveV1 {
                range_m,
                strength,
                brightness,
                ..
            } => range(*range_m) && normalized(*strength) && normalized(*brightness),
            Self::CurveV1 { points, .. } => curve(points),
            Self::LevelsV1 {
                input_range,
                gamma,
                output_range,
                ..
            } => {
                range(*input_range)
                    && input_range.iter().all(|v| normalized(*v))
                    && (0.1..=10.0).contains(gamma)
                    && output_range.iter().all(|v| normalized(*v))
                    && output_range[0] <= output_range[1]
            }
            Self::ClampShadeV1 { range, .. } => {
                range.iter().all(|v| normalized(*v)) && range[0] <= range[1]
            }
            Self::BlurShadeV1 {
                sigma_m,
                truncate_sigma,
                ..
            } => positive(*sigma_m) && positive(*truncate_sigma) && *truncate_sigma <= 8.0,
            Self::UnsharpShadeV1 {
                sigma_m,
                truncate_sigma,
                amount,
                ..
            } => {
                positive(*sigma_m)
                    && positive(*truncate_sigma)
                    && *truncate_sigma <= 8.0
                    && (0.0..=8.0).contains(amount)
            }
            Self::ElevationMaskV1 { range_m, .. } => range(*range_m),
            Self::SlopeMaskV1 { range_deg, .. } => {
                range(*range_deg) && range_deg[0] >= 0. && range_deg[1] <= 90.
            }
            Self::AspectMaskV1 { range, .. } => match range {
                TerrainAspectRange::FullCircle => true,
                TerrainAspectRange::Sector { start_deg, end_deg } => {
                    finite(*start_deg)
                        && finite(*end_deg)
                        && (0.0..360.0).contains(start_deg)
                        && (0.0..360.0).contains(end_deg)
                        && start_deg != end_deg
                }
            },
            Self::VectorMaskV1 { layer, filter } => {
                !layer.0.is_nil()
                    && filter
                        .as_ref()
                        .is_none_or(|s| !s.trim().is_empty() && s.len() <= 65536)
            }
            Self::RetouchShadeV1 { edits, .. } | Self::PaintedMaskV1 { edits } => !edits.0.is_nil(),
            Self::InvertMaskV1 { .. }
            | Self::CombineMaskV1 { .. }
            | Self::FlattenShadeV1 { .. } => true,
            Self::FeatherMaskV1 { sigma_m, .. } => finite(*sigma_m) && *sigma_m >= 0.0,
            Self::TintV1 {
                stops, reference_m, ..
            } => {
                finite(*reference_m)
                    && stops.len() >= 2
                    && stops.len() <= 4096
                    && stops
                        .iter()
                        .all(|s| finite(s.elevation_m) && s.srgb.iter().all(|v| normalized(*v)))
                    && stops
                        .windows(2)
                        .all(|w| w[0].elevation_m < w[1].elevation_m)
            }
            Self::ShadeToColorV1 { .. }
            | Self::SlopeDegreesV1 { .. }
            | Self::AspectDegreesV1 { .. } => true,
            Self::BlendV1 { opacity, .. } => normalized(*opacity),
            Self::ModulateColorV1 { strength, .. } => normalized(*strength),
            Self::LegacyUnresolvedPipeline { pipeline } => pipeline.finite(),
            Self::LegacyUnresolved { parameters, .. } => match parameters {
                LegacyTerrainNode::Generalize { radius_px } => {
                    finite(*radius_px) && *radius_px >= 0.0
                }
                LegacyTerrainNode::AerialPerspective { strength } => normalized(*strength),
                LegacyTerrainNode::Curve { points } => curve(points),
                _ => false,
            },
        }
    }
}

impl TerrainPipeline {
    pub fn validate(&self) -> Result<ValidatedTerrainPipeline, Vec<TerrainDiagnostic>> {
        let mut errors = Vec::new();
        if self.version != PIPELINE_VERSION {
            error(
                &mut errors,
                TerrainErrorCode::UnsupportedVersion,
                "pipeline.version",
                "unsupported terrain pipeline version",
            );
        }
        if self.nodes.is_empty() || self.nodes.len() > 4096 {
            error(
                &mut errors,
                TerrainErrorCode::InvalidParameter,
                "pipeline.nodes",
                "a pipeline needs between 1 and 4096 nodes",
            );
        }
        let mut types = BTreeMap::new();
        for n in &self.nodes {
            let path = format!("pipeline.nodes.{}", n.id.0);
            if types.insert(n.id, n.operation.output_type()).is_some() {
                error(
                    &mut errors,
                    TerrainErrorCode::DuplicateId,
                    &path,
                    "duplicate node ID",
                );
            }
            if !n.operation.valid_parameters() {
                error(
                    &mut errors,
                    TerrainErrorCode::InvalidParameter,
                    &path,
                    if matches!(n.operation, TerrainOperation::TintV1 { .. }) {
                        "tint needs 2–4096 strictly increasing finite metre stops (no duplicates), finite reference_m, and sRGB/alpha channels in [0,1]"
                    } else {
                        "invalid/nonfinite parameters; check units, ordered stops, light ranges and nonzero weights"
                    },
                );
            }
            if !n.enabled && n.bypass.is_none() {
                error(
                    &mut errors,
                    TerrainErrorCode::WrongInputType,
                    &path,
                    "a disabled node needs an explicit bypass with the same output type",
                );
            }
        }
        let type_of = |input: TerrainInput| match input {
            TerrainInput::OriginalElevation => Some(TerrainValueType::Elevation),
            TerrainInput::Node { id } => types.get(&id).copied(),
        };
        let mut dependencies: BTreeMap<TerrainNodeId, BTreeSet<TerrainNodeId>> = BTreeMap::new();
        for node in &self.nodes {
            let path = format!("pipeline.nodes.{}", node.id.0);
            let mut inputs = node.operation.typed_inputs();
            if let Some(bypass) = node.bypass {
                inputs.push((bypass, node.operation.output_type()));
            }
            let deps = dependencies.entry(node.id).or_default();
            for (input, expected) in inputs {
                match type_of(input) {
                    None => error(
                        &mut errors,
                        TerrainErrorCode::DanglingInput,
                        &path,
                        "input refers to a missing node",
                    ),
                    Some(actual) if actual != expected => error(
                        &mut errors,
                        TerrainErrorCode::WrongInputType,
                        &path,
                        format!("expected {expected:?}, received {actual:?}"),
                    ),
                    _ => {}
                }
                if let TerrainInput::Node { id } = input {
                    deps.insert(id);
                }
            }
        }
        if type_of(self.output).is_none() {
            error(
                &mut errors,
                TerrainErrorCode::DanglingInput,
                "pipeline.output",
                "output refers to a missing node",
            );
        }
        if !errors.is_empty() {
            return Err(errors);
        }
        // Iterative Kahn traversal: malformed deeply nested documents cannot
        // overflow a recursive validation stack.
        let mut ready: BTreeSet<_> = dependencies
            .iter()
            .filter(|(_, d)| d.is_empty())
            .map(|(id, _)| *id)
            .collect();
        let mut order = Vec::with_capacity(self.nodes.len());
        while let Some(id) = ready.pop_first() {
            order.push(id);
            for (next, deps) in &mut dependencies {
                if deps.remove(&id) && deps.is_empty() {
                    ready.insert(*next);
                }
            }
        }
        if order.len() != self.nodes.len() {
            error(
                &mut errors,
                TerrainErrorCode::Cycle,
                "pipeline.nodes",
                "terrain graph contains a cycle; every input must resolve acyclically to original elevation",
            );
            return Err(errors);
        }
        Ok(ValidatedTerrainPipeline {
            order,
            output_types: types,
        })
    }
}

impl TerrainSource {
    /// Check a fully inspected/prepared source before publishing it. Shares
    /// TerrainDocument's source storage rules without requiring a pipeline.
    /// Managed references must agree with the supplied durable inventory.
    pub fn validate_prepared(
        &self,
        processing: &ProcessingGrid,
        managed_files: &[ManagedTerrainFile],
    ) -> Result<(), Vec<TerrainDiagnostic>> {
        let mut errors = Vec::new();
        if let Err(e) = processing.validate() {
            errors.push(e);
        }
        let mut paths = BTreeSet::new();
        for file in managed_files {
            if let Err(e) = file.validate() {
                errors.push(e);
            }
            if !paths.insert(&file.path) {
                error(
                    &mut errors,
                    TerrainErrorCode::UnsafeReference,
                    "managed_files",
                    "duplicate managed asset path",
                );
            }
        }
        self.validate_storage_in(Some(processing), managed_files, false, &mut errors);
        if self.preparation.is_none() || self.band.sample_type.is_none() {
            error(
                &mut errors,
                TerrainErrorCode::MissingPreparation,
                format!("sources.{}", self.id.0),
                "prepared sources require native sample type and pinned preparation metadata",
            );
        }
        if matches!(self.location, TerrainLocation::LegacyRaster { .. }) {
            error(
                &mut errors,
                TerrainErrorCode::LegacyNeedsResolution,
                format!("sources.{}", self.id.0),
                "resolve legacy imagery references as explicit elevation sources before preparation",
            );
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    fn validate_storage_in(
        &self,
        processing: Option<&ProcessingGrid>,
        managed_files: &[ManagedTerrainFile],
        unresolved: bool,
        errors: &mut Vec<TerrainDiagnostic>,
    ) {
        let source = self;
        let path = format!("sources.{}", source.id.0);
        if source.location.validate().is_err()
            || source
                .provenance
                .source_url
                .as_ref()
                .is_some_and(|s| !safe_https(s))
        {
            error(
                errors,
                TerrainErrorCode::UnsafeReference,
                &path,
                "source reference is unsafe; persist credential-free HTTPS URLs without user info/query/fragment, or a validated file reference",
            );
        }
        if !unresolved
            && (source.revision.is_none()
                || source.horizontal_crs.is_none()
                || source.geo_transform.is_none()
                || source.size.is_none())
        {
            error(
                errors,
                TerrainErrorCode::MissingSourceMetadata,
                &path,
                "source fingerprint, CRS, affine and dimensions are required",
            );
        }
        if !unresolved && source.band.vertical_unit == VerticalUnit::Unknown {
            error(
                errors,
                TerrainErrorCode::UnknownUnits,
                &path,
                "resolve elevation units explicitly before publishing new terrain",
            );
        }
        if let TerrainLocation::Managed { file } = &source.location
            && !managed_files.contains(file)
        {
            error(
                errors,
                TerrainErrorCode::UnsafeReference,
                &path,
                "managed source must match a durable inventory entry by path, hash and size",
            );
        }
        if let TerrainLocation::Managed { file } = &source.location
            && let Some(SourceRevision::Sha256 { value }) = &source.revision
            && !value.eq_ignore_ascii_case(&file.sha256)
        {
            error(
                errors,
                TerrainErrorCode::UnsafeReference,
                &path,
                "managed source revision must agree with its inventory content hash",
            );
        }
        let band = &source.band;
        let nodata_type_valid = match (band.sample_type, band.nodata) {
            (
                Some(TerrainSampleType::Int64),
                TerrainNodata::Value(_) | TerrainNodata::UInt64(_) | TerrainNodata::Nan,
            )
            | (
                Some(TerrainSampleType::UInt64),
                TerrainNodata::Value(_) | TerrainNodata::Int64(_) | TerrainNodata::Nan,
            ) => false,
            (Some(TerrainSampleType::Int64), TerrainNodata::Int64(_))
            | (Some(TerrainSampleType::UInt64), TerrainNodata::UInt64(_)) => true,
            (_, TerrainNodata::Int64(_) | TerrainNodata::UInt64(_)) => false,
            (Some(kind), TerrainNodata::Nan) => matches!(
                kind,
                TerrainSampleType::Float32 | TerrainSampleType::Float64
            ),
            _ => true,
        };
        if !nodata_type_valid {
            error(
                errors,
                TerrainErrorCode::InvalidParameter,
                &path,
                "nodata must match the inspected native sample type; 64-bit integer sentinels use exact decimal variants",
            );
        }
        if let Some(preparation) = &source.preparation {
            if let Err(e) = preparation.validate() {
                errors.push(e);
            }
            let operation = &preparation.horizontal_operation;
            if source.horizontal_crs.as_ref() != Some(&operation.source_crs)
                || processing.is_none_or(|grid| grid.crs != operation.processing_crs)
            {
                error(
                    errors,
                    TerrainErrorCode::InvalidCrs,
                    &path,
                    "prepared horizontal operation must match the source and processing CRS",
                );
            }
            if !managed_files.contains(&preparation.dependency_manifest)
                || operation.grids.iter().any(|g| {
                    g.managed_file
                        .as_ref()
                        .is_some_and(|f| !managed_files.contains(f))
                })
            {
                error(
                    errors,
                    TerrainErrorCode::UnsafeReference,
                    &path,
                    "prepared manifests and managed projection resources must match the durable inventory",
                );
            }
            let zoom_valid = match &source.location {
                TerrainLocation::TerrainTiles {
                    min_zoom, max_zoom, ..
                } => preparation
                    .acquisition_zoom
                    .is_some_and(|z| (*min_zoom..=*max_zoom).contains(&z)),
                _ => preparation.acquisition_zoom.is_none(),
            };
            if !zoom_valid {
                error(
                    errors,
                    TerrainErrorCode::InvalidParameter,
                    &path,
                    "terrain tile preparation needs an acquisition zoom inside its declared range; numeric files have no tile zoom",
                );
            }
        }
        if band.band == 0
            || !finite(band.scale)
            || !finite(band.offset)
            || matches!(&band.vertical_reference, VerticalReference::Named { name } if !text(name))
            || matches!(band.nodata, TerrainNodata::Value(v) if !finite(v))
        {
            error(
                errors,
                TerrainErrorCode::InvalidParameter,
                &path,
                "band must be 1-based with finite scale/offset; use explicit nan nodata rather than a nonfinite numeric sentinel",
            );
        }
        if source
            .horizontal_crs
            .as_ref()
            .is_some_and(|c| !known_crs(c))
        {
            error(
                errors,
                TerrainErrorCode::InvalidCrs,
                &path,
                "source CRS is empty or invalid",
            );
        }
        if source.geo_transform.is_some_and(|v| {
            !v.iter().all(|x| finite(*x))
                || !finite(v[1] * v[5] - v[2] * v[4])
                || v[1] * v[5] - v[2] * v[4] == 0.0
        }) {
            error(
                errors,
                TerrainErrorCode::InvalidGrid,
                &path,
                "source affine must be finite and nonsingular",
            );
        }
        if let (Some(t), Some([width, height])) = (source.geo_transform, source.size) {
            let corners = [
                [0.0, 0.0],
                [width as f64, 0.0],
                [0.0, height as f64],
                [width as f64, height as f64],
            ];
            if corners.iter().any(|[x, y]| {
                !(t[0] + x * t[1] + y * t[2]).is_finite()
                    || !(t[3] + x * t[4] + y * t[5]).is_finite()
            }) {
                error(
                    errors,
                    TerrainErrorCode::InvalidGrid,
                    &path,
                    "source corner coordinates overflow its affine transform",
                );
            }
        }
        if source.size.is_some_and(|[w, h]| {
            w == 0 || h == 0 || w > (1u64 << 52) || h > (1u64 << 52) || w.checked_mul(h).is_none()
        }) {
            error(
                errors,
                TerrainErrorCode::InvalidGrid,
                &path,
                "source dimensions must be nonzero without overflow",
            );
        }
        if source.revision.as_ref().is_some_and(|r| match r {
            SourceRevision::Sha256 { value } => !sha256(value),
            SourceRevision::Remote {
                etag,
                content_length,
                last_modified,
            } => {
                !text(etag)
                    || *content_length == 0
                    || last_modified.as_ref().is_some_and(|v| !text(v))
            }
        }) {
            error(
                errors,
                TerrainErrorCode::InvalidParameter,
                &path,
                "source revision needs a SHA-256 hash or a nonempty remote ETag/length",
            );
        }
    }
}

impl TerrainDocument {
    fn validate_retouch_storage(&self, errors: &mut Vec<TerrainDiagnostic>) {
        let mut expected = BTreeMap::new();
        for file in &self.source_managed_files {
            if let Err(e) = file.validate() {
                errors.push(e);
            }
            if expected
                .insert(file.path.to_ascii_lowercase(), file)
                .is_some()
            {
                error(
                    errors,
                    TerrainErrorCode::UnsafeReference,
                    "source_managed_files",
                    "duplicate physical asset path",
                );
            }
        }
        if self.retouch.len() > 64 {
            error(
                errors,
                TerrainErrorCode::InvalidParameter,
                "retouch",
                "a document may retain at most 64 retouch layers",
            );
        }
        let mut ids = BTreeSet::new();
        for layer in &self.retouch {
            if layer.id.0.is_nil() || !ids.insert(layer.id) {
                error(
                    errors,
                    TerrainErrorCode::DuplicateId,
                    "retouch",
                    "retouch layer IDs must be unique and non-nil",
                );
            }
            if let Err(message) = layer.validate() {
                error(
                    errors,
                    TerrainErrorCode::UnsafeReference,
                    "retouch",
                    message,
                );
            }
            for file in &layer.resources {
                if let Some(previous) = expected.insert(file.path.to_ascii_lowercase(), file)
                    && previous != file
                {
                    error(
                        errors,
                        TerrainErrorCode::UnsafeReference,
                        "retouch.resources",
                        "a managed path names different immutable content",
                    );
                }
            }
        }
        let actual: BTreeMap<_, _> = self
            .managed_files
            .iter()
            .map(|f| (f.path.to_ascii_lowercase(), f))
            .collect();
        if actual.len() != self.managed_files.len() || actual != expected {
            error(
                errors,
                TerrainErrorCode::UnsafeReference,
                "managed_files",
                "package inventory must exactly equal physical sources and retained retouch resources",
            );
        }
        for node in &self.pipeline.nodes {
            let (id, kind) = match &node.operation {
                TerrainOperation::RetouchShadeV1 { edits, .. } => {
                    (*edits, TerrainRetouchKind::Shade)
                }
                TerrainOperation::PaintedMaskV1 { edits } => (*edits, TerrainRetouchKind::Mask),
                _ => continue,
            };
            if !self
                .retouch
                .iter()
                .any(|layer| layer.id == id && layer.kind == kind)
            {
                error(
                    errors,
                    TerrainErrorCode::UnsafeReference,
                    format!("pipeline.nodes.{}", node.id.0),
                    "retouch node needs a matching retained artwork layer of the correct kind",
                );
            }
        }
    }
    /// Structural/storage checks allow unresolved legacy metadata. No native I/O
    /// is performed. Readiness checks below must precede allocation/computation.
    pub fn validate_storage(&self) -> Result<(), Vec<TerrainDiagnostic>> {
        let mut errors = self.pipeline.validate().err().unwrap_or_default();
        if self.version != TERRAIN_VERSION {
            error(
                &mut errors,
                TerrainErrorCode::UnsupportedVersion,
                "version",
                "unsupported terrain document version",
            );
        }
        if self.sources.is_empty() || self.sources.len() > 1024 {
            error(
                &mut errors,
                TerrainErrorCode::InvalidParameter,
                "sources",
                "provide 1–1024 ordered elevation sources",
            );
        }
        let unresolved = self.is_unresolved_legacy();
        if let Some(preprocessing) = &self.preprocessing
            && let Err(e) = preprocessing.validate()
        {
            errors.push(e);
        }
        if self.legacy.as_ref().is_some_and(|p| !p.finite()) {
            error(
                &mut errors,
                TerrainErrorCode::InvalidParameter,
                "legacy",
                "legacy parameters must be finite and bounded",
            );
        }
        if !unresolved && (self.processing.is_none() || self.map_scale_denominator.is_none()) {
            error(
                &mut errors,
                TerrainErrorCode::MissingProcessing,
                "processing",
                "new terrain requires explicit processing and map scale; only unchanged unresolved legacy imports may omit them",
            );
        }
        let mut ids = BTreeSet::new();
        for source in &self.sources {
            let path = format!("sources.{}", source.id.0);
            if !ids.insert(source.id) {
                error(
                    &mut errors,
                    TerrainErrorCode::DuplicateId,
                    &path,
                    "duplicate source ID",
                );
            }
            source.validate_storage_in(
                self.processing.as_ref().map(|p| &p.grid),
                &self.source_managed_files,
                unresolved,
                &mut errors,
            );
        }
        if let Some(processing) = &self.processing {
            if let Err(e) = processing.grid.validate() {
                errors.push(e);
            }
            if let ProcessingSelection::AutoUtm { aoi_wgs84 } = processing.selection {
                match suggest_processing_crs(aoi_wgs84) {
                    Ok(crs) if crs == processing.grid.crs => {}
                    Ok(_) => error(
                        &mut errors,
                        TerrainErrorCode::InvalidCrs,
                        "processing",
                        "automatic CRS differs from the stored AOI's selected UTM zone",
                    ),
                    Err(e) => errors.push(e),
                }
            }
        }
        if self.map_scale_denominator.is_some_and(|s| !positive(s)) {
            error(
                &mut errors,
                TerrainErrorCode::InvalidParameter,
                "map_scale_denominator",
                "map scale must be a finite positive denominator, independent of viewport zoom/DPI",
            );
        }
        self.validate_retouch_storage(&mut errors);
        let mut paths = BTreeSet::new();
        for file in &self.managed_files {
            if let Err(e) = file.validate() {
                errors.push(e);
            }
            if !paths.insert(&file.path) {
                error(
                    &mut errors,
                    TerrainErrorCode::UnsafeReference,
                    "managed_files",
                    "duplicate managed asset path",
                );
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    pub fn validate_for_execution(
        &self,
        view_rotation_deg: f64,
        inspect_crs: impl Fn(&Crs) -> Result<TerrainCrsFacts, String>,
    ) -> Result<ValidatedTerrainPipeline, Vec<TerrainDiagnostic>> {
        let mut errors = self.validate_storage().err().unwrap_or_default();
        if self.preprocessing.is_none() {
            error(
                &mut errors,
                TerrainErrorCode::MissingPreparation,
                "preprocessing",
                "prepare a versioned resampling and optional void-fill policy before computing terrain",
            );
        }
        if !view_rotation_deg.is_finite() || view_rotation_deg != 0.0 {
            error(
                &mut errors,
                TerrainErrorCode::UnsupportedRotation,
                "view.rotation_deg",
                "M2 terrain requires zero view rotation; rotated terrain is tracked in #171",
            );
        }
        match &self.processing {
            None => error(
                &mut errors,
                TerrainErrorCode::MissingProcessing,
                "processing",
                "choose a metric processing CRS, aligned grid and resolution before computing legacy terrain",
            ),
            Some(p) => match inspect_crs(&p.grid.crs) {
                Ok(f)
                    if f.projected
                        && f.metres_per_unit
                            .is_some_and(|u| u.is_finite() && (u - 1.0).abs() <= 1e-12) => {}
                Ok(_) => error(
                    &mut errors,
                    TerrainErrorCode::InvalidCrs,
                    "processing.grid.crs",
                    "processing CRS must be projected with metre horizontal units; warp geographic/feet inputs first",
                ),
                Err(message) => error(
                    &mut errors,
                    TerrainErrorCode::InvalidCrs,
                    "processing.grid.crs",
                    message,
                ),
            },
        }
        if self.map_scale_denominator.is_none() {
            error(
                &mut errors,
                TerrainErrorCode::MissingProcessing,
                "map_scale_denominator",
                "set an explicit cartographic map scale before computing terrain",
            );
        }
        for s in &self.sources {
            let path = format!("sources.{}", s.id.0);
            if s.preparation.is_none() || s.band.sample_type.is_none() {
                error(
                    &mut errors,
                    TerrainErrorCode::MissingPreparation,
                    &path,
                    "prepare native sample types, dependency identities and a resolved horizontal operation before computation",
                );
            }
            if s.revision.is_none()
                || s.horizontal_crs.is_none()
                || s.geo_transform.is_none()
                || s.size.is_none()
            {
                error(
                    &mut errors,
                    TerrainErrorCode::MissingSourceMetadata,
                    &path,
                    "prepare source fingerprint, CRS, affine and dimensions before computation",
                );
            }
            if let Some(crs) = &s.horizontal_crs
                && let Err(message) = inspect_crs(crs)
            {
                error(&mut errors, TerrainErrorCode::InvalidCrs, &path, message);
            }
            if s.band.vertical_unit == VerticalUnit::Unknown {
                error(
                    &mut errors,
                    TerrainErrorCode::UnknownUnits,
                    &path,
                    "elevation units are unknown; explicitly resolve and record the assumption before computation",
                );
            }
            if matches!(s.location, TerrainLocation::LegacyRaster { .. }) {
                error(
                    &mut errors,
                    TerrainErrorCode::LegacyNeedsResolution,
                    &path,
                    "legacy imagery/tile source needs an explicit elevation encoding/source resolution",
                );
            }
        }
        for layer in &self.retouch {
            if layer.enabled
                && self
                    .processing
                    .as_ref()
                    .is_none_or(|p| p.grid != layer.grid)
            {
                error(
                    &mut errors,
                    TerrainErrorCode::InvalidGrid,
                    "retouch.grid",
                    "retouch artwork remains on its original fixed grid; explicitly review incompatible processing changes before execution",
                );
            }
        }
        for n in &self.pipeline.nodes {
            if matches!(
                n.operation,
                TerrainOperation::LegacyUnresolved { .. }
                    | TerrainOperation::LegacyUnresolvedPipeline { .. }
            ) {
                error(
                    &mut errors,
                    TerrainErrorCode::LegacyNeedsResolution,
                    format!("pipeline.nodes.{}", n.id.0),
                    "legacy filter/tone had no implemented math; choose a versioned replacement explicitly",
                );
            }
        }
        if let Ok(plan) = self.pipeline.validate() {
            let output = match self.pipeline.output {
                TerrainInput::OriginalElevation => TerrainValueType::Elevation,
                TerrainInput::Node { id } => plan.output_types[&id],
            };
            if output != TerrainValueType::Color {
                error(
                    &mut errors,
                    TerrainErrorCode::WrongInputType,
                    "pipeline.output",
                    "terrain document output must explicitly convert to Color",
                );
            }
            if errors.is_empty() {
                return Ok(plan);
            }
        }
        Err(errors)
    }
}

impl TerrainPreset {
    pub fn validate(&self) -> Result<ValidatedTerrainPipeline, Vec<TerrainDiagnostic>> {
        let mut errors = self.pipeline.validate().err().unwrap_or_default();
        if self.pipeline.nodes.iter().any(|n| {
            matches!(
                n.operation,
                TerrainOperation::RetouchShadeV1 { .. } | TerrainOperation::PaintedMaskV1 { .. }
            )
        }) {
            error(
                &mut errors,
                TerrainErrorCode::UnsafeReference,
                "preset.pipeline",
                "source-bound retouch artwork cannot be copied into a reusable preset; retain or remove it explicitly in the document",
            );
        }
        if self.version != PRESET_VERSION {
            error(
                &mut errors,
                TerrainErrorCode::UnsupportedVersion,
                "preset.version",
                "unsupported terrain preset version",
            );
        }
        if !text(&self.id) || self.revision == 0 || !positive(self.map_scale_denominator) {
            error(
                &mut errors,
                TerrainErrorCode::InvalidParameter,
                "preset",
                "preset needs an ID, nonzero revision and positive finite map scale",
            );
        }
        if errors.is_empty() {
            self.pipeline.validate()
        } else {
            Err(errors)
        }
    }
}
impl TerrainTile {
    pub fn validate(&self) -> Result<(), TerrainDiagnostic> {
        let count = self.window.checked_cells();
        let (length, samples_valid) = match &self.values {
            TerrainValues::Elevation(v) => (
                v.len(),
                v.iter()
                    .enumerate()
                    .all(|(i, v)| !self.valid.get(i).copied().unwrap_or(false) || v.is_finite()),
            ),
            TerrainValues::ScalarShade(v) | TerrainValues::Mask(v) => (
                v.len(),
                v.iter().enumerate().all(|(i, v)| {
                    !self.valid.get(i).copied().unwrap_or(false)
                        || (v.is_finite() && (0.0..=1.0).contains(v))
                }),
            ),
            TerrainValues::SlopeDegrees(v) => (
                v.len(),
                v.iter().enumerate().all(|(i, v)| {
                    !self.valid.get(i).copied().unwrap_or(false)
                        || (v.is_finite() && (0.0..=90.0).contains(v))
                }),
            ),
            TerrainValues::AspectDegrees(v) => (
                v.len(),
                v.iter().enumerate().all(|(i, v)| {
                    !self.valid.get(i).copied().unwrap_or(false)
                        || (v.is_finite() && (0.0..360.0).contains(v))
                }),
            ),
            TerrainValues::Color(v) => (
                v.len(),
                v.iter().enumerate().all(|(i, c)| {
                    !self.valid.get(i).copied().unwrap_or(false)
                        || (c.iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v))
                            && c[..3].iter().all(|v| *v <= c[3]))
                }),
            ),
        };
        if count != Some(length)
            || self.valid.len() != length
            || self.filled.len() != length
            || !samples_valid
            || self
                .filled
                .iter()
                .zip(&self.valid)
                .any(|(filled, valid)| *filled && !valid)
        {
            return Err(TerrainDiagnostic {
                code: TerrainErrorCode::InvalidGrid,
                path: "tile".into(),
                message: concat!(
                    "tile lengths must match a bounded window; valid samples must be finite and typed, ",
                    "colors linear premultiplied, and filled samples valid",
                ).into(),
            });
        }
        Ok(())
    }
}

impl TerrainDocument {
    /// Canonical UTF-8 input to the downstream SHA-256 cache key. Includes source
    /// order/revision/band decoding, all grid/settings/algorithm versions, tile
    /// address, quality and numeric producer revision. Excludes display CRS,
    /// viewport zoom/DPI and credentials. Cache bytes are never durable inputs.
    pub fn cache_key_material(
        &self,
        window: GridWindow,
        quality: TerrainQuality,
        producer_revision: &str,
    ) -> Result<String, Vec<TerrainDiagnostic>> {
        self.validate_storage()?;
        if window.checked_cells().is_none() || !text(producer_revision) {
            return Err(vec![TerrainDiagnostic {
                code: TerrainErrorCode::InvalidParameter,
                path: "cache".into(),
                message:
                    "cache key needs a bounded tile and a nonempty numeric implementation revision"
                        .into(),
            }]);
        }
        #[derive(Serialize)]
        struct Key<'a> {
            cache_version: u32,
            terrain: &'a TerrainDocument,
            window: GridWindow,
            quality: TerrainQuality,
            producer_revision: &'a str,
        }
        serde_json::to_string(&Key {
            cache_version: 1,
            terrain: self,
            window,
            quality,
            producer_revision,
        })
        .map_err(|e| {
            vec![TerrainDiagnostic {
                code: TerrainErrorCode::InvalidParameter,
                path: "cache".into(),
                message: e.to_string(),
            }]
        })
    }
}

impl TerrainHorizonSamplingV1 {
    /// Bounded radial count; the final distance is exactly radius_m. No radius
    /// shortening or quality substitution is permitted by resource pressure.
    pub fn sample_count(self, radius_m: f64) -> Result<u16, TerrainDiagnostic> {
        let failure = || {
            TerrainDiagnostic {
            code: TerrainErrorCode::InvalidParameter,
            path: "horizon_sampling".into(),
            message: "sky-view sampling requires radius in (0,10000] m, 8–64 directions divisible by four, and positive spacing with at most 512 radial samples".into(),
        }
        };
        if !positive(radius_m)
            || radius_m > 10_000.0
            || !(8..=64).contains(&self.directions)
            || !self.directions.is_multiple_of(4)
            || !positive(self.sample_spacing_m)
        {
            return Err(failure());
        }
        let n = if self.sample_spacing_m >= radius_m {
            1.0
        } else {
            (radius_m / self.sample_spacing_m).ceil()
        };
        if !n.is_finite() || !(1.0..=513.0).contains(&n) {
            return Err(failure());
        }
        let mut count = n as u16;
        // Division may round just above an integer although the preceding
        // product already reaches radius. Do not duplicate the final endpoint.
        while count > 1 && f64::from(count - 1) * self.sample_spacing_m >= radius_m {
            count -= 1;
        }
        if count > 512 {
            return Err(failure());
        }
        Ok(count)
    }
    /// The endpoint is the stored radius exactly, including decimal schedules
    /// where count*spacing rounds one ULP below it.
    pub fn distance_m(self, index: u16, radius_m: f64) -> Result<f64, TerrainDiagnostic> {
        let count = self.sample_count(radius_m)?;
        if index == 0 || index > count {
            return Err(TerrainDiagnostic {
                code: TerrainErrorCode::InvalidParameter,
                path: "horizon_sampling.index".into(),
                message: "radial index is outside the stored schedule".into(),
            });
        }
        Ok(if index == count {
            radius_m
        } else {
            (f64::from(index) * self.sample_spacing_m).min(radius_m)
        })
    }
    pub fn validate_nested(
        self,
        final_sampling: Self,
        radius_m: f64,
    ) -> Result<(), TerrainDiagnostic> {
        let preview_count = self.sample_count(radius_m)?;
        let final_count = final_sampling.sample_count(radius_m)?;
        let failure = || {
            TerrainDiagnostic {
            code: TerrainErrorCode::InvalidParameter,
            path: "horizon_sampling".into(),
            message: "Final directions must be a multiple of Preview directions and its exact radial distances must contain every Preview distance".into(),
        }
        };
        if !final_sampling.directions.is_multiple_of(self.directions)
            || self.sample_spacing_m < final_sampling.sample_spacing_m
        {
            return Err(failure());
        }
        let mut j = 1;
        for i in 1..=preview_count {
            let p = self.distance_m(i, radius_m)?;
            while j <= final_count && final_sampling.distance_m(j, radius_m)? < p {
                j += 1;
            }
            if j > final_count || final_sampling.distance_m(j, radius_m)? != p {
                return Err(failure());
            }
        }
        Ok(())
    }
}
