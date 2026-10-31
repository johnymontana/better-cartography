//! How artwork is painted: an optional fill and an optional stroke.
//!
//! Build these through their constructors and read them through their
//! accessors only. The fields are private so that the appearance stack
//! (#866) can change the layout without breaking callers; the JSON today is
//! `{"fill": {"type": "solid", "color": "#cc3333"} | null,
//!   "stroke": {"paint": {…}, "width_pt": 0.5} | null}`.
//!
//! A paint's `color` is a [`ColorValue`] (#854): the bare hex an sRGB
//! colour always was, or a CMYK or spot object. A paint applied from a
//! global swatch also carries `"swatch": "<id>"`; the value is still in the
//! paint, so a reader that ignores swatches draws the same colour.

use serde::{Deserialize, Serialize};

use super::{ArtError, ArtField, MAX_ART_EXTENT_PT};
use crate::color::{ColorError, ColorValue, PaintRef, Swatch, SwatchId};
use crate::style::Color;

/// What fills an area or a stroke: a solid colour, perhaps linked to a
/// document swatch.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Paint(PaintKind);

/// The tagged form of [`Paint`], private so its variants can change.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum PaintKind {
    Solid {
        color: ColorValue,
        /// The global swatch this paint follows (#854); absent when none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        swatch: Option<SwatchId>,
    },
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
    /// An sRGB colour, as every paint was before #854.
    pub fn solid(color: Color) -> Paint {
        Paint::from_value(ColorValue::rgb(color))
    }

    /// A colour value, not linked to any swatch.
    pub fn from_value(value: ColorValue) -> Paint {
        Paint(PaintKind::Solid {
            color: value,
            swatch: None,
        })
    }

    /// `value`, linked to global swatch `swatch`.
    pub fn linked(value: ColorValue, swatch: SwatchId) -> Paint {
        Paint(PaintKind::Solid {
            color: value,
            swatch: Some(swatch),
        })
    }

    /// The sRGB colour drawn: the value's display colour (a naive
    /// conversion for CMYK and spot inks until #860).
    pub fn color(&self) -> Color {
        Color::from(self.value())
    }

    /// The paint's colour as given: sRGB, CMYK or a spot ink.
    pub fn value(&self) -> &ColorValue {
        match &self.0 {
            PaintKind::Solid { color, .. } => color,
        }
    }

    /// The global swatch the paint is linked to, if any.
    pub fn swatch(&self) -> Option<SwatchId> {
        match &self.0 {
            PaintKind::Solid { swatch, .. } => *swatch,
        }
    }

    /// Whether the colour is CMYK or a spot ink.
    pub fn is_tagged(&self) -> bool {
        self.value().is_tagged()
    }

    /// The paint `r` gives with the document's `swatches`: a value as it
    /// is; a swatch's value, linked when the swatch is global. A spot value
    /// whose ink a swatch already names is that swatch (linked) when its
    /// tint and alternate are the swatch's, and refused otherwise: one ink
    /// has one definition (#67).
    pub fn resolve(r: &PaintRef, swatches: &[Swatch]) -> Result<Paint, ColorError> {
        match r {
            PaintRef::Swatch { swatch } => {
                let s = swatches
                    .iter()
                    .find(|s| s.id == *swatch)
                    .ok_or_else(|| ColorError {
                        field: "swatch",
                        message: format!("no swatch has the id {swatch}"),
                    })?;
                Ok(if s.global {
                    Paint::linked(s.value.clone(), s.id)
                } else {
                    Paint::from_value(s.value.clone())
                })
            }
            PaintRef::Value(value) => {
                value.validate()?;
                let Some(ink) = value.spot_name() else {
                    return Ok(Paint::from_value(value.clone()));
                };
                match swatches.iter().find(|s| s.value.spot_name() == Some(ink)) {
                    None => Ok(Paint::from_value(value.clone())),
                    Some(s) if s.value == *value => Ok(Paint::linked(value.clone(), s.id)),
                    Some(s) => Err(ColorError {
                        field: "name",
                        message: format!(
                            "spot ink “{ink}” is swatch {}; use swatch:{}",
                            s.id, s.id
                        ),
                    }),
                }
            }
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
    /// `paint`, `width_pt` points wide.
    pub fn new(paint: Paint, width_pt: f64) -> Stroke {
        Stroke { paint, width_pt }
    }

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

    /// Valid fill and stroke colours ([`ColorValue::validate`]) and a
    /// stroke width finite, 0 to [`MAX_ART_EXTENT_PT`].
    pub fn validate(&self) -> Result<(), ArtError> {
        if let Some(fill) = &self.fill {
            fill.value()
                .validate()
                .map_err(|e| ArtError::new(ArtField::Fill, format!("fill: {e}")))?;
        }
        if let Some(stroke) = &self.stroke {
            stroke
                .paint
                .value()
                .validate()
                .map_err(|e| ArtError::new(ArtField::Stroke, format!("stroke: {e}")))?;
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::Swatch;

    #[test]
    fn a_legacy_paint_reads_and_writes_byte_for_byte() {
        let json = r##"{"type":"solid","color":"#cc3333"}"##;
        let paint: Paint = serde_json::from_str(json).unwrap();
        assert_eq!(paint, Paint::solid(Color::rgb(0xcc, 0x33, 0x33)));
        assert_eq!(serde_json::to_string(&paint).unwrap(), json);
        assert!(!paint.is_tagged());
        assert_eq!(paint.swatch(), None);
        let stroke = r##"{"fill":null,"stroke":{"paint":{"type":"solid","color":"#000000"},"width_pt":0.5}}"##;
        let appearance: Appearance = serde_json::from_str(stroke).unwrap();
        assert_eq!(serde_json::to_string(&appearance).unwrap(), stroke);
    }

    #[test]
    fn a_linked_cmyk_paint_round_trips_and_displays_naively() {
        let id = SwatchId::new();
        let paint = Paint::linked(ColorValue::cmyk(100.0, 72.0, 0.0, 6.0), id);
        let json = serde_json::to_string(&paint).unwrap();
        assert_eq!(
            json,
            format!(
                r#"{{"type":"solid","color":{{"model":"cmyk","c":100.0,"m":72.0,"y":0.0,"k":6.0}},"swatch":"{id}"}}"#
            )
        );
        assert_eq!(serde_json::from_str::<Paint>(&json).unwrap(), paint);
        assert!(paint.is_tagged());
        assert_eq!(paint.color(), Color::rgb(0, 67, 240));
    }

    #[test]
    fn invalid_colours_are_refused_at_the_fill_or_stroke() {
        let bad = ColorValue::cmyk(0.0, 0.0, 0.0, 101.0);
        let fill = Appearance::fill(Paint::from_value(bad.clone()));
        assert_eq!(fill.validate().unwrap_err().field, ArtField::Fill);
        let stroke = Appearance::none().with_stroke(Some(Stroke {
            paint: Paint::from_value(bad),
            width_pt: 1.0,
        }));
        assert_eq!(stroke.validate().unwrap_err().field, ArtField::Stroke);
    }

    #[test]
    fn paint_refs_resolve_through_swatches() {
        let blue = ColorValue::spot(
            "Reflex Blue",
            100.0,
            ColorValue::rgb(Color::rgb(0, 0x14, 0x89)),
        );
        let spot = Swatch {
            id: SwatchId::new(),
            name: "Reflex Blue".into(),
            value: blue.clone(),
            global: true,
        };
        let local = Swatch {
            id: SwatchId::new(),
            name: "Navy".into(),
            value: ColorValue::cmyk(100.0, 72.0, 0.0, 6.0),
            global: false,
        };
        let swatches = [spot.clone(), local.clone()];
        let linked = Paint::resolve(&PaintRef::Swatch { swatch: spot.id }, &swatches).unwrap();
        assert_eq!(linked, Paint::linked(blue.clone(), spot.id));
        let copy = Paint::resolve(&PaintRef::Swatch { swatch: local.id }, &swatches).unwrap();
        assert_eq!(copy, Paint::from_value(local.value.clone()));
        let missing = SwatchId::new();
        let e = Paint::resolve(&PaintRef::Swatch { swatch: missing }, &swatches).unwrap_err();
        assert_eq!(e.message, format!("no swatch has the id {missing}"));
        // The same ink by value is the swatch; another definition of it is refused.
        assert_eq!(
            Paint::resolve(&PaintRef::Value(blue), &swatches).unwrap(),
            linked
        );
        let other = ColorValue::spot("Reflex Blue", 100.0, ColorValue::rgb(Color::BLACK));
        let e = Paint::resolve(&PaintRef::Value(other), &swatches).unwrap_err();
        assert_eq!(
            e.message,
            format!(
                "spot ink “Reflex Blue” is swatch {0}; use swatch:{0}",
                spot.id
            )
        );
        let bad = PaintRef::Value(ColorValue::cmyk(-1.0, 0.0, 0.0, 0.0));
        assert_eq!(Paint::resolve(&bad, &swatches).unwrap_err().field, "c");
    }
}
