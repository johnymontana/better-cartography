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

    /// Parse `#rgb`, `#rrggbb` or `#rrggbbaa` (surrounding whitespace is
    /// ignored). Anything else is an error, never a panic: this also parses
    /// colours computed per feature by style SQL, i.e. arbitrary table data.
    pub fn from_hex(s: &str) -> Result<Color, ColorParseError> {
        let err = || ColorParseError(s.to_string());
        let hex = s.trim().strip_prefix('#').ok_or_else(err)?;
        // Only ASCII hex digits: the slicing below is by byte, so a multibyte
        // character would split, and `from_str_radix` would take a `+` sign.
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(err());
        }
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
/// filter and scale range match a feature draws it with the rule's symbol;
/// later rules draw on top of earlier ones.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct VectorStyle {
    pub rules: Vec<Rule>,
    /// Symbol levels: draw the layer one symbol-layer index at a time
    /// rather than one feature at a time, so the first symbol layer of every
    /// rule and feature (a road's casing) lies under the second of all of
    /// them (its fill), and so on. Without it each feature gets its whole
    /// symbol before the next feature, rule by rule, so where roads cross a
    /// casing drawn later cuts across a fill drawn earlier.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub symbol_levels: bool,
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
            ..Default::default()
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

    pub fn to_json(&self) -> serde_json::Result<String> {
        serde_json::to_string_pretty(self)
    }

    /// Parse a style and [`validate`](Self::validate) it. The serde model is
    /// the schema: unknown symbol layer types, malformed colours and missing
    /// properties are rejected while parsing.
    pub fn from_json(json: &str) -> Result<Self, StyleError> {
        let style: VectorStyle = serde_json::from_str(json)?;
        style.validate()?;
        Ok(style)
    }

    /// Checks serde cannot express: constant widths, sizes and dash lengths
    /// are finite and non-negative, SQL expressions are not empty, and scale
    /// ranges are ordered.
    pub fn validate(&self) -> Result<(), StyleError> {
        for rule in &self.rules {
            let name = rule.name.as_str();
            if let (Some(min), Some(max)) = (rule.min_scale, rule.max_scale)
                && min > max
            {
                return Err(StyleError::invalid(
                    name,
                    format!("min_scale {min} is larger than max_scale {max}"),
                ));
            }
            for layer in &rule.symbol.layers {
                match layer {
                    SymbolLayer::Fill(f) => check_sql(name, "fill color", &f.color)?,
                    SymbolLayer::Stroke(s) => check_stroke(name, s)?,
                    SymbolLayer::Marker(m) => {
                        check_length(name, "marker size", &m.size)?;
                        check_sql(name, "marker fill", &m.fill)?;
                        if let Some(s) = &m.stroke {
                            check_stroke(name, s)?;
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// The first rule's fill colour, stroke colour and stroke width, or
    /// `None` when any of them is a SQL expression or there is no rule.
    ///
    /// The fill is the first fill layer's colour, else the first marker's
    /// fill; the stroke is the first stroke layer, else the first marker's
    /// outline. Properties the rule does not have are `None` in the result.
    pub fn simple_style(&self) -> Option<SimpleStyle> {
        let layers = &self.rules.first()?.symbol.layers;
        let marker = layers.iter().find_map(|l| match l {
            SymbolLayer::Marker(m) => Some(m),
            _ => None,
        });
        let fill = layers
            .iter()
            .find_map(|l| match l {
                SymbolLayer::Fill(f) => Some(&f.color),
                _ => None,
            })
            .or(marker.map(|m| &m.fill));
        let stroke = layers
            .iter()
            .find_map(|l| match l {
                SymbolLayer::Stroke(s) => Some(s),
                _ => None,
            })
            .or(marker.and_then(|m| m.stroke.as_ref()));
        let mut simple = SimpleStyle::default();
        if let Some(fill) = fill {
            simple.fill = Some(*fill.constant()?);
        }
        if let Some(stroke) = stroke {
            simple.stroke = Some(*stroke.color.constant()?);
            simple.stroke_width = Some(*stroke.width.constant()?);
        }
        Some(simple)
    }

    /// Write the `Some` fields of `simple` into the first rule as constants,
    /// replacing SQL expressions; `None` fields are left as they are. The
    /// properties are found as in [`simple_style`](Self::simple_style). A
    /// missing fill is added as a fill layer under the stack, a missing
    /// stroke as a stroke layer on top (or as the marker's outline).
    pub fn set_simple_style(&mut self, simple: &SimpleStyle) {
        if self.rules.is_empty() {
            *self = VectorStyle::simple(Symbol::default());
        }
        let layers = &mut self.rules[0].symbol.layers;

        if let Some(color) = simple.fill {
            if let Some(fill) = layers.iter_mut().find_map(|l| match l {
                SymbolLayer::Fill(f) => Some(f),
                _ => None,
            }) {
                fill.color = color.into();
            } else if let Some(marker) = first_marker_mut(layers) {
                marker.fill = color.into();
            } else {
                layers.insert(
                    0,
                    SymbolLayer::Fill(FillSymbol {
                        color: color.into(),
                    }),
                );
            }
        }

        if simple.stroke.is_none() && simple.stroke_width.is_none() {
            return;
        }
        let stroke = if let Some(s) = layers.iter_mut().find_map(|l| match l {
            SymbolLayer::Stroke(s) => Some(s),
            _ => None,
        }) {
            s
        } else if let Some(marker) = first_marker_mut(layers) {
            marker.stroke.get_or_insert_with(StrokeSymbol::default)
        } else {
            let default = StrokeSymbol::default();
            layers.push(SymbolLayer::Stroke(StrokeSymbol {
                color: simple.stroke.map_or(default.color, Into::into),
                width: simple.stroke_width.map_or(default.width, Into::into),
                dash: None,
            }));
            return;
        };
        if let Some(color) = simple.stroke {
            stroke.color = color.into();
        }
        if let Some(width) = simple.stroke_width {
            stroke.width = width.into();
        }
    }
}

fn first_marker_mut(layers: &mut [SymbolLayer]) -> Option<&mut MarkerSymbol> {
    layers.iter_mut().find_map(|l| match l {
        SymbolLayer::Marker(m) => Some(m),
        _ => None,
    })
}

fn check_sql<T>(rule: &str, what: &str, e: &Expr<T>) -> Result<(), StyleError> {
    match e.sql() {
        Some(sql) if sql.trim().is_empty() => Err(StyleError::invalid(
            rule,
            format!("{what} has an empty SQL expression"),
        )),
        _ => Ok(()),
    }
}

fn check_length(rule: &str, what: &str, e: &Expr<f64>) -> Result<(), StyleError> {
    check_sql(rule, what, e)?;
    match e.constant() {
        Some(v) if !v.is_finite() || *v < 0.0 => Err(StyleError::invalid(
            rule,
            format!("{what} must be a non-negative number, got {v}"),
        )),
        _ => Ok(()),
    }
}

fn check_stroke(rule: &str, s: &StrokeSymbol) -> Result<(), StyleError> {
    check_sql(rule, "stroke color", &s.color)?;
    check_length(rule, "stroke width", &s.width)?;
    if let Some(dash) = &s.dash
        && dash.iter().any(|d| !d.is_finite() || *d < 0.0)
    {
        return Err(StyleError::invalid(
            rule,
            "dash lengths must be non-negative numbers",
        ));
    }
    Ok(())
}

/// Why a style could not be parsed or applied.
#[derive(Debug, thiserror::Error)]
pub enum StyleError {
    #[error("invalid style JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("invalid style: {0}")]
    Invalid(String),
}

impl StyleError {
    fn invalid(rule: &str, message: impl fmt::Display) -> Self {
        StyleError::Invalid(format!("rule “{rule}”: {message}"))
    }
}

/// The fill colour, stroke colour and stroke width of a style's first rule:
/// the part of a style the app's sidebar inspector and `carto style set
/// --fill/--stroke/--width` edit. Read with [`VectorStyle::simple_style`],
/// where `None` means the rule has no such property; written with
/// [`VectorStyle::set_simple_style`], where `None` leaves it unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SimpleStyle {
    pub fill: Option<Color>,
    pub stroke: Option<Color>,
    /// Points, like [`StrokeSymbol::width`].
    pub stroke_width: Option<f64>,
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

impl Rule {
    /// Whether the rule draws at 1 : `scale_denominator`, i.e. `min_scale <=
    /// scale_denominator <= max_scale`, an absent bound being open. A `NaN`
    /// denominator (a degenerate view) is outside every bounded range, so
    /// only rules without one draw.
    pub fn applies_at(&self, scale_denominator: f64) -> bool {
        self.min_scale.is_none_or(|min| scale_denominator >= min)
            && self.max_scale.is_none_or(|max| scale_denominator <= max)
    }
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

impl Default for StrokeSymbol {
    /// A solid black 1 pt line.
    fn default() -> Self {
        StrokeSymbol {
            color: Color::BLACK.into(),
            width: 1.0.into(),
            dash: None,
        }
    }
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

    /// Malformed input is an error, never a panic: a multibyte character
    /// where the byte-wise slicing would split it, a sign that
    /// `from_str_radix` accepts, non-hex letters.
    #[test]
    fn malformed_colors_are_errors() {
        for bad in [
            "#éa",
            "#aéaaa",
            "#ö1",
            "#négro",
            "#aaaaaé",
            "#+f+f+f",
            "#+ff",
            "#-1-1-1",
            "#ggg",
            "#12345",
            "#",
            "",
            "#ff 00 0",
            "#１２３",
        ] {
            assert_eq!(
                Color::from_hex(bad),
                Err(ColorParseError(bad.to_string())),
                "{bad:?}"
            );
        }
        assert_eq!(Color::from_hex(" #F80 ").unwrap(), Color::rgb(255, 136, 0));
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

    #[test]
    fn from_json_round_trips_and_validates() {
        for style in [
            VectorStyle::default_polygon(),
            VectorStyle::default_line(),
            VectorStyle::default_point(),
        ] {
            assert_eq!(
                VectorStyle::from_json(&style.to_json().unwrap()).unwrap(),
                style
            );
        }
        let bad = |json: &str| VectorStyle::from_json(json).unwrap_err().to_string();
        assert!(bad("{").starts_with("invalid style JSON"));
        assert!(
            bad(r#"{"rules":[{"name":"r","symbol":{"layers":[{"type":"glow"}]}}]}"#)
                .starts_with("invalid style JSON")
        );
        assert!(
            bad(r#"{"rules":[{"name":"r","symbol":{"layers":[{"type":"fill","color":"red"}]}}]}"#)
                .starts_with("invalid style JSON")
        );
        let negative = r##"{"rules":[{"name":"r","symbol":{"layers":[
            {"type":"stroke","color":"#000000","width":-1}]}}]}"##;
        assert_eq!(
            bad(negative),
            "invalid style: rule “r”: stroke width must be a non-negative number, got -1"
        );
        let empty_sql = r#"{"rules":[{"name":"r","symbol":{"layers":[
            {"type":"fill","color":{"sql":" "}}]}}]}"#;
        assert!(bad(empty_sql).contains("empty SQL expression"));
        let scales =
            r#"{"rules":[{"name":"r","min_scale":10,"max_scale":5,"symbol":{"layers":[]}}]}"#;
        assert!(bad(scales).contains("min_scale"));
    }

    fn ranged(min_scale: Option<f64>, max_scale: Option<f64>) -> Rule {
        Rule {
            name: "r".into(),
            filter: None,
            min_scale,
            max_scale,
            symbol: Symbol::default(),
        }
    }

    /// Three scales, zoomed in to zoomed out, against a rule for each part
    /// of the range and open-ended ones.
    #[test]
    fn rules_apply_inside_their_scale_range() {
        let (city, region, world) = (25_000.0, 5_000_000.0, 150_000_000.0);
        let cases = [
            (ranged(None, None), [true, true, true]),
            (ranged(None, Some(100_000.0)), [true, false, false]),
            (
                ranged(Some(100_000.0), Some(50_000_000.0)),
                [false, true, false],
            ),
            (ranged(Some(50_000_000.0), None), [false, false, true]),
        ];
        for (rule, expected) in cases {
            let got = [city, region, world].map(|d| rule.applies_at(d));
            assert_eq!(got, expected, "{:?}..{:?}", rule.min_scale, rule.max_scale);
        }
        // Both bounds are inclusive.
        let band = ranged(Some(100_000.0), Some(50_000_000.0));
        assert!(band.applies_at(100_000.0) && band.applies_at(50_000_000.0));
        assert!(!band.applies_at(f64::NAN));
        assert!(ranged(None, None).applies_at(f64::NAN));
    }

    #[test]
    fn symbol_levels_default_off_and_round_trip() {
        let plain = VectorStyle::default_line();
        assert!(!plain.symbol_levels);
        assert!(
            !plain.to_json().unwrap().contains("symbol_levels"),
            "off is not written"
        );
        let json = r##"{"symbol_levels": true, "rules": [{"name": "roads", "symbol": {"layers": [
            {"type": "stroke", "color": "#455a64", "width": 6},
            {"type": "stroke", "color": "#ffffff", "width": 4}]}}]}"##;
        let style = VectorStyle::from_json(json).unwrap();
        assert!(style.symbol_levels);
        assert_eq!(
            VectorStyle::from_json(&style.to_json().unwrap()).unwrap(),
            style
        );
    }

    #[test]
    fn simple_style_reads_constants_of_the_first_rule() {
        let polygon = VectorStyle::default_polygon().simple_style().unwrap();
        assert_eq!(polygon.fill, Some(Color::rgb(0xcf, 0xd8, 0xdc)));
        assert_eq!(polygon.stroke, Some(Color::rgb(0x45, 0x5a, 0x64)));
        assert_eq!(polygon.stroke_width, Some(0.6));

        let line = VectorStyle::default_line().simple_style().unwrap();
        assert_eq!(line.fill, None);
        assert_eq!(line.stroke_width, Some(1.0));

        let point = VectorStyle::default_point().simple_style().unwrap();
        assert_eq!(point.fill, Some(Color::rgb(0xe5, 0x39, 0x35)));
        assert_eq!(point.stroke, Some(Color::WHITE));

        assert_eq!(VectorStyle::default().simple_style(), None);
        let mut sql = VectorStyle::default_polygon();
        sql.rules[0].symbol.layers[0] = SymbolLayer::Fill(FillSymbol {
            color: Expr::Sql {
                sql: "color_ramp(pop_est)".into(),
            },
        });
        assert_eq!(sql.simple_style(), None);
    }

    #[test]
    fn set_simple_style_rewrites_constants() {
        let mut style = VectorStyle::default_polygon();
        let red = Color::rgb(255, 0, 0);
        style.set_simple_style(&SimpleStyle {
            fill: Some(red),
            ..Default::default()
        });
        let simple = style.simple_style().unwrap();
        assert_eq!(simple.fill, Some(red));
        assert_eq!(simple.stroke, Some(Color::rgb(0x45, 0x5a, 0x64)));
        assert_eq!(style.rules[0].symbol.layers.len(), 2);

        style.set_simple_style(&SimpleStyle {
            stroke: Some(Color::BLACK),
            stroke_width: Some(2.5),
            ..Default::default()
        });
        assert_eq!(
            style.simple_style(),
            Some(SimpleStyle {
                fill: Some(red),
                stroke: Some(Color::BLACK),
                stroke_width: Some(2.5),
            })
        );

        // SQL values are replaced by the constant.
        style.rules[0].symbol.layers[0] = SymbolLayer::Fill(FillSymbol {
            color: Expr::Sql { sql: "c".into() },
        });
        style.set_simple_style(&SimpleStyle {
            fill: Some(Color::WHITE),
            ..Default::default()
        });
        assert_eq!(style.simple_style().unwrap().fill, Some(Color::WHITE));
    }

    #[test]
    fn set_simple_style_adds_missing_layers() {
        let mut line = VectorStyle::default_line();
        line.set_simple_style(&SimpleStyle {
            fill: Some(Color::WHITE),
            ..Default::default()
        });
        assert!(matches!(
            line.rules[0].symbol.layers[0],
            SymbolLayer::Fill(_)
        ));

        let mut empty = VectorStyle::default();
        empty.set_simple_style(&SimpleStyle {
            stroke_width: Some(3.0),
            ..Default::default()
        });
        assert_eq!(
            empty.simple_style(),
            Some(SimpleStyle {
                fill: None,
                stroke: Some(Color::BLACK),
                stroke_width: Some(3.0),
            })
        );

        let mut point = VectorStyle::default_point();
        if let SymbolLayer::Marker(m) = &mut point.rules[0].symbol.layers[0] {
            m.stroke = None;
        }
        point.set_simple_style(&SimpleStyle {
            fill: Some(Color::BLACK),
            stroke: Some(Color::WHITE),
            stroke_width: None,
        });
        assert_eq!(point.rules[0].symbol.layers.len(), 1);
        assert_eq!(
            point.simple_style(),
            Some(SimpleStyle {
                fill: Some(Color::BLACK),
                stroke: Some(Color::WHITE),
                stroke_width: Some(1.0),
            })
        );
    }
}
