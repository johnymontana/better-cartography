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
fn node_id(value: &str) -> Result<core::TerrainNodeId, EngineError> {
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
    TintV1 {
        elevation: TerrainInputSpec,
        stops: Vec<TerrainTintStopSpec>,
        stepped: bool,
        reference_m: f64,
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
        carto_session::terrain::builtin_generalization_presets()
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
