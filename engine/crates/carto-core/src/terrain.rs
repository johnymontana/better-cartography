use serde::{Deserialize, Serialize};

/// Relief pipeline for a terrain layer, executed top to bottom. Parameters
/// only; execution lives in `carto-terrain`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TerrainPipeline {
    pub nodes: Vec<TerrainNode>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TerrainNode {
    /// Detail removal before shading (Gaussian radius in DEM cells).
    Generalize { radius_px: f64 },
    /// Classic Lambertian hillshade from one light direction.
    Hillshade {
        azimuth_deg: f64,
        altitude_deg: f64,
        z_factor: f64,
    },
    /// Weighted blend of several light directions (Mark 1992).
    Multidirectional { altitude_deg: f64, z_factor: f64 },
    /// Imhof-style aerial perspective: contrast fades toward low elevations.
    AerialPerspective { strength: f64 },
    /// Tone curve as control points (input, output) in 0..1.
    Curve { points: Vec<[f64; 2]> },
}

impl TerrainPipeline {
    /// A sensible default: light generalization, then a north-west hillshade.
    pub fn classic() -> Self {
        TerrainPipeline {
            nodes: vec![
                TerrainNode::Generalize { radius_px: 1.0 },
                TerrainNode::Hillshade {
                    azimuth_deg: 315.0,
                    altitude_deg: 45.0,
                    z_factor: 1.0,
                },
            ],
        }
    }
}
