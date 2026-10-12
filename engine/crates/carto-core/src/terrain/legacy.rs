use super::*;
use crate::RasterSource;
use serde::{Deserialize, Serialize};

/// Relief pipeline for a terrain layer, executed top to bottom. Parameters
/// only; execution lives in `carto-terrain`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LegacyTerrainPipeline {
    pub nodes: Vec<LegacyTerrainNode>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum LegacyTerrainNode {
    /// Detail removal before shading (Gaussian radius in DEM cells).
    Generalize { radius_px: f64 },
    /// Classic Lambertian hillshade from one light direction.
    Hillshade {
        azimuth_deg: f64,
        altitude_deg: f64,
        z_factor: f64,
    },
    /// Historical implementation used an equal blend of four lights, not Mark.
    Multidirectional { altitude_deg: f64, z_factor: f64 },
    /// Imhof-style aerial perspective: contrast fades toward low elevations.
    AerialPerspective { strength: f64 },
    /// Tone curve as control points (input, output) in 0..1.
    Curve { points: Vec<[f64; 2]> },
}

impl LegacyTerrainPipeline {
    /// A sensible default: light generalization, then a north-west hillshade.
    pub fn classic() -> Self {
        LegacyTerrainPipeline {
            nodes: vec![
                LegacyTerrainNode::Generalize { radius_px: 1.0 },
                LegacyTerrainNode::Hillshade {
                    azimuth_deg: 315.0,
                    altitude_deg: 45.0,
                    z_factor: 1.0,
                },
            ],
        }
    }
}

impl LegacyTerrainPipeline {
    pub(crate) fn finite(&self) -> bool {
        self.nodes.len() <= 4096
            && self.nodes.iter().all(|node| match node {
                LegacyTerrainNode::Generalize { radius_px } => radius_px.is_finite(),
                LegacyTerrainNode::Hillshade {
                    azimuth_deg,
                    altitude_deg,
                    z_factor,
                } => [azimuth_deg, altitude_deg, z_factor]
                    .iter()
                    .all(|x| x.is_finite()),
                LegacyTerrainNode::Multidirectional {
                    altitude_deg,
                    z_factor,
                } => altitude_deg.is_finite() && z_factor.is_finite(),
                LegacyTerrainNode::AerialPerspective { strength } => strength.is_finite(),
                LegacyTerrainNode::Curve { points } => {
                    points.len() <= 4096 && points.iter().flatten().all(|v| v.is_finite())
                }
            })
    }
}
impl TerrainDocument {
    /// Pure, deterministic migration. Does not read a path or infer CRS/units.
    /// IDs are local to a terrain document; the fixed namespace and position
    /// make repeated native/CLI reads of the same v1 layer identical.
    pub fn from_legacy(source: RasterSource, legacy: LegacyTerrainPipeline) -> Self {
        let id = |index: u128| {
            TerrainNodeId(uuid::Uuid::from_u128(
                0xace08000000040008000000000000000 + index,
            ))
        };
        let elevation = TerrainInput::OriginalElevation;
        let known = match legacy.nodes.as_slice() {
            [
                LegacyTerrainNode::Hillshade {
                    azimuth_deg,
                    altitude_deg,
                    z_factor,
                },
            ] if azimuth_deg.is_finite()
                && *altitude_deg > 0.0
                && *altitude_deg <= 90.0
                && z_factor.is_finite()
                && *z_factor > 0.0 =>
            {
                Some(TerrainOperation::Classic {
                    elevation,
                    algorithm: ClassicAlgorithm::LegacyHornLambertV0,
                    azimuth_deg: *azimuth_deg,
                    altitude_deg: *altitude_deg,
                    z_factor: *z_factor,
                })
            }
            [
                LegacyTerrainNode::Multidirectional {
                    altitude_deg,
                    z_factor,
                },
            ] if *altitude_deg > 0.0
                && *altitude_deg <= 90.0
                && z_factor.is_finite()
                && *z_factor > 0.0 =>
            {
                Some(TerrainOperation::Multidirectional {
                    elevation,
                    algorithm: MultidirectionalAlgorithm::LegacyEqualFourV0,
                    altitude_deg: *altitude_deg,
                    z_factor: *z_factor,
                })
            }
            _ => None,
        };
        let mut nodes = vec![TerrainNode {
            id: id(1),
            enabled: true,
            bypass: None,
            operation: known.unwrap_or_else(|| TerrainOperation::LegacyUnresolvedPipeline {
                pipeline: legacy.clone(),
            }),
        }];
        if nodes[0].operation.output_type() == TerrainValueType::ScalarShade {
            nodes.push(TerrainNode {
                id: id(2),
                enabled: true,
                bypass: None,
                operation: TerrainOperation::ShadeToColorV1 {
                    shade: TerrainInput::Node { id: id(1) },
                },
            });
        }
        let output = TerrainInput::Node {
            id: nodes.last().expect("migration creates a node").id,
        };
        Self {
            version: TERRAIN_VERSION,
            sources: vec![TerrainSource {
                id: TerrainSourceId(uuid::Uuid::from_u128(0xace08000000040009000000000000001)),
                location: TerrainLocation::LegacyRaster { source },
                revision: None,
                horizontal_crs: None,
                geo_transform: None,
                size: None,
                band: TerrainBand {
                    band: 1,
                    sample_type: None,
                    scale: 1.0,
                    offset: 0.0,
                    nodata: TerrainNodata::None,
                    vertical_unit: VerticalUnit::Unknown,
                    vertical_reference: VerticalReference::Unknown,
                },
                provenance: TerrainProvenance::default(),
                preparation: None,
            }],
            processing: None,
            preprocessing: None,
            map_scale_denominator: None,
            pipeline: TerrainPipeline {
                version: PIPELINE_VERSION,
                nodes,
                output,
            },
            managed_files: vec![],
            source_managed_files: vec![],
            retouch: vec![],
            legacy_notes: vec![
                concat!(
                    "Legacy terrain has no recorded source CRS, resolution, elevation units or ",
                    "cartographic scale. Prepare sources and explicitly resolve processing before ",
                    "computation; no assumptions were inferred."
                )
                .into(),
            ],
            legacy: Some(legacy),
        }
    }
    /// The sole incomplete storage state is the exact deterministic migration.
    /// Editing its metadata/pipeline must atomically publish a resolved document.
    pub(crate) fn is_unresolved_legacy(&self) -> bool {
        let Some(legacy) = &self.legacy else {
            return false;
        };
        let [source] = self.sources.as_slice() else {
            return false;
        };
        let TerrainLocation::LegacyRaster { source: raster } = &source.location else {
            return false;
        };
        *self == Self::from_legacy(raster.clone(), legacy.clone())
    }
}
