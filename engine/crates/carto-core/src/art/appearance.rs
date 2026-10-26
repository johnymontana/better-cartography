//! How artwork is painted: an optional fill and an optional stroke.
//!
//! Build these through their constructors and read them through their
//! accessors only. The fields are private so that tagged colour (#854) and
//! the appearance stack (#866) can change the layout without breaking
//! callers; the JSON today is
//! `{"fill": {"type": "solid", "color": "#cc3333"} | null,
//!   "stroke": {"paint": {…}, "width_pt": 0.5} | null}`.

use serde::{Deserialize, Serialize};

use super::{ArtError, ArtField, MAX_ART_EXTENT_PT};
use crate::style::Color;

/// What fills an area or a stroke. Only a solid sRGB colour so far.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Paint(PaintKind);

/// The tagged form of [`Paint`], private so its variants can change.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum PaintKind {
    Solid { color: Color },
}

impl schemars::JsonSchema for Paint {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Paint".into()
    }

    /// The tagged form, inline: `{"type": "solid", "color": "#rrggbb"}`.
    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        let mut schema = PaintKind::json_schema(generator);
        schema.insert(
            "description".into(),
            "What fills an area or a stroke: `{\"type\": \"solid\", \"color\": …}`.".into(),
        );
        schema
    }
}

impl Paint {
    pub fn solid(color: Color) -> Paint {
        Paint(PaintKind::Solid { color })
    }

    /// The paint's colour.
    pub fn color(&self) -> Color {
        match &self.0 {
            PaintKind::Solid { color } => *color,
        }
    }
}

/// An outline: its paint and its width in points.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Stroke {
    paint: Paint,
    width_pt: f64,
}

impl Stroke {
    pub fn solid(color: Color, width_pt: f64) -> Stroke {
        Stroke {
            paint: Paint::solid(color),
            width_pt,
        }
    }

    pub fn paint(&self) -> &Paint {
        &self.paint
    }

    pub fn width_pt(&self) -> f64 {
        self.width_pt
    }
}

/// A node's fill and stroke; either may be absent.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Appearance {
    #[serde(default)]
    fill: Option<Paint>,
    #[serde(default)]
    stroke: Option<Stroke>,
}

impl Appearance {
    /// No fill and no stroke: the node draws nothing.
    pub fn none() -> Appearance {
        Appearance::default()
    }

    /// Filled with `paint`, no stroke.
    pub fn fill(paint: Paint) -> Appearance {
        Appearance::none().with_fill(Some(paint))
    }

    pub fn with_fill(self, fill: Option<Paint>) -> Appearance {
        Appearance { fill, ..self }
    }

    pub fn with_stroke(self, stroke: Option<Stroke>) -> Appearance {
        Appearance { stroke, ..self }
    }

    pub fn fill_paint(&self) -> Option<&Paint> {
        self.fill.as_ref()
    }

    pub fn stroke(&self) -> Option<&Stroke> {
        self.stroke.as_ref()
    }

    /// A stroke width finite, 0 to [`MAX_ART_EXTENT_PT`].
    pub fn validate(&self) -> Result<(), ArtError> {
        match &self.stroke {
            Some(s)
                if !(s.width_pt.is_finite() && (0.0..=MAX_ART_EXTENT_PT).contains(&s.width_pt)) =>
            {
                Err(ArtError::new(
                    ArtField::StrokeWidthPt,
                    format!(
                        "stroke width must be 0 to {MAX_ART_EXTENT_PT} pt, not {}",
                        s.width_pt
                    ),
                ))
            }
            _ => Ok(()),
        }
    }
}
