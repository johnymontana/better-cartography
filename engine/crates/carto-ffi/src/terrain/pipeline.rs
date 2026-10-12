//! Exhaustive typed pipeline conversion; validation remains in the session.
use super::{core, failed};
use crate::{Engine, EngineError};

#[derive(Debug, Clone, uniffi::Enum)]
pub enum TerrainInputSpec {
    OriginalElevation,
    Node { id: String },
}
impl TryFrom<TerrainInputSpec> for core::TerrainInput {
    type Error = EngineError;
    fn try_from(value: TerrainInputSpec) -> Result<Self, Self::Error> {
        Ok(match value {
            TerrainInputSpec::OriginalElevation => Self::OriginalElevation,
            TerrainInputSpec::Node { id } => Self::Node { id: node_id(&id)? },
        })
    }
}
impl From<core::TerrainInput> for TerrainInputSpec {
    fn from(value: core::TerrainInput) -> Self {
        match value {
            core::TerrainInput::OriginalElevation => Self::OriginalElevation,
            core::TerrainInput::Node { id } => Self::Node {
                id: id.0.to_string(),
            },
        }
    }
}
pub(super) fn node_id(value: &str) -> Result<core::TerrainNodeId, EngineError> {
    value
        .parse::<uuid::Uuid>()
        .map(core::TerrainNodeId)
        .map_err(failed)
}

macro_rules! enum_adapter {
    ($name:ident, $core:ident, $($variant:ident),+ $(,)?) => {
        #[derive(Debug, Clone, Copy, uniffi::Enum)]
        pub enum $name { $($variant),+ }
        impl From<$name> for core::$core { fn from(v:$name)->Self { match v {$($name::$variant=>Self::$variant),+} } }
        impl From<core::$core> for $name { fn from(v:core::$core)->Self { match v {$(core::$core::$variant=>Self::$variant),+} } }
    }
}
enum_adapter!(
    TerrainClassicSpec,
    ClassicAlgorithm,
    HornLambertV1,
    LegacyHornLambertV0
);
enum_adapter!(
    TerrainMultidirectionalSpec,
    MultidirectionalAlgorithm,
    MarkV1,
    LegacyEqualFourV0
);
enum_adapter!(
    TerrainBlendSpec,
    TerrainBlend,
    Normal,
    Multiply,
    Screen,
    Overlay
);

enum_adapter!(
    TerrainMaskCombineSpec,
    TerrainMaskCombine,
    Union,
    Intersection,
    Subtract
);

