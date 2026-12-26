//! Editable artwork gradients and package-backed repeat tiles (#877).
use super::{ArtError, ArtField, MAX_ART_EXTENT_PT};
use crate::{Color, assets::is_plain_name, color::ColorValue, display_list as dl};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GradientSpace {
    Object,
    Page,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GradientShape {
    Linear,
    Radial,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ArtGradientStop {
    pub offset: f64,
    pub color: ColorValue,
    /// A global sRGB swatch. The resolved colour travels with the stop.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swatch: Option<crate::color::SwatchId>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ArtGradient {
    pub shape: GradientShape,
    pub units: GradientSpace,
    /// Linear endpoints, or the centre and a point on the radius.
    pub start: [f64; 2],
    pub end: [f64; 2],
    pub stops: Vec<ArtGradientStop>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ArtPattern {
    pub asset: String,
    /// Page points per tile pixel.
    pub scale: f64,
    pub origin_pt: [f64; 2],
    pub rotation_deg: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum SurfacePaint {
    Gradient(ArtGradient),
    Pattern(ArtPattern),
}

fn invalid(message: &str) -> ArtError {
    ArtError::new(ArtField::SlotPaint, message)
}
fn finite_point(point: [f64; 2]) -> bool {
    point
        .into_iter()
        .all(|p| p.is_finite() && p.abs() <= MAX_ART_EXTENT_PT)
}

impl SurfacePaint {
    pub fn validate(&self) -> Result<(), ArtError> {
        match self {
            Self::Gradient(g) => {
                if !finite_point(g.start) || !finite_point(g.end) || g.start == g.end {
                    return Err(invalid(
                        "gradient handles need two distinct finite positions",
                    ));
                }
                if !(2..=32).contains(&g.stops.len()) {
                    return Err(invalid("choose 2 to 32 gradient stops"));
                }
                for stop in &g.stops {
                    if !stop.offset.is_finite() || !(0.0..=1.0).contains(&stop.offset) {
                        return Err(invalid("gradient stop offsets must be between 0 and 1"));
                    }
                    stop.color.validate().map_err(|e| invalid(&e.to_string()))?;
                    if !matches!(stop.color, ColorValue::Rgb { profile: None, .. }) {
                        return Err(invalid("gradient stops currently require sRGB colours"));
                    }
                }
                if g.stops.windows(2).any(|w| w[0].offset > w[1].offset) {
                    return Err(invalid("gradient stops must be in ascending order"));
                }
            }
            Self::Pattern(p) => {
                if !is_plain_name(&p.asset)
                    || !matches!(crate::assets::Asset::kind(&p.asset), "png" | "svg")
                {
                    return Err(invalid("choose a PNG or SVG asset in the package"));
                }
                if !p.scale.is_finite() || !(0.001..=1_000.).contains(&p.scale) {
                    return Err(invalid(
                        "pattern scale must be between 0.001 and 1000 points per pixel",
                    ));
                }
                if !finite_point(p.origin_pt)
                    || !p.rotation_deg.is_finite()
                    || p.rotation_deg.abs() > 360.
                {
                    return Err(invalid(
                        "pattern origin must be finite and rotation between −360 and 360 degrees",
                    ));
                }
            }
        }
        Ok(())
    }
}

impl ArtGradient {
    pub fn to_ir(&self) -> dl::Gradient {
        let start = self.start.map(|p| p as f32);
        let end = self.end.map(|p| p as f32);
        dl::Gradient {
            kind: match self.shape {
                GradientShape::Linear => dl::GradientKind::Linear { start, end },
                GradientShape::Radial => dl::GradientKind::Radial {
                    center: start,
                    radius: (end[0] - start[0]).hypot(end[1] - start[1]),
                },
            },
            stops: self
                .stops
                .iter()
                .map(|s| dl::GradientStop {
                    offset: s.offset as f32,
                    color: Color::from(&s.color),
                })
                .collect(),
            units: match self.units {
                GradientSpace::Object => dl::GradientUnits::Bounds,
                GradientSpace::Page => dl::GradientUnits::Points,
            },
        }
    }
}
