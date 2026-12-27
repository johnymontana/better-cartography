//! Declared horizontal units for local planar operations. US survey feet
//! retain their exact historical conversion independently of input CRS units.
use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DistanceUnit {
    Metres,
    Feet,
    UsSurveyFeet,
}
impl DistanceUnit {
    pub fn metres(self) -> f64 {
        match self {
            Self::Metres => 1.,
            Self::Feet => 0.3048,
            Self::UsSurveyFeet => 1200. / 3937.,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Radius {
    Fixed { value: f64 },
    Field { field: String },
    Expression { expression: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EndCap {
    Round,
    Flat,
    Square,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BufferJoin {
    Round,
    Mitre,
    Bevel,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BufferSettings {
    pub radius: Radius,
    pub unit: DistanceUnit,
    pub cap: EndCap,
    pub join: BufferJoin,
    /// Maximum ratio of mitre length to buffer radius before beveling.
    pub mitre_limit: f64,
    /// Straight segments per quadrant in a round cap or join.
    pub segments: u8,
    pub dissolve: bool,
    pub allow_erosion: bool,
}

impl BufferSettings {
    pub fn validate(&self) -> Result<(), String> {
        if !(2..=64).contains(&self.segments) || !(1.0..=20.0).contains(&self.mitre_limit) {
            return Err("choose 2–64 segments per quadrant and a mitre ratio of 1–20".into());
        }
        match &self.radius {
            Radius::Fixed { value }
                if !value.is_finite() || *value == 0. || (*value < 0. && !self.allow_erosion) =>
            {
                return Err(
                    "choose a non-zero distance, enabling erosion for negative polygon buffers"
                        .into(),
                );
            }
            Radius::Field { field } => validate_key(field, false)?,
            Radius::Expression { expression }
                if expression.trim().is_empty()
                    || expression.len() > 1024
                    || expression.chars().any(char::is_control) =>
            {
                return Err(
                    "use a single arithmetic expression of up to 1024 printable bytes".into(),
                );
            }
            _ => {}
        }
        Ok(())
    }
}