enum_adapter!(TerrainFlatAspectSpec, TerrainFlatAspect, Exclude, Include);
#[derive(Debug, Clone, uniffi::Enum)]
pub enum TerrainAspectRangeSpec {
    FullCircle,
    Sector { start_deg: f64, end_deg: f64 },
}
impl From<TerrainAspectRangeSpec> for core::TerrainAspectRange {
    fn from(v: TerrainAspectRangeSpec) -> Self {
        match v {
            TerrainAspectRangeSpec::FullCircle => Self::FullCircle,
            TerrainAspectRangeSpec::Sector { start_deg, end_deg } => {
                Self::Sector { start_deg, end_deg }
            }
        }
    }
}
impl From<core::TerrainAspectRange> for TerrainAspectRangeSpec {
    fn from(v: core::TerrainAspectRange) -> Self {
        match v {
            core::TerrainAspectRange::FullCircle => Self::FullCircle,
            core::TerrainAspectRange::Sector { start_deg, end_deg } => {
                Self::Sector { start_deg, end_deg }
            }
        }
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct TerrainPairSpec {
    pub first: f64,
    pub second: f64,
}
impl From<[f64; 2]> for TerrainPairSpec {
    fn from(v: [f64; 2]) -> Self {
        Self {
            first: v[0],
            second: v[1],
        }
    }
}
impl From<TerrainPairSpec> for [f64; 2] {
    fn from(v: TerrainPairSpec) -> Self {
        [v.first, v.second]
    }
}
#[derive(Debug, Clone, uniffi::Record)]
pub struct TerrainWeightedShadeSpec {
    pub input: TerrainInputSpec,
    pub weight: f64,
}
#[derive(Debug, Clone, uniffi::Record)]
pub struct TerrainTintStopSpec {
    pub elevation_m: f64,
    pub red: f64,
    pub green: f64,
    pub blue: f64,
    pub alpha: f64,
}

#[derive(Debug, Clone, Copy, uniffi::Record)]
pub struct TerrainHorizonSamplingSpec {
    pub directions: u16,
    pub sample_spacing_m: f64,
}
impl From<TerrainHorizonSamplingSpec> for core::TerrainHorizonSamplingV1 {
    fn from(v: TerrainHorizonSamplingSpec) -> Self {
        Self {
            directions: v.directions,
            sample_spacing_m: v.sample_spacing_m,
        }
    }
}
impl From<core::TerrainHorizonSamplingV1> for TerrainHorizonSamplingSpec {
    fn from(v: core::TerrainHorizonSamplingV1) -> Self {
        Self {
            directions: v.directions,
            sample_spacing_m: v.sample_spacing_m,
        }
    }
}

#[derive(Debug, Clone, uniffi::Enum)]
pub enum TerrainOperationSpec {
    BilateralV1 {
        elevation: TerrainInputSpec,
        spatial_sigma_m: f64,
        range_sigma_m: f64,
        truncate_sigma: f64,
    },
    PeronaMalikV1 {
        elevation: TerrainInputSpec,
        diffusion_sigma_m: f64,
        gradient_threshold: f64,
    },
    ScaleBlendShadeV1 {
        fine: TerrainInputSpec,
        coarse: TerrainInputSpec,
        scale_anchors: TerrainPairSpec,
    },
    GaussianV1 {
        elevation: TerrainInputSpec,
        sigma_m: f64,
        truncate_sigma: f64,
    },
    Classic {
        elevation: TerrainInputSpec,
        algorithm: TerrainClassicSpec,
        azimuth_deg: f64,
        altitude_deg: f64,
        z_factor: f64,
    },
    Multidirectional {
        elevation: TerrainInputSpec,
        algorithm: TerrainMultidirectionalSpec,
        altitude_deg: f64,
        z_factor: f64,
    },
    SlopeDegreesV1 {
        elevation: TerrainInputSpec,
    },
    AspectDegreesV1 {
        elevation: TerrainInputSpec,
    },
    LocalCurvatureLightV1 {
        elevation: TerrainInputSpec,
        radius_m: f64,
        curvature_scale_per_m: f64,
        azimuth_deg: f64,
        altitude_deg: f64,
        z_factor: f64,
        max_turn_deg: f64,
        strength: f64,
    },
    HorizonSkyViewV1 {
        elevation: TerrainInputSpec,
        radius_m: f64,
        preview: TerrainHorizonSamplingSpec,
        final_sampling: TerrainHorizonSamplingSpec,
    },
    CombineShadeV1 {
        inputs: Vec<TerrainWeightedShadeSpec>,
    },
    AerialPerspectiveV1 {
        shade: TerrainInputSpec,
        elevation: TerrainInputSpec,
        range_m: TerrainPairSpec,
        strength: f64,
        brightness: f64,
    },
    CurveV1 {
        shade: TerrainInputSpec,
        points: Vec<TerrainPairSpec>,
    },
    LevelsV1 {
        shade: TerrainInputSpec,
        input_range: TerrainPairSpec,
        gamma: f64,
        output_range: TerrainPairSpec,
    },
    ClampShadeV1 {
        shade: TerrainInputSpec,
        range: TerrainPairSpec,
    },
    BlurShadeV1 {
        shade: TerrainInputSpec,
        sigma_m: f64,
        truncate_sigma: f64,
    },
    UnsharpShadeV1 {
        shade: TerrainInputSpec,
        sigma_m: f64,
        truncate_sigma: f64,
        amount: f64,
    },
    ElevationMaskV1 {
        elevation: TerrainInputSpec,
        range_m: TerrainPairSpec,
    },
    SlopeMaskV1 {
        slope: TerrainInputSpec,
        range_deg: TerrainPairSpec,
    },
    AspectMaskV1 {
        slope: TerrainInputSpec,
        aspect: TerrainInputSpec,
        range: TerrainAspectRangeSpec,
        flat: TerrainFlatAspectSpec,
    },
    VectorMaskV1 {
        layer: String,
        filter: Option<String>,
    },
    InvertMaskV1 {
        mask: TerrainInputSpec,
    },
    CombineMaskV1 {
        left: TerrainInputSpec,
        right: TerrainInputSpec,
        mode: TerrainMaskCombineSpec,
    },
    FeatherMaskV1 {
        mask: TerrainInputSpec,
        sigma_m: f64,
    },
    RetouchShadeV1 {
        shade: TerrainInputSpec,
        edits: String,
    },
    PaintedMaskV1 {
        edits: String,
    },
    FlattenShadeV1 {
        shade: TerrainInputSpec,
        mask: TerrainInputSpec,
    },
    TintV1 {
        elevation: TerrainInputSpec,
        stops: Vec<TerrainTintStopSpec>,
        stepped: bool,
        reference_m: f64,
    },
    ModulateColorV1 {
        color: TerrainInputSpec,
        shade: TerrainInputSpec,
        strength: f64,
    },
    ShadeToColorV1 {
        shade: TerrainInputSpec,
    },
    BlendV1 {
        bottom: TerrainInputSpec,
        top: TerrainInputSpec,
        mask: Option<TerrainInputSpec>,
        mode: TerrainBlendSpec,
        opacity: f64,
    },
}
impl TryFrom<TerrainOperationSpec> for core::TerrainOperation {
    type Error = EngineError;
    fn try_from(value: TerrainOperationSpec) -> Result<Self, Self::Error> {
        Ok(match value {
            TerrainOperationSpec::BilateralV1 {
                elevation,
                spatial_sigma_m,
                range_sigma_m,
                truncate_sigma,
            } => Self::BilateralV1 {
                elevation: elevation.try_into()?,
                spatial_sigma_m,
                range_sigma_m,
                truncate_sigma,
            },
            TerrainOperationSpec::PeronaMalikV1 {
                elevation,
                diffusion_sigma_m,
                gradient_threshold,
            } => Self::PeronaMalikV1 {
                elevation: elevation.try_into()?,
                diffusion_sigma_m,
                gradient_threshold,
            },
            TerrainOperationSpec::ScaleBlendShadeV1 {
                fine,
                coarse,
                scale_anchors,
            } => Self::ScaleBlendShadeV1 {
                fine: fine.try_into()?,
                coarse: coarse.try_into()?,
                scale_anchors: scale_anchors.into(),
            },
            TerrainOperationSpec::GaussianV1 {
                elevation,
                sigma_m,
                truncate_sigma,
            } => Self::GaussianV1 {
                elevation: elevation.try_into()?,
                sigma_m,
                truncate_sigma,
            },
            TerrainOperationSpec::Classic {
                elevation,
                algorithm,
                azimuth_deg,
                altitude_deg,
                z_factor,
            } => Self::Classic {
                elevation: elevation.try_into()?,
                algorithm: algorithm.into(),
                azimuth_deg,
                altitude_deg,
                z_factor,
            },
            TerrainOperationSpec::Multidirectional {
                elevation,
                algorithm,
                altitude_deg,
                z_factor,
            } => Self::Multidirectional {
                elevation: elevation.try_into()?,
                algorithm: algorithm.into(),
                altitude_deg,
                z_factor,
            },
            TerrainOperationSpec::SlopeDegreesV1 { elevation } => Self::SlopeDegreesV1 {
                elevation: elevation.try_into()?,
            },
            TerrainOperationSpec::AspectDegreesV1 { elevation } => Self::AspectDegreesV1 {
                elevation: elevation.try_into()?,
            },
            TerrainOperationSpec::LocalCurvatureLightV1 {
                elevation,
                radius_m,
                curvature_scale_per_m,
                azimuth_deg,
                altitude_deg,
                z_factor,
                max_turn_deg,
                strength,
            } => Self::LocalCurvatureLightV1 {
                elevation: elevation.try_into()?,
                radius_m,
                curvature_scale_per_m,
                azimuth_deg,
                altitude_deg,
                z_factor,
                max_turn_deg,
                strength,
            },
            TerrainOperationSpec::HorizonSkyViewV1 {
                elevation,
                radius_m,
                preview,
                final_sampling,
            } => Self::HorizonSkyViewV1 {
                elevation: elevation.try_into()?,
                radius_m,
                preview: preview.into(),
                final_sampling: final_sampling.into(),
            },
            TerrainOperationSpec::CombineShadeV1 { inputs } => Self::CombineShadeV1 {
                inputs: inputs
                    .into_iter()
                    .map(|v| {
                        Ok(core::WeightedShade {
                            input: v.input.try_into()?,
                            weight: v.weight,
                        })
                    })
                    .collect::<Result<_, EngineError>>()?,
            },
            TerrainOperationSpec::AerialPerspectiveV1 {
                shade,
                elevation,
                range_m,
                strength,
                brightness,
            } => Self::AerialPerspectiveV1 {
                shade: shade.try_into()?,
                elevation: elevation.try_into()?,
                range_m: range_m.into(),
                strength,
                brightness,
            },
            TerrainOperationSpec::CurveV1 { shade, points } => Self::CurveV1 {
                shade: shade.try_into()?,
                points: points.into_iter().map(Into::into).collect(),
            },
            TerrainOperationSpec::LevelsV1 {
                shade,
                input_range,
                gamma,
                output_range,
            } => Self::LevelsV1 {
                shade: shade.try_into()?,
                input_range: input_range.into(),
                gamma,
                output_range: output_range.into(),
            },
            TerrainOperationSpec::ClampShadeV1 { shade, range } => Self::ClampShadeV1 {
                shade: shade.try_into()?,
                range: range.into(),
            },
            TerrainOperationSpec::BlurShadeV1 {
                shade,
                sigma_m,
                truncate_sigma,
            } => Self::BlurShadeV1 {
                shade: shade.try_into()?,
                sigma_m,
                truncate_sigma,
            },
            TerrainOperationSpec::UnsharpShadeV1 {
                shade,
                sigma_m,
                truncate_sigma,
                amount,
            } => Self::UnsharpShadeV1 {
                shade: shade.try_into()?,
                sigma_m,
                truncate_sigma,
                amount,
            },
            TerrainOperationSpec::ElevationMaskV1 { elevation, range_m } => Self::ElevationMaskV1 {
                elevation: elevation.try_into()?,
                range_m: range_m.into(),
            },
            TerrainOperationSpec::SlopeMaskV1 { slope, range_deg } => Self::SlopeMaskV1 {
                slope: slope.try_into()?,
                range_deg: range_deg.into(),
            },
            TerrainOperationSpec::AspectMaskV1 {
                slope,
                aspect,
                range,
                flat,
            } => Self::AspectMaskV1 {
                slope: slope.try_into()?,
                aspect: aspect.try_into()?,
                range: range.into(),
                flat: flat.into(),
            },
            TerrainOperationSpec::VectorMaskV1 { layer, filter } => Self::VectorMaskV1 {
                layer: core::MaskLayerId(layer.parse().map_err(failed)?),
                filter,
            },
            TerrainOperationSpec::InvertMaskV1 { mask } => Self::InvertMaskV1 {
                mask: mask.try_into()?,
            },
            TerrainOperationSpec::CombineMaskV1 { left, right, mode } => Self::CombineMaskV1 {
                left: left.try_into()?,
                right: right.try_into()?,
                mode: mode.into(),
            },
            TerrainOperationSpec::FeatherMaskV1 { mask, sigma_m } => Self::FeatherMaskV1 {
                mask: mask.try_into()?,
                sigma_m,
            },
            TerrainOperationSpec::RetouchShadeV1 { shade, edits } => Self::RetouchShadeV1 {
                shade: shade.try_into()?,
                edits: core::TerrainRetouchId(edits.parse().map_err(failed)?),
            },
            TerrainOperationSpec::PaintedMaskV1 { edits } => Self::PaintedMaskV1 {
                edits: core::TerrainRetouchId(edits.parse().map_err(failed)?),
            },
            TerrainOperationSpec::FlattenShadeV1 { shade, mask } => Self::FlattenShadeV1 {
                shade: shade.try_into()?,
                mask: mask.try_into()?,
            },
            TerrainOperationSpec::TintV1 {
                elevation,
                stops,
                stepped,
                reference_m,
            } => Self::TintV1 {
                elevation: elevation.try_into()?,
                stops: stops
                    .into_iter()
                    .map(|v| core::TerrainTintStop {
                        elevation_m: v.elevation_m,
                        srgb: [v.red, v.green, v.blue, v.alpha],
                    })
                    .collect(),
                stepped,
                reference_m,
            },
            TerrainOperationSpec::ModulateColorV1 {
                color,
                shade,
                strength,
            } => Self::ModulateColorV1 {
                color: color.try_into()?,
                shade: shade.try_into()?,
                strength,
            },
            TerrainOperationSpec::ShadeToColorV1 { shade } => Self::ShadeToColorV1 {
                shade: shade.try_into()?,
            },
            TerrainOperationSpec::BlendV1 {
                bottom,
                top,
                mask,
                mode,
                opacity,
            } => Self::BlendV1 {
                bottom: bottom.try_into()?,
                top: top.try_into()?,
                mask: mask.map(TryInto::try_into).transpose()?,
                mode: mode.into(),
                opacity,
            },
        })
    }
}
impl TryFrom<core::TerrainOperation> for TerrainOperationSpec {
    type Error = EngineError;
    fn try_from(value: core::TerrainOperation) -> Result<Self, Self::Error> {
        Ok(match value {
            core::TerrainOperation::BilateralV1 {
                elevation,
                spatial_sigma_m,
                range_sigma_m,
                truncate_sigma,
            } => Self::BilateralV1 {
                elevation: elevation.into(),
                spatial_sigma_m,
                range_sigma_m,
                truncate_sigma,
            },
            core::TerrainOperation::PeronaMalikV1 {
                elevation,
                diffusion_sigma_m,
                gradient_threshold,
            } => Self::PeronaMalikV1 {
                elevation: elevation.into(),
                diffusion_sigma_m,
                gradient_threshold,
            },
            core::TerrainOperation::ScaleBlendShadeV1 {
                fine,
                coarse,
                scale_anchors,
            } => Self::ScaleBlendShadeV1 {
                fine: fine.into(),
                coarse: coarse.into(),
                scale_anchors: scale_anchors.into(),
            },
            core::TerrainOperation::GaussianV1 {
                elevation,
                sigma_m,
                truncate_sigma,
            } => Self::GaussianV1 {
                elevation: elevation.into(),
                sigma_m,
                truncate_sigma,
            },
            core::TerrainOperation::Classic {
                elevation,
                algorithm,
                azimuth_deg,
                altitude_deg,
                z_factor,
            } => Self::Classic {
                elevation: elevation.into(),
                algorithm: algorithm.into(),
                azimuth_deg,
                altitude_deg,
                z_factor,
            },
            core::TerrainOperation::Multidirectional {
                elevation,
                algorithm,
                altitude_deg,
                z_factor,
            } => Self::Multidirectional {
                elevation: elevation.into(),
                algorithm: algorithm.into(),
                altitude_deg,
                z_factor,
            },
            core::TerrainOperation::SlopeDegreesV1 { elevation } => Self::SlopeDegreesV1 {
                elevation: elevation.into(),
            },
            core::TerrainOperation::AspectDegreesV1 { elevation } => Self::AspectDegreesV1 {
                elevation: elevation.into(),
            },
            core::TerrainOperation::LocalCurvatureLightV1 {
                elevation,
                radius_m,
                curvature_scale_per_m,
                azimuth_deg,
                altitude_deg,
                z_factor,
                max_turn_deg,
                strength,
            } => Self::LocalCurvatureLightV1 {
                elevation: elevation.into(),
                radius_m,
                curvature_scale_per_m,
                azimuth_deg,
                altitude_deg,
                z_factor,
                max_turn_deg,
                strength,
            },
            core::TerrainOperation::HorizonSkyViewV1 {
                elevation,
                radius_m,
                preview,
                final_sampling,
            } => Self::HorizonSkyViewV1 {
                elevation: elevation.into(),
                radius_m,
                preview: preview.into(),
                final_sampling: final_sampling.into(),
            },
            core::TerrainOperation::CombineShadeV1 { inputs } => Self::CombineShadeV1 {
                inputs: inputs
                    .into_iter()
                    .map(|v| TerrainWeightedShadeSpec {
                        input: v.input.into(),
                        weight: v.weight,
                    })
                    .collect(),
            },
            core::TerrainOperation::AerialPerspectiveV1 {
                shade,
                elevation,
                range_m,
                strength,
                brightness,
            } => Self::AerialPerspectiveV1 {
                shade: shade.into(),
                elevation: elevation.into(),
                range_m: range_m.into(),
                strength,
                brightness,
            },
            core::TerrainOperation::CurveV1 { shade, points } => Self::CurveV1 {
                shade: shade.into(),
                points: points.into_iter().map(Into::into).collect(),
            },
            core::TerrainOperation::LevelsV1 {
                shade,
                input_range,
                gamma,
                output_range,
            } => Self::LevelsV1 {
                shade: shade.into(),
                input_range: input_range.into(),
                gamma,
                output_range: output_range.into(),
            },
            core::TerrainOperation::ClampShadeV1 { shade, range } => Self::ClampShadeV1 {
                shade: shade.into(),
                range: range.into(),
            },
            core::TerrainOperation::BlurShadeV1 {
                shade,
                sigma_m,
                truncate_sigma,
            } => Self::BlurShadeV1 {
                shade: shade.into(),
                sigma_m,
                truncate_sigma,
            },
            core::TerrainOperation::UnsharpShadeV1 {
                shade,
                sigma_m,
                truncate_sigma,
                amount,
            } => Self::UnsharpShadeV1 {
                shade: shade.into(),
                sigma_m,
                truncate_sigma,
                amount,
            },
            core::TerrainOperation::ElevationMaskV1 { elevation, range_m } => {
                Self::ElevationMaskV1 {
                    elevation: elevation.into(),
                    range_m: range_m.into(),
                }
            }
            core::TerrainOperation::SlopeMaskV1 { slope, range_deg } => Self::SlopeMaskV1 {
                slope: slope.into(),
                range_deg: range_deg.into(),
            },
            core::TerrainOperation::AspectMaskV1 {
                slope,
                aspect,
                range,
                flat,
            } => Self::AspectMaskV1 {
                slope: slope.into(),
                aspect: aspect.into(),
                range: range.into(),
                flat: flat.into(),
            },
            core::TerrainOperation::VectorMaskV1 { layer, filter } => Self::VectorMaskV1 {
                layer: layer.0.to_string(),
                filter,
            },
            core::TerrainOperation::InvertMaskV1 { mask } => {
                Self::InvertMaskV1 { mask: mask.into() }
            }
            core::TerrainOperation::CombineMaskV1 { left, right, mode } => Self::CombineMaskV1 {
                left: left.into(),
                right: right.into(),
                mode: mode.into(),
            },
            core::TerrainOperation::FeatherMaskV1 { mask, sigma_m } => Self::FeatherMaskV1 {
                mask: mask.into(),
                sigma_m,
            },
            core::TerrainOperation::RetouchShadeV1 { shade, edits } => Self::RetouchShadeV1 {
                shade: shade.into(),
                edits: edits.0.to_string(),
            },
            core::TerrainOperation::PaintedMaskV1 { edits } => Self::PaintedMaskV1 {
                edits: edits.0.to_string(),
            },
            core::TerrainOperation::FlattenShadeV1 { shade, mask } => Self::FlattenShadeV1 {
                shade: shade.into(),
                mask: mask.into(),
            },
            core::TerrainOperation::TintV1 {
                elevation,
                stops,
                stepped,
                reference_m,
            } => Self::TintV1 {
                elevation: elevation.into(),
                stops: stops
                    .into_iter()
                    .map(|v| TerrainTintStopSpec {
                        elevation_m: v.elevation_m,
                        red: v.srgb[0],
                        green: v.srgb[1],
                        blue: v.srgb[2],
                        alpha: v.srgb[3],
                    })
                    .collect(),
                stepped,
                reference_m,
            },
            core::TerrainOperation::ModulateColorV1 {
                color,
                shade,
                strength,
            } => Self::ModulateColorV1 {
                color: color.into(),
                shade: shade.into(),
                strength,
            },
            core::TerrainOperation::ShadeToColorV1 { shade } => Self::ShadeToColorV1 {
                shade: shade.into(),
            },
            core::TerrainOperation::BlendV1 {
                bottom,
                top,
                mask,
                mode,
                opacity,
            } => Self::BlendV1 {
                bottom: bottom.into(),
                top: top.into(),
                mask: mask.map(Into::into),
                mode: mode.into(),
                opacity,
            },
            core::TerrainOperation::LegacyUnresolved { .. }
            | core::TerrainOperation::LegacyUnresolvedPipeline { .. } => {
                return Err(failed(
                    "Legacy terrain parameters are preserved but must be resolved before typed pipeline editing",
                ));
            }
        })
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct TerrainNodeSpec {
    pub id: String,
    pub enabled: bool,
    pub bypass: Option<TerrainInputSpec>,
    pub operation: TerrainOperationSpec,
}
impl TryFrom<TerrainNodeSpec> for core::TerrainNode {
    type Error = EngineError;
    fn try_from(v: TerrainNodeSpec) -> Result<Self, Self::Error> {
        Ok(Self {
            id: node_id(&v.id)?,
            enabled: v.enabled,
            bypass: v.bypass.map(TryInto::try_into).transpose()?,
            operation: v.operation.try_into()?,
        })
    }
}
impl TryFrom<core::TerrainNode> for TerrainNodeSpec {
    type Error = EngineError;
    fn try_from(v: core::TerrainNode) -> Result<Self, Self::Error> {
        Ok(Self {
            id: v.id.0.to_string(),
            enabled: v.enabled,
            bypass: v.bypass.map(Into::into),
            operation: v.operation.try_into()?,
        })
    }
}
#[derive(Debug, Clone, uniffi::Record)]
pub struct TerrainPipelineSpec {
    pub version: u32,
    pub nodes: Vec<TerrainNodeSpec>,
    pub output: TerrainInputSpec,
}
impl TryFrom<TerrainPipelineSpec> for core::TerrainPipeline {
    type Error = EngineError;
    fn try_from(v: TerrainPipelineSpec) -> Result<Self, Self::Error> {
        Ok(Self {
            version: v.version,
            nodes: v
                .nodes
                .into_iter()
                .map(TryInto::try_into)
                .collect::<Result<_, _>>()?,
            output: v.output.try_into()?,
        })
    }
}
impl TryFrom<core::TerrainPipeline> for TerrainPipelineSpec {
    type Error = EngineError;
    fn try_from(v: core::TerrainPipeline) -> Result<Self, Self::Error> {
        Ok(Self {
            version: v.version,
            nodes: v
                .nodes
                .into_iter()
                .map(TryInto::try_into)
                .collect::<Result<_, _>>()?,
            output: v.output.into(),
        })
    }
}
#[derive(Debug, Clone, uniffi::Record)]
pub struct TerrainPresetSpec {
    pub version: u32,
    pub name: String,
    pub revision: u32,
    pub pipeline: TerrainPipelineSpec,
    pub map_scale_denominator: f64,
}
impl TryFrom<TerrainPresetSpec> for core::TerrainPreset {
    type Error = EngineError;
    fn try_from(v: TerrainPresetSpec) -> Result<Self, Self::Error> {
        Ok(Self {
            version: v.version,
            id: v.name,
            revision: v.revision,
            pipeline: v.pipeline.try_into()?,
            map_scale_denominator: v.map_scale_denominator,
        })
    }
}

#[uniffi::export]
impl Engine {
    pub fn builtin_terrain_presets(&self) -> Result<Vec<TerrainPresetSpec>, EngineError> {
        carto_session::terrain::builtin_terrain_presets()
            .map_err(super::failed)?
            .into_iter()
            .map(|preset| {
                Ok(TerrainPresetSpec {
                    version: preset.version,
                    name: preset.id,
                    revision: preset.revision,
                    pipeline: preset.pipeline.try_into()?,
                    map_scale_denominator: preset.map_scale_denominator,
                })
            })
            .collect()
    }
    pub fn apply_builtin_terrain_preset(
        &self,
        layer_id: String,
        name: String,
    ) -> Result<bool, EngineError> {
        self.with(|session| session.apply_builtin_terrain_preset(&layer_id, &name))
    }
    pub fn terrain_pipeline(&self, layer_id: String) -> Result<TerrainPipelineSpec, EngineError> {
        self.with(|session| session.terrain_document(&layer_id))?
            .pipeline
            .try_into()
    }
    pub fn validate_terrain_pipeline(
        &self,
        pipeline: TerrainPipelineSpec,
    ) -> Result<Vec<String>, EngineError> {
        let pipeline: core::TerrainPipeline = pipeline.try_into()?;
        Ok(pipeline
            .validate()
            .err()
            .unwrap_or_default()
            .iter()
            .map(ToString::to_string)
            .collect())
    }
    pub fn set_terrain_pipeline(
        &self,
        layer_id: String,
        pipeline: TerrainPipelineSpec,
    ) -> Result<bool, EngineError> {
        let pipeline = pipeline.try_into()?;
        self.with(|session| session.set_terrain_pipeline(&layer_id, pipeline))
    }
    pub fn set_terrain_node(
        &self,
        layer_id: String,
        node: TerrainNodeSpec,
    ) -> Result<bool, EngineError> {
        let node = node.try_into()?;
        self.with(|session| session.set_terrain_node(&layer_id, node))
    }
    pub fn reorder_terrain_nodes(
        &self,
        layer_id: String,
        nodes: Vec<String>,
    ) -> Result<bool, EngineError> {
        let nodes = nodes
            .iter()
            .map(|id| node_id(id))
            .collect::<Result<Vec<_>, _>>()?;
        self.with(|session| session.reorder_terrain_nodes(&layer_id, &nodes))
    }
    pub fn set_terrain_node_enabled(
        &self,
        layer_id: String,
        node: String,
        enabled: bool,
        bypass: Option<TerrainInputSpec>,
    ) -> Result<bool, EngineError> {
        let node = node_id(&node)?;
        let bypass = bypass.map(TryInto::try_into).transpose()?;
        self.with(|session| session.set_terrain_node_enabled(&layer_id, node, enabled, bypass))
    }
    pub fn put_terrain_preset(&self, preset: TerrainPresetSpec) -> Result<bool, EngineError> {
        let preset = preset.try_into()?;
        self.with(|session| session.put_terrain_preset(preset))
    }
}

#[cfg(test)]
mod modulation_tests {
    use super::*;

    #[test]
    fn modulation_typed_ffi_preserves_both_inputs_and_strength() {
        let color = core::TerrainInput::Node {
            id: core::TerrainNodeId(uuid::Uuid::from_u128(1)),
        };
        let shade = core::TerrainInput::Node {
            id: core::TerrainNodeId(uuid::Uuid::from_u128(2)),
        };
        for strength in [0., 0.1234567890123456, 1.] {
            let expected = core::TerrainOperation::ModulateColorV1 {
                color,
                shade,
                strength,
            };
            let wire: TerrainOperationSpec = expected.clone().try_into().unwrap();
            let actual: core::TerrainOperation = wire.try_into().unwrap();
            assert_eq!(actual, expected);
        }
        assert!(
            core::TerrainOperation::try_from(TerrainOperationSpec::ModulateColorV1 {
                color: TerrainInputSpec::Node {
                    id: "not-a-node".into()
                },
                shade: shade.into(),
                strength: 0.,
            })
            .is_err()
        );
    }
}

/// Structural mask diagnostics are cheap; source acquisition remains a worker job.
#[derive(Debug, Clone, uniffi::Record)]
pub struct TerrainMaskMetadataSpec {
    pub node_id: String,
    pub algorithm: String,
    pub vector_layer_id: Option<String>,
    pub filter: Option<String>,
    pub diagnostic: Option<String>,
}
#[derive(Debug, Clone, uniffi::Record)]
pub struct TerrainMaskDependencySpec {
    pub vector_layer_id: String,
    pub filter: Option<String>,
    pub sha256: String,
    pub feature_count: u64,
    pub staged_bytes: u64,
}
#[uniffi::export]
impl Engine {
    /// Call on a worker: capture and publication use the short engine lock;
    /// selected geometry, transforms and revalidation run outside it.
    pub fn verify_terrain_masks(
        &self,
        layer_id: String,
        control: std::sync::Arc<super::TerrainOperationControl>,
    ) -> Result<Vec<TerrainMaskDependencySpec>, EngineError> {
        use carto_session::terrain_masks::TerrainMaskPublication;
        let snapshot = self.with(|s| s.snapshot_terrain_masks(&layer_id))?;
        let mut prepared = snapshot.prepare(&control.control)?;
        for _ in 0..3 {
            control.control.check_cancelled().map_err(failed)?;
            let ready = self.with(|s| {
                if s.terrain_masks_publication(&prepared)? == TerrainMaskPublication::Ready {
                    Ok(Some(prepared.dependencies()))
                } else {
                    Ok(None)
                }
            })?;
            if let Some(dependencies) = ready {
                return Ok(dependencies
                    .into_iter()
                    .map(|d| TerrainMaskDependencySpec {
                        vector_layer_id: d.layer.to_string(),
                        filter: d.filter,
                        sha256: d.sha256,
                        feature_count: d.features,
                        staged_bytes: d.staged_bytes,
                    })
                    .collect());
            }
            let recheck = self.with(|s| s.snapshot_terrain_mask_revalidation(prepared))?;
            prepared = recheck.verify(&control.control)?;
        }
        Err(failed(
            "map data kept changing during mask verification; try again",
        ))
    }
    pub fn terrain_mask_metadata(
        &self,
        layer_id: String,
    ) -> Result<Vec<TerrainMaskMetadataSpec>, EngineError> {
        self.with(|s| s.terrain_mask_metadata(&layer_id))
            .map(|items| {
                items
                    .into_iter()
                    .map(|m| TerrainMaskMetadataSpec {
                        node_id: m.node.0.to_string(),
                        algorithm: m.algorithm,
                        vector_layer_id: m.vector_layer.map(|l| l.0.to_string()),
                        filter: m.filter,
                        diagnostic: m.diagnostic,
                    })
                    .collect()
            })
    }
}

#[cfg(test)]
mod mask_tests {
    use super::*;
    #[test]
    fn typed_mask_adapter_preserves_layer_filter_edges_order_and_parameters() {
        let a = core::TerrainInput::Node {
            id: core::TerrainNodeId::new(),
        };
        let b = core::TerrainInput::Node {
            id: core::TerrainNodeId::new(),
        };
        for op in [
            core::TerrainOperation::SlopeMaskV1 {
                slope: a,
                range_deg: [0., 42.125],
            },
            core::TerrainOperation::AspectMaskV1 {
                slope: a,
                aspect: b,
                range: core::TerrainAspectRange::Sector {
                    start_deg: 315.,
                    end_deg: 45.,
                },
                flat: core::TerrainFlatAspect::Exclude,
            },
            core::TerrainOperation::VectorMaskV1 {
                layer: core::MaskLayerId::new(),
                filter: Some("kind='lake' AND area>0".into()),
            },
            core::TerrainOperation::InvertMaskV1 { mask: a },
            core::TerrainOperation::CombineMaskV1 {
                left: a,
                right: b,
                mode: core::TerrainMaskCombine::Subtract,
            },
            core::TerrainOperation::FeatherMaskV1 {
                mask: b,
                sigma_m: 12.375,
            },
            core::TerrainOperation::FlattenShadeV1 { shade: a, mask: b },
        ] {
            let bridge: TerrainOperationSpec = op.clone().try_into().unwrap();
            let returned: core::TerrainOperation = bridge.try_into().unwrap();
            assert_eq!(op, returned);
        }
        assert!(
            core::TerrainOperation::try_from(TerrainOperationSpec::VectorMaskV1 {
                layer: "not a UUID".into(),
                filter: None
            })
            .is_err()
        );
    }
}

#[cfg(test)]
mod illumination_tests {
    use super::*;
    #[test]
    fn typed_local_and_horizon_preserve_signed_turn_edges_and_both_quality_schedules() {
        let elevation = core::TerrainInput::Node {
            id: core::TerrainNodeId::new(),
        };
        for operation in [
            core::TerrainOperation::LocalCurvatureLightV1 {
                elevation,
                radius_m: 90.0,
                curvature_scale_per_m: 0.001,
                azimuth_deg: 315.0,
                altitude_deg: 45.0,
                z_factor: 1.0,
                max_turn_deg: -30.0,
                strength: 0.75,
            },
            core::TerrainOperation::HorizonSkyViewV1 {
                elevation,
                radius_m: 300.0,
                preview: core::TerrainHorizonSamplingV1 {
                    directions: 8,
                    sample_spacing_m: 60.0,
                },
                final_sampling: core::TerrainHorizonSamplingV1 {
                    directions: 32,
                    sample_spacing_m: 30.0,
                },
            },
        ] {
            let ffi: TerrainOperationSpec = operation.clone().try_into().unwrap();
            let restored: core::TerrainOperation = ffi.try_into().unwrap();
            assert_eq!(operation, restored);
        }
        let malformed = TerrainOperationSpec::HorizonSkyViewV1 {
            elevation: TerrainInputSpec::Node {
                id: "not a node".into(),
            },
            radius_m: 1.0,
            preview: TerrainHorizonSamplingSpec {
                directions: 8,
                sample_spacing_m: 1.0,
            },
            final_sampling: TerrainHorizonSamplingSpec {
                directions: 8,
                sample_spacing_m: 1.0,
            },
        };
        assert!(core::TerrainOperation::try_from(malformed).is_err());
    }
}
