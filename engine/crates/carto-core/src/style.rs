use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A style property value: a constant, or a SQL expression that DuckDB
/// evaluates per feature at render time (M1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Expr<T> {
    Constant(T),
    Sql { sql: String },
}

impl<T> Expr<T> {
    pub fn constant(&self) -> Option<&T> {
        match self {
            Expr::Constant(v) => Some(v),
            Expr::Sql { .. } => None,
        }
    }

    pub fn sql(&self) -> Option<&str> {
        match self {
            Expr::Sql { sql } => Some(sql),
            Expr::Constant(_) => None,
        }
    }
}

impl<T> From<T> for Expr<T> {
    fn from(value: T) -> Self {
        Expr::Constant(value)
    }
}

/// sRGB color with alpha, serialized as `#rrggbb` or `#rrggbbaa`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error("invalid color {0:?}: expected #rgb, #rrggbb or #rrggbbaa")]
pub struct ColorParseError(pub String);

impl Color {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Color { r, g, b, a: 255 }
    }

    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Color { r, g, b, a }
    }

    pub const BLACK: Color = Color::rgb(0, 0, 0);
    pub const WHITE: Color = Color::rgb(255, 255, 255);
    pub const TRANSPARENT: Color = Color::rgba(0, 0, 0, 0);

    pub fn to_hex(&self) -> String {
        if self.a == 255 {
            format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
        } else {
            format!("#{:02x}{:02x}{:02x}{:02x}", self.r, self.g, self.b, self.a)
        }
    }

    pub fn from_hex(s: &str) -> Result<Color, ColorParseError> {
        let err = || ColorParseError(s.to_string());
        let hex = s.trim().strip_prefix('#').ok_or_else(err)?;
        let digit = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).map_err(|_| err());
        match hex.len() {
            3 => {
                let d = |i: usize| {
                    u8::from_str_radix(&hex[i..i + 1], 16)
                        .map(|v| v * 17)
                        .map_err(|_| err())
                };
                Ok(Color::rgb(d(0)?, d(1)?, d(2)?))
            }
            6 => Ok(Color::rgb(digit(0)?, digit(2)?, digit(4)?)),
            8 => Ok(Color::rgba(digit(0)?, digit(2)?, digit(4)?, digit(6)?)),
            _ => Err(err()),
        }
    }

    pub fn with_alpha(self, a: u8) -> Color {
        Color { a, ..self }
    }
}

impl FromStr for Color {
    type Err = ColorParseError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Color::from_hex(s)
    }
}

impl fmt::Display for Color {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

impl Serialize for Color {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_hex())
    }
}

impl<'de> Deserialize<'de> for Color {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Color::from_hex(&s).map_err(serde::de::Error::custom)
    }
}

/// Symbology for a vector layer: an ordered list of rules. Every rule whose
/// filter and scale range match a feature draws it with the rule's symbol.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct VectorStyle {
    pub rules: Vec<Rule>,
}

impl VectorStyle {
    pub fn simple(symbol: Symbol) -> Self {
        VectorStyle {
            rules: vec![Rule {
                name: "default".into(),
                filter: None,
                min_scale: None,
                max_scale: None,
                symbol,
            }],
        }
    }

    pub fn default_polygon() -> Self {
        Self::simple(Symbol {
            layers: vec![
                SymbolLayer::Fill(FillSymbol {
                    color: Color::rgb(0xcf, 0xd8, 0xdc).into(),
                }),
                SymbolLayer::Stroke(StrokeSymbol {
                    color: Color::rgb(0x45, 0x5a, 0x64).into(),
                    width: 0.6.into(),
                    dash: None,
                }),
            ],
        })
    }

    pub fn default_line() -> Self {
        Self::simple(Symbol {
            layers: vec![SymbolLayer::Stroke(StrokeSymbol {
                color: Color::rgb(0x37, 0x47, 0x4f).into(),
                width: 1.0.into(),
                dash: None,
            })],
        })
    }

    pub fn default_point() -> Self {
        Self::simple(Symbol {
            layers: vec![SymbolLayer::Marker(MarkerSymbol {
                shape: MarkerShape::Circle,
                size: 6.0.into(),
                fill: Color::rgb(0xe5, 0x39, 0x35).into(),
                stroke: Some(StrokeSymbol {
                    color: Color::WHITE.into(),
                    width: 1.0.into(),
                    dash: None,
                }),
            })],
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Rule {
    pub name: String,
    /// SQL `WHERE` fragment evaluated by DuckDB, e.g. `pop_est > 1000000`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<String>,
    /// Smallest scale denominator (most zoomed in) at which the rule applies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_scale: Option<f64>,
    /// Largest scale denominator (most zoomed out) at which the rule applies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_scale: Option<f64>,
    pub symbol: Symbol,
}

/// A symbol is a stack of symbol layers drawn bottom to top.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Symbol {
    pub layers: Vec<SymbolLayer>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SymbolLayer {
    Fill(FillSymbol),
    Stroke(StrokeSymbol),
    Marker(MarkerSymbol),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FillSymbol {
    pub color: Expr<Color>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StrokeSymbol {
    pub color: Expr<Color>,
    /// Width in points (1/72 in) at the output size.
    pub width: Expr<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dash: Option<Vec<f64>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MarkerSymbol {
    pub shape: MarkerShape,
    /// Diameter in points.
    pub size: Expr<f64>,
    pub fill: Expr<Color>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke: Option<StrokeSymbol>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MarkerShape {
    Circle,
    Square,
    Triangle,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_hex_round_trip() {
        assert_eq!(Color::from_hex("#ff8800").unwrap(), Color::rgb(255, 136, 0));
        assert_eq!(Color::from_hex("#f80").unwrap(), Color::rgb(255, 136, 0));
        assert_eq!(Color::from_hex("#ff880080").unwrap().a, 128);
        assert_eq!(Color::rgba(1, 2, 3, 4).to_hex(), "#01020304");
        assert!(Color::from_hex("ff8800").is_err());
    }

    #[test]
    fn expr_untagged_json() {
        let c: Expr<Color> = serde_json::from_str(r##""#112233""##).unwrap();
        assert_eq!(c, Expr::Constant(Color::rgb(0x11, 0x22, 0x33)));
        let s: Expr<Color> = serde_json::from_str(r#"{"sql":"color_ramp(pop)"}"#).unwrap();
        assert_eq!(s.sql(), Some("color_ramp(pop)"));
        let w: Expr<f64> = serde_json::from_str("1.5").unwrap();
        assert_eq!(w.constant(), Some(&1.5));
    }

    #[test]
    fn style_round_trip() {
        let style = VectorStyle::default_point();
        let json = serde_json::to_string_pretty(&style).unwrap();
        let back: VectorStyle = serde_json::from_str(&json).unwrap();
        assert_eq!(style, back);
    }
}
