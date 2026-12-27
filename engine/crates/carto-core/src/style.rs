use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

pub use crate::display_list::{LineCap, LineJoin};
pub use crate::raster_style::{BandStyle, Levels, RampSpec, RasterStyle, Resampling};

/// A style property value: a constant, or a SQL expression that DuckDB
/// evaluates per feature at render time (M1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
#[schemars(rename = "Expr_of_{T}")]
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

impl schemars::JsonSchema for Color {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Color".into()
    }

    /// A string in the forms [`Color::from_hex`] accepts.
    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "description": "sRGB colour with alpha: `#rgb`, `#rrggbb` or `#rrggbbaa`.",
            "type": "string",
            "pattern": r"^\s*#([0-9a-fA-F]{3}|[0-9a-fA-F]{6}|[0-9a-fA-F]{8})\s*$"
        })
    }
}

/// Symbology for a vector layer: an ordered list of rules. Every rule whose
/// filter and scale range match a feature draws it with the rule's symbol;
/// later rules draw on top of earlier ones.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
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
    /// The layer's symbols block other layers' labels: `true` keeps labels
    /// off its fills and strokes (out of a lake, not only off its shore),
    /// `"outline"` off its strokes only (lines and polygon outlines).
    /// Markers block labels whatever this says.
    #[serde(default, skip_serializing_if = "LabelObstacle::is_off")]
    pub obstacle: LabelObstacle,
    /// Scale-dependent generalization (#11): at small scales the layer's
    /// lines and polygons are drawn simplified, by less than a third of a
    /// point, from a copy of its geometry kept for the scale. `false` always
    /// draws the geometry as stored. Written only when `false`.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    #[schemars(extend("default" = true))]
    pub generalize: bool,
}

impl Default for VectorStyle {
    fn default() -> Self {
        VectorStyle {
            rules: Vec::new(),
            symbol_levels: false,
            obstacle: LabelObstacle::Off,
            generalize: true,
        }
    }
}

fn default_true() -> bool {
    true
}

fn is_true(value: &bool) -> bool {
    *value
}

/// Which of a layer's symbols keep other layers' labels off them: the
/// `obstacle` of a [`VectorStyle`], written `false` (the default), `true`
/// or `"outline"`. A layer's symbols never block its own labels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LabelObstacle {
    /// `false`: labels may go over the layer.
    #[default]
    Off,
    /// `true`: no label goes over the layer's strokes or inside its filled
    /// polygons.
    Full,
    /// `"outline"`: no label goes over the layer's strokes (lines and
    /// polygon outlines), but labels may sit inside its polygons, clear of
    /// their edges.
    Outline,
}

impl LabelObstacle {
    pub fn is_off(&self) -> bool {
        *self == LabelObstacle::Off
    }

    /// Whether the interiors of the layer's filled polygons block labels.
    pub fn blocks_fills(self) -> bool {
        self == LabelObstacle::Full
    }

    /// Whether the layer's strokes block labels.
    pub fn blocks_strokes(self) -> bool {
        self != LabelObstacle::Off
    }
}

impl From<bool> for LabelObstacle {
    fn from(value: bool) -> Self {
        if value {
            LabelObstacle::Full
        } else {
            LabelObstacle::Off
        }
    }
}

impl Serialize for LabelObstacle {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            LabelObstacle::Off => serializer.serialize_bool(false),
            LabelObstacle::Full => serializer.serialize_bool(true),
            LabelObstacle::Outline => serializer.serialize_str("outline"),
        }
    }
}

impl<'de> Deserialize<'de> for LabelObstacle {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl serde::de::Visitor<'_> for Visitor {
            type Value = LabelObstacle;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str(r#"true, false or "outline""#)
            }
            fn visit_bool<E: serde::de::Error>(self, v: bool) -> Result<LabelObstacle, E> {
                Ok(v.into())
            }
            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<LabelObstacle, E> {
                match v {
                    "outline" => Ok(LabelObstacle::Outline),
                    _ => Err(E::invalid_value(serde::de::Unexpected::Str(v), &self)),
                }
            }
        }
        deserializer.deserialize_any(Visitor)
    }
}

impl schemars::JsonSchema for LabelObstacle {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "LabelObstacle".into()
    }

    /// The forms the hand-written `Deserialize` accepts.
    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "description": "Which of the layer's symbols keep other layers' labels off them: `false` none, `true` its fills and strokes, `\"outline\"` its strokes only. Markers block labels whatever this says.",
            "anyOf": [{ "type": "boolean" }, { "const": "outline" }],
            "default": false
        })
    }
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
                    gradient: None,
                }),
                SymbolLayer::Stroke(StrokeSymbol {
                    color: Color::rgb(0x45, 0x5a, 0x64).into(),
                    width: 0.6.into(),
                    ..Default::default()
                }),
            ],
        })
    }

    pub fn default_line() -> Self {
        Self::simple(Symbol {
            layers: vec![SymbolLayer::Stroke(StrokeSymbol {
                color: Color::rgb(0x37, 0x47, 0x4f).into(),
                width: 1.0.into(),
                ..Default::default()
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
                    ..Default::default()
                }),
                rotation: 0.0.into(),
                placement: MarkerPlacement::Point,
                offset: zero_expr(),
                smooth: 0,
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
    /// are finite and non-negative, SQL expressions are not empty, scale
    /// ranges are ordered, and gradients have 2 to 8 stops at ascending
    /// offsets in 0..1 and a finite angle.
    pub fn validate(&self) -> Result<(), StyleError> {
        self.validate_with_path()
            .map_err(|problem| StyleError::Invalid(problem.message))
    }

    /// The same semantic checks as [`validate`](Self::validate), with the
    /// offending field's RFC 6901 pointer relative to this style document.
    /// Rule and symbol indexes identify the field even when names repeat.
    pub fn validate_with_path(&self) -> Result<(), StyleValidationProblem> {
        for (r, rule) in self.rules.iter().enumerate() {
            let name = rule.name.as_str();
            if let (Some(min), Some(max)) = (rule.min_scale, rule.max_scale)
                && min > max
            {
                return Err(StyleValidationProblem::invalid(
                    name,
                    format!("/rules/{r}/min_scale"),
                    format!("min_scale {min} is larger than max_scale {max}"),
                ));
            }
            for (i, layer) in rule.symbol.layers.iter().enumerate() {
                let result = match layer {
                    SymbolLayer::Fill(f) => check_sql(name, "fill color", &f.color, "/color")
                        .and_then(|()| match &f.gradient {
                            Some(g) => g.validate(name, "fill").map_err(|e| e.at("/gradient")),
                            None => Ok(()),
                        }),
                    SymbolLayer::Hatch(h) => h.validate(name),
                    SymbolLayer::Knockout(k) => k.validate(name),
                    SymbolLayer::Pattern(p) => p.validate(name),
                    SymbolLayer::Stroke(s) => {
                        check_stroke(name, s).and_then(|()| match &s.gradient {
                            Some(g) => g.validate(name, "stroke").map_err(|e| e.at("/gradient")),
                            None => Ok(()),
                        })
                    }
                    SymbolLayer::Marker(m) => m.validate(name),
                    SymbolLayer::SvgMarker(m) => m.validate(name),
                    SymbolLayer::Label(l) => l.validate(name),
                };
                result.map_err(|e| e.at(&format!("/rules/{r}/symbol/layers/{i}")))?;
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
                        gradient: None,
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
                ..default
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

impl VectorStyle {
    /// The first rule's first label layer as a [`SimpleLabel`]. `None` when
    /// the style has no rule, the first rule has no label layer, or its size,
    /// colour or halo width is SQL.
    pub fn simple_label(&self) -> Option<SimpleLabel> {
        let label = self
            .rules
            .first()?
            .symbol
            .layers
            .iter()
            .find_map(|l| match l {
                SymbolLayer::Label(label) => Some(label),
                _ => None,
            })?;
        Some(SimpleLabel {
            size: Some(*label.size.constant()?),
            color: Some(*label.color.constant()?),
            halo_width: match &label.halo {
                Some(halo) => Some(*halo.width.constant()?),
                None => None,
            },
        })
    }

    /// Write the `Some` fields of `simple` into the first rule's first label
    /// layer as constants, replacing SQL (as [`set_simple_style`](Self::set_simple_style)
    /// does); `None` fields, the text, font, placement, priority and the
    /// halo colour are kept. A halo width on a label without a halo adds a
    /// white halo. An error, changing nothing, when the first rule has no
    /// label layer.
    pub fn set_simple_label(&mut self, simple: &SimpleLabel) -> Result<(), StyleError> {
        let label = self
            .rules
            .first_mut()
            .and_then(|rule| {
                rule.symbol.layers.iter_mut().find_map(|l| match l {
                    SymbolLayer::Label(label) => Some(label),
                    _ => None,
                })
            })
            .ok_or_else(|| {
                StyleError::Invalid(
                    "the first rule has no label; add one with layer.style.set".into(),
                )
            })?;
        if let Some(size) = simple.size {
            label.size = size.into();
        }
        if let Some(color) = simple.color {
            label.color = color.into();
        }
        if let Some(width) = simple.halo_width {
            match &mut label.halo {
                Some(halo) => halo.width = width.into(),
                None => label.halo = Some(LabelHalo::new(Color::WHITE, width)),
            }
        }
        Ok(())
    }
}

fn first_marker_mut(layers: &mut [SymbolLayer]) -> Option<&mut MarkerSymbol> {
    layers.iter_mut().find_map(|l| match l {
        SymbolLayer::Marker(m) => Some(m),
        _ => None,
    })
}

fn check_sql<T>(
    rule: &str,
    what: &str,
    e: &Expr<T>,
    path: &str,
) -> Result<(), StyleValidationProblem> {
    match e.sql() {
        Some(sql) if sql.trim().is_empty() => Err(StyleValidationProblem::invalid(
            rule,
            format!("{path}/sql"),
            format!("{what} has an empty SQL expression"),
        )),
        _ => Ok(()),
    }
}

fn check_length(
    rule: &str,
    what: &str,
    e: &Expr<f64>,
    path: &str,
) -> Result<(), StyleValidationProblem> {
    check_sql(rule, what, e, path)?;
    match e.constant() {
        Some(v) if !v.is_finite() || *v < 0.0 => Err(StyleValidationProblem::invalid(
            rule,
            path,
            format!("{what} must be a non-negative number, got {v}"),
        )),
        _ => Ok(()),
    }
}

fn check_stroke(rule: &str, s: &StrokeSymbol) -> Result<(), StyleValidationProblem> {
    check_sql(rule, "stroke color", &s.color, "/color")?;
    check_length(rule, "stroke width", &s.width, "/width")?;
    if let Some(dash) = &s.dash
        && let Some(i) = dash.iter().position(|d| !d.is_finite() || *d < 0.0)
    {
        return Err(StyleValidationProblem::invalid(
            rule,
            format!("/dash/{i}"),
            "dash lengths must be non-negative numbers",
        ));
    }
    check_sql(rule, "stroke offset", &s.offset, "/offset")?;
    if let Some(v) = s.offset.constant()
        && !v.is_finite()
    {
        return Err(StyleValidationProblem::invalid(
            rule,
            "/offset",
            format!("stroke offset must be a finite number, got {v}"),
        ));
    }
    if s.smooth > MAX_SMOOTH {
        return Err(StyleValidationProblem::invalid(
            rule,
            "/smooth",
            format!("stroke smooth must be 0 to {MAX_SMOOTH}, got {}", s.smooth),
        ));
    }
    if let Some(arrows) = &s.arrows
        && !(arrows.size.is_finite() && arrows.size > 0.0)
    {
        return Err(StyleValidationProblem::invalid(
            rule,
            "/arrows/size",
            format!("arrow size must be a positive number, got {}", arrows.size),
        ));
    }
    Ok(())
}

/// A semantic style problem, with its field's RFC 6901 pointer.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid style: {message}")]
pub struct StyleValidationProblem {
    pub path: String,
    pub message: String,
}

impl StyleValidationProblem {
    fn invalid(rule: &str, path: impl Into<String>, message: impl fmt::Display) -> Self {
        Self {
            path: path.into(),
            message: format!("rule “{rule}”: {message}"),
        }
    }

    fn at(mut self, prefix: &str) -> Self {
        self.path.insert_str(0, prefix);
        self
    }
}

/// Why a style could not be parsed or applied.
#[derive(Debug, thiserror::Error)]
pub enum StyleError {
    #[error("invalid style JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("invalid style: {0}")]
    Invalid(String),
}

/// The fill colour, stroke colour and stroke width of a style's first rule:
/// the part of a style the app's sidebar inspector and `carto style set
/// --fill/--stroke/--width` edit. Read with [`VectorStyle::simple_style`],
/// where `None` means the rule has no such property; written with
/// [`VectorStyle::set_simple_style`], where `None` leaves it unchanged.
///
/// Serialized as `{"fill", "stroke", "width"}` (colours as `#rrggbb[aa]`,
/// `null` where absent), as `style.simple.get` returns it.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize)]
pub struct SimpleStyle {
    pub fill: Option<Color>,
    pub stroke: Option<Color>,
    /// Points, like [`StrokeSymbol::width`].
    #[serde(rename = "width")]
    pub stroke_width: Option<f64>,
}

/// The size, colour and halo width of a style's first rule's first label
/// layer (#731): the layer-wide label settings `label.simple.get/set` and
/// `carto label style` edit. Read with [`VectorStyle::simple_label`];
/// written with [`VectorStyle::set_simple_label`], where `None` leaves a
/// value unchanged.
///
/// Serialized as `{"size", "color", "halo_width"}` (size and halo width in
/// points, colour as `#rrggbb[aa]`, `halo_width` `null` without a halo).
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize)]
pub struct SimpleLabel {
    /// Font size in points.
    pub size: Option<f64>,
    pub color: Option<Color>,
    /// Points the halo reaches beyond the glyphs.
    pub halo_width: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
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
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Symbol {
    pub layers: Vec<SymbolLayer>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SymbolLayer {
    Fill(FillSymbol),
    Hatch(HatchSymbol),
    /// Erase earlier marks in the current compositing group.
    Knockout(KnockoutSymbol),
    Pattern(PatternSymbol),
    Stroke(StrokeSymbol),
    Marker(MarkerSymbol),
    /// An SVG file from the package's assets, drawn as a marker.
    SvgMarker(SvgMarkerSymbol),
    /// Text for each feature, placed by the label engine in one pass over
    /// all layers after their symbols are drawn, wherever this layer sits
    /// in the stack.
    Label(LabelSymbol),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KnockoutSymbol {
    /// Width across the outline in physical points. Zero erases a polygon's interior.
    pub width_pt: Expr<f64>,
    /// Gaussian feather in physical points (sigma = feather_pt / 2).
    #[serde(default)]
    pub feather_pt: f64,
}

impl KnockoutSymbol {
    /// Zero selects the polygon interior. A positive band must remain
    /// positive and finite at the precision of the display list.
    pub fn drawing_width(width: f64) -> Option<f32> {
        let drawn = width as f32;
        (width == 0.0 || (drawn > 0.0 && drawn.is_finite())).then_some(drawn)
    }

    pub(crate) fn validate(&self, rule: &str) -> Result<(), StyleValidationProblem> {
        check_length(rule, "knockout width", &self.width_pt, "/width_pt")?;
        if self
            .width_pt
            .constant()
            .is_some_and(|width| Self::drawing_width(*width).is_none())
        {
            return Err(StyleValidationProblem::invalid(
                rule,
                "/width_pt",
                "knockout width is outside the supported drawing range",
            ));
        }
        if !self.feather_pt.is_finite() || !(0.0..=144.).contains(&self.feather_pt) {
            return Err(StyleValidationProblem::invalid(
                rule,
                "/feather_pt",
                "knockout feather must be 0–144 points",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FillSymbol {
    /// The fill colour; with a [`gradient`](Self::gradient), what a stop
    /// whose SQL gives no usable colour takes instead, and what a feature is
    /// filled with where the gradient cannot be drawn.
    pub color: Expr<Color>,
    /// Fill with a gradient across each feature instead of `color`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gradient: Option<GradientSpec>,
}

impl FillSymbol {
    /// A solid fill.
    pub fn solid(color: impl Into<Expr<Color>>) -> Self {
        FillSymbol {
            color: color.into(),
            gradient: None,
        }
    }
}

/// Parallel lines in page points, clipped to each polygon (including its holes).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct HatchSymbol {
    pub color: Expr<Color>,
    pub width: Expr<f64>,
    pub spacing: f64,
    /// Degrees counterclockwise from horizontal in page coordinates.
    pub angle_deg: f64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cross: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<Expr<Color>>,
}

impl HatchSymbol {
    fn validate(&self, rule: &str) -> Result<(), StyleValidationProblem> {
        check_sql(rule, "hatch color", &self.color, "/color")?;
        check_length(rule, "hatch width", &self.width, "/width")?;
        if !self.spacing.is_finite() || self.spacing <= 0.0 {
            return Err(StyleValidationProblem::invalid(
                rule,
                "/spacing",
                "hatch spacing must be positive and finite",
            ));
        }
        if !self.angle_deg.is_finite() {
            return Err(StyleValidationProblem::invalid(
                rule,
                "/angle_deg",
                "hatch angle must be finite",
            ));
        }
        if let Some(background) = &self.background {
            check_sql(rule, "hatch background", background, "/background")?;
        }
        Ok(())
    }
}

/// An asset tiled from the page origin, seamlessly across adjacent polygons.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PatternSymbol {
    pub asset: String,
    #[serde(default = "one")]
    pub scale: f64,
    #[serde(default = "one")]
    pub opacity: f64,
}

fn one() -> f64 {
    1.0
}

impl PatternSymbol {
    fn validate(&self, rule: &str) -> Result<(), StyleValidationProblem> {
        if !crate::assets::is_plain_name(&self.asset) {
            return Err(StyleValidationProblem::invalid(
                rule,
                "/asset",
                "pattern asset must be a plain file name",
            ));
        }
        if !self.scale.is_finite() || self.scale <= 0.0 {
            return Err(StyleValidationProblem::invalid(
                rule,
                "/scale",
                "pattern scale must be positive and finite",
            ));
        }
        if !(0.0..=1.0).contains(&self.opacity) {
            return Err(StyleValidationProblem::invalid(
                rule,
                "/opacity",
                "pattern opacity must be between 0 and 1",
            ));
        }
        Ok(())
    }
}

/// A line along a line feature or a polygon's outline (and a marker's
/// outline, which uses only its colour, width, dashes, cap and join).
///
/// Before it is drawn the line is smoothed (`smooth`), moved sideways
/// (`offset`), and shortened for its arrow heads (`arrows`), in that order,
/// in points at the output size; dashes follow the result. None of this
/// moves a feature's labels or a polygon's fill.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct StrokeSymbol {
    /// The line colour; with a [`gradient`](Self::gradient), the fallback
    /// as for [`FillSymbol::color`].
    pub color: Expr<Color>,
    /// Width in points (1/72 in) at the output size.
    pub width: Expr<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dash: Option<Vec<f64>>,
    /// Paint the line with a gradient across each feature instead of
    /// `color`. Not on a marker's outline.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gradient: Option<GradientSpec>,
    /// How open ends (and dashes) end: `"butt"`, `"round"` (the default) or
    /// `"square"`.
    #[serde(default, skip_serializing_if = "is_default")]
    pub cap: LineCap,
    /// How corners are drawn: `"miter"`, `"round"` (the default) or
    /// `"bevel"`.
    #[serde(default, skip_serializing_if = "is_default")]
    pub join: LineJoin,
    /// Distance in points to draw the line beside the feature's: positive to
    /// the left of the line's direction, negative to the right; for a
    /// polygon's outline, to the left of each ring as stored. A constant or
    /// SQL. Two strokes with offsets of opposite sign draw a parallel pair.
    #[serde(default = "zero_expr", skip_serializing_if = "is_zero_expr")]
    pub offset: Expr<f64>,
    /// Iterations of Chaikin's corner cutting, 0 (the default) to 4: each
    /// rounds every corner a little more. The line's ends stay put.
    #[serde(default, skip_serializing_if = "is_default")]
    #[schemars(range(max = 4))]
    pub smooth: u8,
    /// Arrow heads at a line's start and/or end. Polygon outlines and marker
    /// outlines get none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arrows: Option<Arrows>,
}

impl Default for StrokeSymbol {
    /// A solid black 1 pt line.
    fn default() -> Self {
        StrokeSymbol {
            color: Color::BLACK.into(),
            width: 1.0.into(),
            dash: None,
            gradient: None,
            cap: LineCap::default(),
            join: LineJoin::default(),
            offset: zero_expr(),
            smooth: 0,
            arrows: None,
        }
    }
}

/// Most [`StrokeSymbol::smooth`] iterations: each doubles a line's
/// vertices.
pub const MAX_SMOOTH: u8 = 4;

/// Arrow heads on a stroke: a triangle `size × width` long and as wide at
/// its base, its tip where the line ends. A filled head takes its length
/// off the line; an open one leaves the line running into its tip. A head
/// is never longer than the line (or half of it, with one at each end).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Arrows {
    /// A head at the line's first point.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub start: bool,
    /// A head at the line's last point.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub end: bool,
    /// The head's length as a multiple of the stroke's width (default 4).
    #[serde(
        default = "Arrows::default_size",
        skip_serializing_if = "Arrows::is_default_size"
    )]
    pub size: f64,
    /// `true` (the default) fills the head with the stroke's colour; `false`
    /// draws its two sides as lines, like the stroke.
    #[serde(default = "default_true", skip_serializing_if = "Clone::clone")]
    pub closed: bool,
}

impl Arrows {
    pub const DEFAULT_SIZE: f64 = 4.0;

    fn default_size() -> f64 {
        Self::DEFAULT_SIZE
    }

    fn is_default_size(size: &f64) -> bool {
        *size == Self::DEFAULT_SIZE
    }
}

impl Default for Arrows {
    /// A filled head at the end.
    fn default() -> Self {
        Arrows {
            start: false,
            end: true,
            size: Self::DEFAULT_SIZE,
            closed: true,
        }
    }
}

fn is_default<T: Default + PartialEq>(v: &T) -> bool {
    *v == T::default()
}

fn zero_expr() -> Expr<f64> {
    Expr::Constant(0.0)
}

fn is_zero_expr(e: &Expr<f64>) -> bool {
    e.constant() == Some(&0.0)
}

/// A colour gradient across each feature's bounding box, for a fill or a
/// stroke: `{"kind": {"type": "linear", "angle_deg": 90}, "stops":
/// [{"offset": 0, "color": "#bbdefb"}, {"offset": 1, "color": "#1e88e5"}]}`.
/// Stop colours are constants or SQL like any colour.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct GradientSpec {
    pub kind: GradientShape,
    /// 2 to [`GradientSpec::MAX_STOPS`] stops, offsets ascending in 0..1.
    pub stops: Vec<StopSpec>,
}

impl GradientSpec {
    /// The most stops a gradient takes.
    pub const MAX_STOPS: usize = 8;

    fn validate(&self, rule: &str, what: &str) -> Result<(), StyleValidationProblem> {
        let n = self.stops.len();
        if !(2..=Self::MAX_STOPS).contains(&n) {
            return Err(StyleValidationProblem::invalid(
                rule,
                "/stops",
                format!(
                    "{what} gradient needs 2 to {} stops, got {n}",
                    Self::MAX_STOPS
                ),
            ));
        }
        if let GradientShape::Linear { angle_deg } = self.kind
            && !angle_deg.is_finite()
        {
            return Err(StyleValidationProblem::invalid(
                rule,
                "/kind/angle_deg",
                format!("{what} gradient angle must be a finite number, got {angle_deg}"),
            ));
        }
        let mut previous = 0.0;
        for (i, stop) in self.stops.iter().enumerate() {
            let offset = stop.offset;
            if !(0.0..=1.0).contains(&offset) {
                return Err(StyleValidationProblem::invalid(
                    rule,
                    format!("/stops/{i}/offset"),
                    format!(
                        "{what} gradient stop {} offset must be 0 to 1, got {offset}",
                        i + 1
                    ),
                ));
            }
            if offset < previous {
                return Err(StyleValidationProblem::invalid(
                    rule,
                    format!("/stops/{i}/offset"),
                    format!(
                        "{what} gradient stop offsets must ascend: stop {} at {offset} \
                         comes after {previous}",
                        i + 1
                    ),
                ));
            }
            previous = offset;
            check_sql(
                rule,
                &format!("{what} gradient stop {} color", i + 1),
                &stop.color,
                &format!("/stops/{i}/color"),
            )?;
        }
        Ok(())
    }
}

/// The shape of a [`GradientSpec`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum GradientShape {
    /// Along a line through the feature's bounding box: `angle_deg` 0 runs
    /// left to right, 90 bottom to top, 180 right to left. The box is
    /// treated as a square, so the angle is exact on square boxes and
    /// follows the box's diagonal otherwise (as SVG's
    /// `objectBoundingBox`).
    Linear {
        #[serde(default)]
        angle_deg: f64,
    },
    /// From the bounding box's centre (offset 0) out to its sides (offset
    /// 1), an ellipse in a box that is not square.
    Radial,
}

/// One colour of a [`GradientSpec`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct StopSpec {
    /// Where the colour sits along the gradient, 0 to 1.
    pub offset: f64,
    pub color: Expr<Color>,
}

/// A shape drawn at points, and on lines and polygons where its
/// [`placement`](Self::placement) puts it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct MarkerSymbol {
    pub shape: MarkerShape,
    /// Diameter in points: the shape is inscribed in a circle this wide (a
    /// bar is this long).
    pub size: Expr<f64>,
    pub fill: Expr<Color>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke: Option<StrokeSymbol>,
    /// Rotation in degrees clockwise about the marker's centre, a constant
    /// or SQL such as `{"sql": "BEARING"}`. With an aligned interval
    /// placement it adds to the line's direction.
    #[serde(
        default = "MarkerSymbol::default_rotation",
        skip_serializing_if = "MarkerSymbol::is_default_rotation"
    )]
    pub rotation: Expr<f64>,
    /// Where on the feature markers go.
    #[serde(default, skip_serializing_if = "MarkerPlacement::is_default")]
    pub placement: MarkerPlacement,
    /// Points beside a line or polygon ring, positive to its left. Applied
    /// after smoothing and before marker placement, like a stroke's offset.
    #[serde(default = "zero_expr", skip_serializing_if = "is_zero_expr")]
    pub offset: Expr<f64>,
    /// Chaikin iterations (0–4) before placing markers along lines or rings.
    #[serde(default, skip_serializing_if = "is_default")]
    #[schemars(range(max = 4))]
    pub smooth: u8,
}

impl MarkerSymbol {
    /// An unrotated marker at each point, with no outline.
    pub fn new(shape: MarkerShape, size: Expr<f64>, fill: Expr<Color>) -> Self {
        MarkerSymbol {
            shape,
            size,
            fill,
            stroke: None,
            rotation: Self::default_rotation(),
            placement: MarkerPlacement::Point,
            offset: zero_expr(),
            smooth: 0,
        }
    }

    fn default_rotation() -> Expr<f64> {
        Expr::Constant(0.0)
    }

    fn is_default_rotation(rotation: &Expr<f64>) -> bool {
        rotation.constant() == Some(&0.0)
    }

    fn validate(&self, rule: &str) -> Result<(), StyleValidationProblem> {
        check_length(rule, "marker size", &self.size, "/size")?;
        check_sql(rule, "marker fill", &self.fill, "/fill")?;
        if let Some(s) = &self.stroke {
            check_stroke(rule, s).map_err(|e| e.at("/stroke"))?;
            if s.gradient.is_some() {
                return Err(StyleValidationProblem::invalid(
                    rule,
                    "/stroke/gradient",
                    "a marker's stroke takes no gradient",
                ));
            }
        }
        check_rotation(rule, &self.rotation)?;
        check_marker_reshape(rule, &self.offset, self.smooth)?;
        self.placement
            .validate(rule)
            .map_err(|e| e.at("/placement"))
    }
}

fn check_marker_reshape(
    rule: &str,
    offset: &Expr<f64>,
    smooth: u8,
) -> Result<(), StyleValidationProblem> {
    check_sql(rule, "marker offset", offset, "/offset")?;
    if offset.constant().is_some_and(|v| !v.is_finite()) {
        return Err(StyleValidationProblem::invalid(
            rule,
            "/offset",
            "marker offset must be finite",
        ));
    }
    if smooth > MAX_SMOOTH {
        return Err(StyleValidationProblem::invalid(
            rule,
            "/smooth",
            format!("marker smooth must be 0 to {MAX_SMOOTH}"),
        ));
    }
    Ok(())
}

fn check_rotation(rule: &str, rotation: &Expr<f64>) -> Result<(), StyleValidationProblem> {
    check_sql(rule, "marker rotation", rotation, "/rotation")?;
    if let Some(r) = rotation.constant()
        && !r.is_finite()
    {
        return Err(StyleValidationProblem::invalid(
            rule,
            "/rotation",
            format!("marker rotation must be a number, got {r}"),
        ));
    }
    Ok(())
}

/// An SVG file from the package's `assets/`, drawn as a marker wherever its
/// [`placement`](Self::placement) puts it, like a [`MarkerSymbol`]:
/// `{"type": "svg_marker", "asset": "pin.svg", "size": 14}`. The file's
/// paths keep their colours unless [`fill`](Self::fill) or
/// [`stroke`](Self::stroke) recolour them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SvgMarkerSymbol {
    /// The asset's name in the package, a plain file name such as
    /// `pin.svg` (`carto asset add`).
    pub asset: String,
    /// The longer side of the SVG's canvas in points; the other keeps the
    /// file's aspect ratio.
    pub size: Expr<f64>,
    /// Rotation in degrees clockwise about the centre of the SVG's canvas,
    /// a constant or SQL. With an aligned interval placement it adds to the
    /// line's direction.
    #[serde(
        default = "MarkerSymbol::default_rotation",
        skip_serializing_if = "MarkerSymbol::is_default_rotation"
    )]
    pub rotation: Expr<f64>,
    /// Where on the feature markers go.
    #[serde(default, skip_serializing_if = "MarkerPlacement::is_default")]
    pub placement: MarkerPlacement,
    /// Points beside a line or polygon ring, positive to its left. Applied
    /// after smoothing and before marker placement, like a stroke's offset.
    #[serde(default = "zero_expr", skip_serializing_if = "is_zero_expr")]
    pub offset: Expr<f64>,
    /// Chaikin iterations (0–4) before placing markers along lines or rings.
    #[serde(default, skip_serializing_if = "is_default")]
    #[schemars(range(max = 4))]
    pub smooth: u8,

    /// Recolour every filled path of the SVG with this colour (each keeps
    /// its own opacity); `None` keeps the file's colours.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill: Option<Expr<Color>>,
    /// Recolour every stroked path's outline, likewise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke: Option<Expr<Color>>,
}

impl SvgMarkerSymbol {
    /// An unrotated `asset` `size` points across at each point, in the
    /// file's colours.
    pub fn new(asset: impl Into<String>, size: Expr<f64>) -> Self {
        SvgMarkerSymbol {
            asset: asset.into(),
            size,
            rotation: MarkerSymbol::default_rotation(),
            placement: MarkerPlacement::Point,
            offset: zero_expr(),
            smooth: 0,
            fill: None,
            stroke: None,
        }
    }

    fn validate(&self, rule: &str) -> Result<(), StyleValidationProblem> {
        if !crate::assets::is_plain_name(&self.asset) {
            return Err(StyleValidationProblem::invalid(
                rule,
                "/asset",
                format!(
                    "SVG marker asset “{}” must be the plain file name of an asset in the \
                     package, such as “pin.svg”",
                    self.asset
                ),
            ));
        }
        check_length(rule, "SVG marker size", &self.size, "/size")?;
        check_rotation(rule, &self.rotation)?;
        if let Some(fill) = &self.fill {
            check_sql(rule, "SVG marker fill", fill, "/fill")?;
        }
        if let Some(stroke) = &self.stroke {
            check_sql(rule, "SVG marker stroke", stroke, "/stroke")?;
        }
        check_marker_reshape(rule, &self.offset, self.smooth)?;
        self.placement
            .validate(rule)
            .map_err(|e| e.at("/placement"))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MarkerShape {
    Circle,
    Square,
    Triangle,
    /// A square standing on a corner.
    Diamond,
    /// A plus sign.
    Cross,
    /// A diagonal cross.
    X,
    /// A five-pointed star.
    Star,
    /// A rectangle `size` long and `size / 4` wide, lying across the line
    /// when aligned to it: railway ticks, hatching-like effects.
    Bar,
}

/// Where a marker symbol layer puts its markers on a feature.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum MarkerPlacement {
    /// One marker per point; a line is marked at its midpoint, a polygon at
    /// the pole of inaccessibility of its largest part.
    #[default]
    Point,
    /// A marker at every vertex of lines and polygon rings (a point: at the
    /// point).
    Vertices,
    /// Markers along lines and polygon rings at a fixed distance, at least
    /// one per part (a point: at the point).
    Interval {
        /// Distance between markers along the line, in points.
        spacing: f64,
        /// Turn each marker to the line's direction (added to `rotation`).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        align: bool,
        /// Distance along the line of the first marker, in points.
        #[serde(default, skip_serializing_if = "MarkerPlacement::is_zero")]
        offset: f64,
    },
}

impl MarkerPlacement {
    fn is_default(&self) -> bool {
        *self == MarkerPlacement::Point
    }

    fn validate(&self, rule: &str) -> Result<(), StyleValidationProblem> {
        if let MarkerPlacement::Interval {
            spacing, offset, ..
        } = *self
        {
            if !(spacing.is_finite() && spacing > 0.0) {
                return Err(StyleValidationProblem::invalid(
                    rule,
                    "/spacing",
                    format!("marker spacing must be a positive number, got {spacing}"),
                ));
            }
            if !(offset.is_finite() && offset >= 0.0) {
                return Err(StyleValidationProblem::invalid(
                    rule,
                    "/offset",
                    format!("marker offset must be a non-negative number, got {offset}"),
                ));
            }
        }
        Ok(())
    }

    fn is_zero(v: &f64) -> bool {
        *v == 0.0
    }
}

/// Original, fitted vector backplates for straight labels. The label owns
/// the text, halo, position and collision box, including all the artwork.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LabelShield {
    Road,
    Trail,
    Callout,
}

/// Text for each feature (PLAN §3.3). Labels are not drawn with the rest
/// of the symbol: every label of every layer goes through one placement
/// pass after the layers are drawn, which keeps them from overlapping each
/// other and the map's markers, and drops those that do not fit. Sizes and
/// distances are in points.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LabelSymbol {
    /// A fitted vector shield. Absent for ordinary labels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shield: Option<LabelShield>,
    /// Keep the lowest visible feature ID per exact name in this label class.
    /// Hand edits take precedence and are never suppressed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub suppress_duplicates: bool,
    /// The text: a constant, or SQL such as `NAME` or
    /// `NAME || ' ' || round(POP_MAX / 1e6, 1) || ' M'`. A feature whose text
    /// is `NULL` or blank gets no label.
    pub text: Expr<String>,
    /// Font size in points.
    #[serde(default = "LabelSymbol::default_size")]
    pub size: Expr<f64>,
    #[serde(default = "LabelSymbol::default_color")]
    pub color: Expr<Color>,
    #[serde(default, skip_serializing_if = "LabelFont::is_default")]
    pub font: LabelFont,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub halo: Option<LabelHalo>,
    /// Where labels go. `None` follows the geometry: next to points, along
    /// lines, inside polygons.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement: Option<Placement>,
    /// Labels with a higher priority are placed first, across all layers;
    /// e.g. `POP_MAX` so that larger cities win. Ties go to the layer drawn
    /// first, then to the feature read first.
    #[serde(default = "LabelSymbol::default_priority")]
    pub priority: Expr<f64>,
}

impl LabelSymbol {
    fn default_size() -> Expr<f64> {
        Expr::Constant(10.0)
    }

    fn default_color() -> Expr<Color> {
        Expr::Constant(Color::BLACK)
    }

    fn default_priority() -> Expr<f64> {
        Expr::Constant(0.0)
    }

    /// A label of `text` with the defaults: 10 pt black text in the system
    /// font, no halo, placed by geometry, priority 0.
    pub fn new(text: Expr<String>) -> Self {
        LabelSymbol {
            shield: None,
            suppress_duplicates: false,
            text,
            size: Self::default_size(),
            color: Self::default_color(),
            font: LabelFont::default(),
            halo: None,
            placement: None,
            priority: Self::default_priority(),
        }
    }

    fn validate(&self, rule: &str) -> Result<(), StyleValidationProblem> {
        check_sql(rule, "label text", &self.text, "/text")?;
        check_length(rule, "label size", &self.size, "/size")?;
        check_sql(rule, "label color", &self.color, "/color")?;
        check_sql(rule, "label priority", &self.priority, "/priority")?;
        if let Some(p) = self.priority.constant()
            && !p.is_finite()
        {
            return Err(StyleValidationProblem::invalid(
                rule,
                "/priority",
                format!("label priority must be a number, got {p}"),
            ));
        }
        if !(1..=1000).contains(&self.font.weight) {
            return Err(StyleValidationProblem::invalid(
                rule,
                "/font/weight",
                format!("font weight must be 1 to 1000, got {}", self.font.weight),
            ));
        }
        if self
            .font
            .family
            .as_deref()
            .is_some_and(|f| f.trim().is_empty())
        {
            return Err(StyleValidationProblem::invalid(
                rule,
                "/font/family",
                "font family is empty",
            ));
        }
        let distance = |what: &str, path: &str, v: f64| {
            if v.is_finite() && v >= 0.0 {
                Ok(())
            } else {
                Err(StyleValidationProblem::invalid(
                    rule,
                    path,
                    format!("{what} must be a non-negative number, got {v}"),
                ))
            }
        };
        if let Some(halo) = &self.halo {
            check_sql(rule, "halo color", &halo.color, "/halo/color")?;
            check_length(rule, "halo width", &halo.width, "/halo/width")?;
        }
        match self.placement {
            Some(Placement::Point {
                offset,
                leader,
                leader_width,
                ..
            }) => {
                distance("label offset", "/placement/offset", offset)?;
                if let Some(leader) = leader {
                    distance("leader length", "/placement/leader", leader)?;
                }
                distance("leader width", "/placement/leader_width", leader_width)?;
            }
            Some(Placement::Line {
                repeat: Some(repeat),
                ..
            }) => distance("label repeat", "/placement/repeat", repeat)?,
            Some(Placement::Line { repeat: None, .. } | Placement::Polygon { .. }) | None => {}
        }
        Ok(())
    }
}

/// The typeface of a label: any installed family, variable fonts included.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct LabelFont {
    /// Family name as the system knows it ("Helvetica", "Avenir Next");
    /// `None`, or a family that is not installed, uses the system font.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub family: Option<String>,
    /// CSS weight, 1–1000: 400 regular, 700 bold.
    #[schemars(range(min = 1, max = 1000))]
    pub weight: u16,
    pub italic: bool,
}

impl Default for LabelFont {
    fn default() -> Self {
        LabelFont {
            family: None,
            weight: 400,
            italic: false,
        }
    }
}

impl LabelFont {
    fn is_default(&self) -> bool {
        *self == LabelFont::default()
    }
}

/// An outline around the glyphs that lifts them off the map. Its colour
/// and width are constants or SQL, like the label's own.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LabelHalo {
    pub color: Expr<Color>,
    /// How far it reaches beyond the glyphs, in points. Zero draws none.
    #[serde(default = "LabelHalo::default_width")]
    pub width: Expr<f64>,
}

impl LabelHalo {
    /// The width of a halo that does not say, and of one whose width SQL
    /// gives nothing usable for a feature.
    pub const DEFAULT_WIDTH: f64 = 1.0;

    fn default_width() -> Expr<f64> {
        Expr::Constant(Self::DEFAULT_WIDTH)
    }

    /// A constant halo.
    pub fn new(color: Color, width: f64) -> Self {
        LabelHalo {
            color: color.into(),
            width: width.into(),
        }
    }
}

/// Where a label goes relative to its feature. Lines and polygons given
/// point placement are labelled around their middle (a line's midpoint, a
/// polygon's pole of inaccessibility); points given line or polygon
/// placement get point labels.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Placement {
    /// In one of eight positions around the point, in order of preference:
    /// north-east, north-west, south-east, south-west, east, west, north,
    /// south.
    Point {
        /// Gap in points between the marker (or the point, without one) and
        /// the text.
        #[serde(default = "Placement::default_offset")]
        offset: f64,
        /// Leader length in points: when no position next to the point is
        /// free, the label may sit this much farther out, joined to the
        /// point by a thin line.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        leader: Option<f64>,
        /// Colour of the leader lines; `None` draws them in the text's
        /// colour.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        leader_color: Option<Color>,
        /// Width of the leader lines in points; other labels keep clear of
        /// a band at least this wide around them.
        #[serde(
            default = "Placement::default_leader_width",
            skip_serializing_if = "Placement::is_default_leader_width"
        )]
        leader_width: f64,
    },
    /// Along the line, curved with it, avoiding sharp bends.
    Line {
        /// Distance between repeated labels in points; `None` labels each
        /// line once, near its middle. Labels repeat at most once per their
        /// own width, however small the distance.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        repeat: Option<f64>,
        /// Keep text reading left to right whichever way the line runs.
        #[serde(default = "Placement::default_upright")]
        upright: bool,
    },
    /// Inside the polygon, centred on its pole of inaccessibility (the
    /// interior point farthest from the edges), in its largest part.
    Polygon {
        /// Run the text along the shape of a polygon at least twice as long
        /// as it is wide (by the spread of its area along and across its
        /// principal axis): curved along the centreline of its largest
        /// part, when the text fits there without bending too sharply; else
        /// straight along its longest chord through the pole, up to 60°
        /// from horizontal; else at the pole. A more compact polygon has no
        /// direction to follow and is labelled at its pole.
        #[serde(default)]
        follow_shape: bool,
    },
}

impl Placement {
    /// The width of leader lines that do not say, in points.
    pub const DEFAULT_LEADER_WIDTH: f64 = 0.75;

    /// Point placement with the defaults: 2 points from the marker, no
    /// leaders.
    pub fn point() -> Self {
        Placement::Point {
            offset: Self::default_offset(),
            leader: None,
            leader_color: None,
            leader_width: Self::DEFAULT_LEADER_WIDTH,
        }
    }

    fn default_offset() -> f64 {
        2.0
    }

    fn default_leader_width() -> f64 {
        Self::DEFAULT_LEADER_WIDTH
    }

    fn is_default_leader_width(width: &f64) -> bool {
        *width == Self::DEFAULT_LEADER_WIDTH
    }

    fn default_upright() -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn town_labels() -> VectorStyle {
        VectorStyle::from_json(
            r##"{"rules":[{"name":"towns","symbol":{"layers":[
                {"type":"marker","shape":"circle","size":4,"fill":"#333333"},
                {"type":"label","text":{"sql":"name"},"size":9,"color":"#222222",
                 "halo":{"color":"#ffffffcc","width":1.2},"placement":{"type":"point"},"priority":{"sql":"pop"}}]}}]}"##,
        )
        .unwrap()
    }

    #[test]
    fn simple_label_reads_the_first_label_layer() {
        let simple = town_labels().simple_label().unwrap();
        assert_eq!(simple.size, Some(9.0));
        assert_eq!(simple.color, Some(Color::from_hex("#222222").unwrap()));
        assert_eq!(simple.halo_width, Some(1.2));
        assert_eq!(
            serde_json::to_value(simple).unwrap(),
            serde_json::json!({"size": 9.0, "color": "#222222", "halo_width": 1.2})
        );
    }

    #[test]
    fn simple_label_is_none_without_a_label_layer_or_with_sql_size() {
        assert_eq!(VectorStyle::default_point().simple_label(), None);
        let mut sql = town_labels();
        let SymbolLayer::Label(label) = &mut sql.rules[0].symbol.layers[1] else {
            panic!("label layer")
        };
        label.size = Expr::Sql {
            sql: "pop / 1000".into(),
        };
        assert_eq!(sql.simple_label(), None);
        let mut no_halo = town_labels();
        let SymbolLayer::Label(label) = &mut no_halo.rules[0].symbol.layers[1] else {
            panic!("label layer")
        };
        label.halo = None;
        assert_eq!(no_halo.simple_label().unwrap().halo_width, None);
    }

    #[test]
    fn set_simple_label_rewrites_size_and_colour_constants_and_keeps_text_halo_placement() {
        let before = town_labels();
        let mut style = before.clone();
        style
            .set_simple_label(&SimpleLabel {
                size: Some(12.0),
                ..SimpleLabel::default()
            })
            .unwrap();
        let (SymbolLayer::Label(old), SymbolLayer::Label(new)) = (
            &before.rules[0].symbol.layers[1],
            &style.rules[0].symbol.layers[1],
        ) else {
            panic!("label layers")
        };
        assert_eq!(new.size, Expr::Constant(12.0));
        assert_eq!(new.color, old.color);
        assert_eq!(new.text, old.text);
        assert_eq!(new.halo, old.halo);
        assert_eq!(new.placement, old.placement);
        assert_eq!(new.priority, old.priority);
        assert_eq!(
            style.rules[0].symbol.layers[0],
            before.rules[0].symbol.layers[0]
        );
        style
            .set_simple_label(&SimpleLabel {
                color: Some(Color::from_hex("#1d4e89").unwrap()),
                halo_width: Some(2.0),
                ..SimpleLabel::default()
            })
            .unwrap();
        let simple = style.simple_label().unwrap();
        assert_eq!(simple.size, Some(12.0));
        assert_eq!(simple.color, Some(Color::from_hex("#1d4e89").unwrap()));
        assert_eq!(simple.halo_width, Some(2.0));
        let mut sql = before.clone();
        let SymbolLayer::Label(label) = &mut sql.rules[0].symbol.layers[1] else {
            panic!("label layer")
        };
        label.size = Expr::Sql { sql: "pop".into() };
        sql.set_simple_label(&SimpleLabel {
            size: Some(11.0),
            ..SimpleLabel::default()
        })
        .unwrap();
        assert_eq!(sql.simple_label().unwrap().size, Some(11.0));
    }

    #[test]
    fn set_simple_label_refuses_a_rule_without_a_label() {
        let mut style = VectorStyle::default_point();
        let before = style.clone();
        assert!(
            style
                .set_simple_label(&SimpleLabel {
                    size: Some(12.0),
                    ..SimpleLabel::default()
                })
                .is_err()
        );
        assert_eq!(style, before);
    }

    #[test]
    fn hatch_pattern_validation_and_round_trip() {
        let json = r##"{"rules":[{"name":"fills","symbol":{"layers":[
            {"type":"hatch","color":{"sql":"'#555'"},"width":0.5,"spacing":4,"angle_deg":45,"cross":true,"background":"#fff"},
            {"type":"pattern","asset":"sand.png"}]}}]}"##;
        let style = VectorStyle::from_json(json).unwrap();
        assert_eq!(
            VectorStyle::from_json(&style.to_json().unwrap()).unwrap(),
            style
        );
        let SymbolLayer::Pattern(p) = &style.rules[0].symbol.layers[1] else {
            panic!()
        };
        assert_eq!((p.scale, p.opacity), (1.0, 1.0));
        for (from, to) in [
            ("\"spacing\":4", "\"spacing\":0"),
            ("\"width\":0.5", "\"width\":-1"),
            ("sand.png", "../sand.png"),
        ] {
            assert!(VectorStyle::from_json(&json.replace(from, to)).is_err());
        }
        for field in ["scale", "opacity"] {
            let mut invalid = style.clone();
            let SymbolLayer::Pattern(p) = &mut invalid.rules[0].symbol.layers[1] else {
                panic!()
            };
            if field == "scale" {
                p.scale = 0.0
            } else {
                p.opacity = f64::NAN
            }
            assert!(invalid.validate().is_err());
        }
    }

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

    /// An SVG marker names its asset; rotation, placement and the
    /// recolouring are optional and left out of the JSON when unset, and
    /// it validates its asset name and size.
    #[test]
    fn svg_markers_parse_round_trip_and_validate() {
        let style = |layer: serde_json::Value| {
            serde_json::json!({"rules": [{"name": "p", "symbol": {"layers": [layer]}}]}).to_string()
        };
        let parsed = VectorStyle::from_json(&style(serde_json::json!(
            {"type": "svg_marker", "asset": "pin.svg", "size": 14, "fill": "#e53935"}
        )))
        .unwrap();
        let SymbolLayer::SvgMarker(m) = &parsed.rules[0].symbol.layers[0] else {
            panic!("not an SVG marker: {parsed:?}");
        };
        assert_eq!(
            *m,
            SvgMarkerSymbol {
                fill: Some(Color::rgb(0xe5, 0x39, 0x35).into()),
                ..SvgMarkerSymbol::new("pin.svg", 14.0.into())
            }
        );
        let json = serde_json::to_value(&parsed.rules[0].symbol.layers[0]).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"type": "svg_marker", "asset": "pin.svg", "size": 14.0, "fill": "#e53935"})
        );

        let full = SymbolLayer::SvgMarker(SvgMarkerSymbol {
            rotation: Expr::Sql {
                sql: "bearing".into(),
            },
            placement: MarkerPlacement::Interval {
                spacing: 20.0,
                align: true,
                offset: 0.0,
            },
            stroke: Some(Expr::Sql {
                sql: "'#000'".into(),
            }),
            ..SvgMarkerSymbol::new("arrow.svg", 8.0.into())
        });
        let back: SymbolLayer =
            serde_json::from_str(&serde_json::to_string(&full).unwrap()).unwrap();
        assert_eq!(back, full);

        for (layer, message) in [
            (
                serde_json::json!({"type": "svg_marker", "asset": "../pin.svg", "size": 4}),
                "plain file name",
            ),
            (
                serde_json::json!({"type": "svg_marker", "asset": "", "size": 4}),
                "plain file name",
            ),
            (
                serde_json::json!({"type": "svg_marker", "asset": "pin.svg", "size": -1}),
                "SVG marker size must be a non-negative number",
            ),
            (
                serde_json::json!({"type": "svg_marker", "asset": "pin.svg", "size": 4,
                    "fill": {"sql": " "}}),
                "SVG marker fill has an empty SQL expression",
            ),
            (
                serde_json::json!({"type": "svg_marker", "asset": "pin.svg", "size": 4,
                    "placement": {"type": "interval", "spacing": 0}}),
                "marker spacing must be a positive number",
            ),
        ] {
            let e = VectorStyle::from_json(&style(layer.clone())).unwrap_err();
            assert!(e.to_string().contains(message), "{layer}: {e}");
        }
        // Missing the asset is a parse error.
        assert!(
            VectorStyle::from_json(&style(serde_json::json!({"type": "svg_marker", "size": 4})))
                .is_err()
        );
    }

    /// Every shape, rotation and placement parses and round-trips; the
    /// defaults (no rotation, point placement) are left out of the JSON and
    /// a marker that does not say gets them.
    #[test]
    fn markers_take_shapes_rotation_and_placement() {
        let marker = |json: serde_json::Value| -> MarkerSymbol {
            let mut layer = json;
            layer["type"] = "marker".into();
            match serde_json::from_value(layer).unwrap() {
                SymbolLayer::Marker(m) => m,
                other => panic!("not a marker: {other:?}"),
            }
        };
        let plain = marker(serde_json::json!({"shape": "circle", "size": 4, "fill": "#000"}));
        assert_eq!(plain.rotation, Expr::Constant(0.0));
        assert_eq!(plain.placement, MarkerPlacement::Point);
        let json = serde_json::to_value(SymbolLayer::Marker(plain)).unwrap();
        assert!(json.get("rotation").is_none() && json.get("placement").is_none());

        for (name, shape) in [
            ("circle", MarkerShape::Circle),
            ("square", MarkerShape::Square),
            ("triangle", MarkerShape::Triangle),
            ("diamond", MarkerShape::Diamond),
            ("cross", MarkerShape::Cross),
            ("x", MarkerShape::X),
            ("star", MarkerShape::Star),
            ("bar", MarkerShape::Bar),
        ] {
            let m = marker(serde_json::json!({"shape": name, "size": 4, "fill": "#000"}));
            assert_eq!(m.shape, shape);
        }

        let rail = r##"{"rules":[{"name":"rail","symbol":{"layers":[
            {"type":"marker","shape":"bar","size":5,"fill":"#37474f",
             "rotation":{"sql":"BEARING"},
             "placement":{"type":"interval","spacing":12,"align":true}},
            {"type":"marker","shape":"x","size":3,"fill":"#000","rotation":45,
             "placement":{"type":"vertices"}}]}}]}"##;
        let style = VectorStyle::from_json(rail).unwrap();
        let SymbolLayer::Marker(bar) = &style.rules[0].symbol.layers[0] else {
            panic!("a marker");
        };
        assert_eq!(bar.rotation.sql(), Some("BEARING"));
        assert_eq!(
            bar.placement,
            MarkerPlacement::Interval {
                spacing: 12.0,
                align: true,
                offset: 0.0
            }
        );
        assert_eq!(
            VectorStyle::from_json(&style.to_json().unwrap()).unwrap(),
            style
        );
        let json = style.to_json().unwrap();
        assert!(
            !json.contains("offset"),
            "a zero offset is left out: {json}"
        );

        let bad = |layer: &str| {
            let json = format!(r#"{{"rules":[{{"name":"r","symbol":{{"layers":[{layer}]}}}}]}}"#);
            VectorStyle::from_json(&json).unwrap_err().to_string()
        };
        let m = r##""type":"marker","shape":"star","size":4,"fill":"#000""##;
        assert!(
            bad(&format!(
                r#"{{{m},"placement":{{"type":"interval","spacing":0}}}}"#
            ))
            .contains("marker spacing must be a positive number, got 0")
        );
        assert!(
            bad(&format!(
                r#"{{{m},"placement":{{"type":"interval","spacing":5,"offset":-1}}}}"#
            ))
            .contains("marker offset")
        );
        assert!(bad(&format!(r#"{{{m},"rotation":{{"sql":""}}}}"#)).contains("empty SQL"));
        assert!(
            bad(&format!(r#"{{{m},"placement":{{"type":"interval"}}}}"#))
                .starts_with("invalid style JSON"),
            "an interval needs its spacing"
        );
        let mut nan = MarkerSymbol::new(MarkerShape::Star, 4.0.into(), Color::BLACK.into());
        nan.rotation = f64::NAN.into();
        assert!(
            nan.validate("r")
                .unwrap_err()
                .to_string()
                .contains("marker rotation must be a number")
        );
    }

    #[test]
    fn marker_reshaping_defaults_round_trip_and_validate() {
        for kind in ["marker", "svg_marker"] {
            let mut layer = serde_json::json!({"type": kind, "size": 4});
            if kind == "marker" {
                layer["shape"] = "bar".into();
                layer["fill"] = "#000".into();
            } else {
                layer["asset"] = "bar.svg".into();
            }
            let style = |layer| {
                VectorStyle::from_json(
                    &serde_json::json!({
                        "rules": [{"name": "rail", "symbol": {"layers": [layer]}}]
                    })
                    .to_string(),
                )
            };
            let defaults = style(layer.clone()).unwrap().to_json().unwrap();
            assert!(!defaults.contains("offset") && !defaults.contains("smooth"));
            for offset in [serde_json::json!(-3), serde_json::json!({"sql": "-width"})] {
                layer["offset"] = offset;
                layer["smooth"] = 2.into();
                let parsed = style(layer.clone()).unwrap();
                assert_eq!(
                    VectorStyle::from_json(&parsed.to_json().unwrap()).unwrap(),
                    parsed
                );
            }
            layer["smooth"] = 5.into();
            assert!(
                style(layer.clone())
                    .unwrap_err()
                    .to_string()
                    .contains("marker smooth")
            );
            layer["smooth"] = 0.into();
            layer["offset"] = serde_json::json!({"sql": " "});
            assert!(style(layer).unwrap_err().to_string().contains("empty SQL"));
        }
        let mut marker = MarkerSymbol::new(MarkerShape::Bar, 4.0.into(), Color::BLACK.into());
        marker.offset = f64::NAN.into();
        assert!(
            marker
                .validate("rail")
                .unwrap_err()
                .to_string()
                .contains("finite")
        );
        let mut svg = SvgMarkerSymbol::new("bar.svg", 4.0.into());
        svg.offset = f64::INFINITY.into();
        assert!(
            svg.validate("rail")
                .unwrap_err()
                .to_string()
                .contains("finite")
        );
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
            gradient: None,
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
            gradient: None,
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

    /// A marker and a label for populated places, with everything a label
    /// can say.
    const PLACES_LABEL: &str = r##"{"rules": [{"name": "places", "symbol": {"layers": [
        {"type": "marker", "shape": "circle", "size": 4, "fill": "#333333"},
        {"type": "label", "text": {"sql": "NAME"}, "size": 11, "color": "#222222",
         "font": {"family": "Helvetica", "weight": 600},
         "halo": {"color": "#ffffff", "width": 1.5},
         "placement": {"type": "point", "offset": 3, "leader": 12},
         "priority": {"sql": "POP_MAX"}}]}}]}"##;

    #[test]
    fn label_layers_parse_validate_and_round_trip() {
        let style = VectorStyle::from_json(PLACES_LABEL).unwrap();
        let SymbolLayer::Label(label) = &style.rules[0].symbol.layers[1] else {
            panic!("a label layer");
        };
        assert_eq!(label.text.sql(), Some("NAME"));
        assert_eq!(label.size, Expr::Constant(11.0));
        assert_eq!(label.color, Expr::Constant(Color::rgb(0x22, 0x22, 0x22)));
        assert_eq!(
            label.font,
            LabelFont {
                family: Some("Helvetica".into()),
                weight: 600,
                italic: false
            }
        );
        assert_eq!(label.halo, Some(LabelHalo::new(Color::WHITE, 1.5)));
        assert_eq!(
            label.placement,
            Some(Placement::Point {
                offset: 3.0,
                leader: Some(12.0),
                leader_color: None,
                leader_width: Placement::DEFAULT_LEADER_WIDTH,
            })
        );
        assert_eq!(label.priority.sql(), Some("POP_MAX"));
        assert!(style.obstacle.is_off());
        let json = style.to_json().unwrap();
        assert_eq!(VectorStyle::from_json(&json).unwrap(), style);
        // Written as before: constants bare, the default leader left out.
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        let label_json = &value["rules"][0]["symbol"]["layers"][1];
        assert_eq!(
            label_json["halo"],
            serde_json::json!({"color": "#ffffff", "width": 1.5})
        );
        assert_eq!(
            label_json["placement"],
            serde_json::json!({"type": "point", "offset": 3.0, "leader": 12.0})
        );
        // The simple style is the marker's; the label is not part of it.
        let simple = style.simple_style().unwrap();
        assert_eq!(simple.fill, Some(Color::rgb(0x33, 0x33, 0x33)));
    }

    /// The halo takes SQL like the label's other properties (#106); leader
    /// lines take a colour and width of their own.
    #[test]
    fn halos_take_sql_and_leaders_a_style() {
        let style = VectorStyle::from_json(
            r##"{"rules": [{"name": "r", "symbol": {"layers": [
                {"type": "label", "text": {"sql": "NAME"},
                 "halo": {"color": {"sql": "CASE WHEN CAPITAL THEN '#fff59d' ELSE '#ffffff' END"},
                          "width": {"sql": "POP_MAX / 1e7"}},
                 "placement": {"type": "point", "leader": 20, "leader_color": "#90a4ae",
                               "leader_width": 1.5}}]}}]}"##,
        )
        .unwrap();
        let SymbolLayer::Label(label) = &style.rules[0].symbol.layers[0] else {
            panic!("a label layer");
        };
        let halo = label.halo.as_ref().unwrap();
        assert!(halo.color.sql().unwrap().starts_with("CASE WHEN CAPITAL"));
        assert_eq!(halo.width.sql(), Some("POP_MAX / 1e7"));
        assert_eq!(
            label.placement,
            Some(Placement::Point {
                offset: 2.0,
                leader: Some(20.0),
                leader_color: Some(Color::rgb(0x90, 0xa4, 0xae)),
                leader_width: 1.5,
            })
        );
        assert_eq!(
            VectorStyle::from_json(&style.to_json().unwrap()).unwrap(),
            style
        );
        // A halo without a width is 1 point wide.
        let halo: LabelHalo = serde_json::from_str(r##"{"color": "#000"}"##).unwrap();
        assert_eq!(halo, LabelHalo::new(Color::BLACK, LabelHalo::DEFAULT_WIDTH));
        let point: Placement = serde_json::from_str(r#"{"type": "point"}"#).unwrap();
        assert_eq!(point, Placement::point());
    }

    /// `obstacle` is `true` (fills and strokes), `"outline"` (strokes
    /// only) or `false`, the default, which is left out of the JSON.
    #[test]
    fn obstacles_block_fills_or_only_outlines() {
        let parse = |value: &str| {
            VectorStyle::from_json(&format!(r#"{{"rules": [], "obstacle": {value}}}"#))
                .map(|s| s.obstacle)
        };
        assert_eq!(parse("true").unwrap(), LabelObstacle::Full);
        assert_eq!(parse(r#""outline""#).unwrap(), LabelObstacle::Outline);
        assert_eq!(parse("false").unwrap(), LabelObstacle::Off);
        for bad in [r#""fill""#, "1", "null"] {
            let error = parse(bad).unwrap_err().to_string();
            assert!(
                error.starts_with("invalid style JSON") && error.contains("outline"),
                "{bad}: {error}"
            );
        }
        let full = LabelObstacle::Full;
        let outline = LabelObstacle::Outline;
        assert!(full.blocks_fills() && full.blocks_strokes());
        assert!(!outline.blocks_fills() && outline.blocks_strokes());
        assert!(!LabelObstacle::Off.blocks_strokes());
        for obstacle in [LabelObstacle::Off, full, outline] {
            let style = VectorStyle {
                obstacle,
                ..VectorStyle::default_polygon()
            };
            let json = style.to_json().unwrap();
            assert_eq!(VectorStyle::from_json(&json).unwrap(), style);
            let value: serde_json::Value = serde_json::from_str(&json).unwrap();
            let expected = match obstacle {
                LabelObstacle::Off => serde_json::Value::Null,
                LabelObstacle::Full => true.into(),
                LabelObstacle::Outline => "outline".into(),
            };
            assert_eq!(value["obstacle"], expected);
        }
    }

    /// Generalization is on unless a style says `"generalize": false`, which
    /// is the only way it is written.
    #[test]
    fn generalization_is_on_by_default_and_written_only_when_off() {
        assert!(VectorStyle::default().generalize);
        assert!(VectorStyle::default_polygon().generalize);
        let style = VectorStyle::from_json(r#"{"rules": []}"#).unwrap();
        assert!(style.generalize);
        let json = VectorStyle::default_line().to_json().unwrap();
        assert!(!json.contains("generalize"), "{json}");
        let off = VectorStyle {
            generalize: false,
            ..VectorStyle::default_line()
        };
        let json = off.to_json().unwrap();
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["generalize"], false);
        assert_eq!(VectorStyle::from_json(&json).unwrap(), off);
    }

    #[test]
    fn label_defaults_are_left_out_of_the_json() {
        let style = VectorStyle::from_json(
            r#"{"rules": [{"name": "r", "symbol": {"layers": [
                {"type": "label", "text": "Atlantic Ocean"}]}}], "obstacle": true}"#,
        )
        .unwrap();
        assert_eq!(style.obstacle, LabelObstacle::Full);
        let SymbolLayer::Label(label) = &style.rules[0].symbol.layers[0] else {
            panic!("a label layer");
        };
        assert_eq!(
            *label,
            LabelSymbol::new(Expr::Constant("Atlantic Ocean".into()))
        );
        let json: serde_json::Value = serde_json::from_str(&style.to_json().unwrap()).unwrap();
        assert_eq!(
            json["rules"][0]["symbol"]["layers"][0],
            serde_json::json!({"type": "label", "text": "Atlantic Ocean", "size": 10.0,
                "color": "#000000", "priority": 0.0})
        );
        assert_eq!(json["obstacle"], true);
        // Placement variants and their defaults.
        let line: Placement = serde_json::from_str(r#"{"type": "line"}"#).unwrap();
        assert_eq!(
            line,
            Placement::Line {
                repeat: None,
                upright: true
            }
        );
        let polygon: Placement = serde_json::from_str(r#"{"type": "polygon"}"#).unwrap();
        assert_eq!(
            polygon,
            Placement::Polygon {
                follow_shape: false
            }
        );
        // A style without the flag serializes as before.
        let plain = VectorStyle::default_polygon().to_json().unwrap();
        assert!(!plain.contains("obstacle"), "{plain}");
    }

    /// Caps, joins, offsets, smoothing and arrows parse, keep their
    /// defaults out of the JSON, round trip, and are validated (#210).
    #[test]
    fn stroke_shapes_parse_validate_and_round_trip() {
        let layer = |json: &str| {
            let style = VectorStyle::from_json(&format!(
                r#"{{"rules": [{{"name": "r", "symbol": {{"layers": [{json}]}}}}]}}"#
            ))?;
            let SymbolLayer::Stroke(s) = style.rules[0].symbol.layers[0].clone() else {
                panic!("a stroke");
            };
            let back = serde_json::to_value(&s).unwrap();
            Ok::<_, StyleError>((s, back))
        };
        // Defaults: nothing new is written.
        let (plain, json) =
            layer(r##"{"type": "stroke", "color": "#000000", "width": 1}"##).unwrap();
        assert_eq!(plain, StrokeSymbol::default());
        assert_eq!(json, serde_json::json!({"color": "#000000", "width": 1.0}));
        assert!(
            !VectorStyle::default_line()
                .to_json()
                .unwrap()
                .contains("offset")
        );
        // Everything set.
        let (s, json) = layer(
            r##"{"type": "stroke", "color": "#1565c0", "width": 1.2, "cap": "butt",
                 "join": "bevel", "offset": -1.5, "smooth": 2,
                 "arrows": {"end": true}}"##,
        )
        .unwrap();
        assert_eq!(s.cap, LineCap::Butt);
        assert_eq!(s.join, LineJoin::Bevel);
        assert_eq!(s.offset, Expr::Constant(-1.5));
        assert_eq!(s.smooth, 2);
        assert_eq!(s.arrows, Some(Arrows::default()));
        assert_eq!(
            json,
            serde_json::json!({"color": "#1565c0", "width": 1.2, "cap": "butt", "join": "bevel",
                "offset": -1.5, "smooth": 2, "arrows": {"end": true}})
        );
        let (open, json) = layer(
            r##"{"type": "stroke", "color": "#000000", "width": 1, "offset": {"sql": "lanes"},
                 "arrows": {"start": true, "size": 6, "closed": false}}"##,
        )
        .unwrap();
        assert_eq!(open.offset.sql(), Some("lanes"));
        assert_eq!(
            json["arrows"],
            serde_json::json!({"start": true, "size": 6.0, "closed": false})
        );
        // Validation.
        let bad = |json: &str| layer(json).unwrap_err().to_string();
        assert_eq!(
            bad(r##"{"type": "stroke", "color": "#000000", "width": 1, "smooth": 5}"##),
            "invalid style: rule “r”: stroke smooth must be 0 to 4, got 5"
        );
        assert_eq!(
            bad(r##"{"type": "stroke", "color": "#000000", "width": 1, "arrows": {"size": 0}}"##),
            "invalid style: rule “r”: arrow size must be a positive number, got 0"
        );
        assert!(
            bad(r##"{"type": "stroke", "color": "#000000", "width": 1, "offset": {"sql": ""}}"##)
                .contains("stroke offset has an empty SQL expression")
        );
        assert!(
            bad(r##"{"type": "stroke", "color": "#000000", "width": 1, "cap": "flat"}"##)
                .starts_with("invalid style JSON")
        );
        // Not finite: only reachable from Rust, JSON has no infinity.
        let mut style = VectorStyle::default_line();
        if let SymbolLayer::Stroke(s) = &mut style.rules[0].symbol.layers[0] {
            s.offset = Expr::Constant(f64::NAN);
        }
        assert!(
            style
                .validate()
                .unwrap_err()
                .to_string()
                .contains("stroke offset must be a finite number")
        );
    }

    #[test]
    fn invalid_labels_are_rejected() {
        let bad = |layer: &str| {
            let json =
                format!(r#"{{"rules": [{{"name": "r", "symbol": {{"layers": [{layer}]}}}}]}}"#);
            VectorStyle::from_json(&json).unwrap_err().to_string()
        };
        assert!(bad(r#"{"type": "label"}"#).starts_with("invalid style JSON"));
        for (layer, message) in [
            (r#"{"type": "label", "text": {"sql": " "}}"#, "label text"),
            (
                r#"{"type": "label", "text": "x", "size": -1}"#,
                "label size",
            ),
            (
                r#"{"type": "label", "text": "x", "font": {"weight": 0}}"#,
                "font weight",
            ),
            (
                r#"{"type": "label", "text": "x", "font": {"family": ""}}"#,
                "font family",
            ),
            (
                r##"{"type": "label", "text": "x", "halo": {"color": "#fff", "width": -2}}"##,
                "halo width",
            ),
            (
                r#"{"type": "label", "text": "x", "halo": {"color": {"sql": ""}}}"#,
                "halo color",
            ),
            (
                r##"{"type": "label", "text": "x", "halo": {"color": "#fff", "width": {"sql": " "}}}"##,
                "halo width",
            ),
            (
                r#"{"type": "label", "text": "x", "placement": {"type": "point", "offset": -1}}"#,
                "label offset",
            ),
            (
                r#"{"type": "label", "text": "x", "placement": {"type": "point", "leader_width": -1}}"#,
                "leader width",
            ),
            (
                r#"{"type": "label", "text": "x", "placement": {"type": "line", "repeat": -5}}"#,
                "label repeat",
            ),
        ] {
            let error = bad(layer);
            assert!(
                error.starts_with("invalid style: rule “r”: ") && error.contains(message),
                "{layer}: {error}"
            );
        }
        assert!(
            bad(r#"{"type": "label", "text": "x", "placement": {"type": "spiral"}}"#)
                .starts_with("invalid style JSON")
        );
    }

    /// The issue's lakes style: a vertical gradient from light to dark
    /// blue over a fallback colour.
    const LAKES: &str = r##"{"rules":[{"name":"l","symbol":{"layers":[{"type":"fill","color":"#90caf9","gradient":{"kind":{"type":"linear","angle_deg":90},"stops":[{"offset":0,"color":"#bbdefb"},{"offset":1,"color":"#1e88e5"}]}}]}}]}"##;

    #[test]
    fn gradients_parse_validate_and_round_trip() {
        let style = VectorStyle::from_json(LAKES).unwrap();
        let SymbolLayer::Fill(fill) = &style.rules[0].symbol.layers[0] else {
            panic!("a fill: {style:?}");
        };
        assert_eq!(fill.color, Color::rgb(0x90, 0xca, 0xf9).into());
        let gradient = fill.gradient.as_ref().unwrap();
        assert_eq!(gradient.kind, GradientShape::Linear { angle_deg: 90.0 });
        assert_eq!(
            gradient.stops,
            [
                StopSpec {
                    offset: 0.0,
                    color: Color::rgb(0xbb, 0xde, 0xfb).into()
                },
                StopSpec {
                    offset: 1.0,
                    color: Color::rgb(0x1e, 0x88, 0xe5).into()
                },
            ]
        );
        let json = style.to_json().unwrap();
        assert_eq!(VectorStyle::from_json(&json).unwrap(), style);

        // A radial stroke with a stop colour from SQL; the angle of a
        // linear gradient defaults to 0.
        let stroke = r##"{"rules":[{"name":"s","symbol":{"layers":[
            {"type":"stroke","color":"#000","width":2,"gradient":{"kind":{"type":"radial"},
             "stops":[{"offset":0,"color":{"sql":"CASE WHEN n > 1 THEN '#fff' END"}},
                      {"offset":0.5,"color":"#888"},{"offset":0.5,"color":"#000"}]}},
            {"type":"fill","color":"#fff","gradient":{"kind":{"type":"linear"},
             "stops":[{"offset":0,"color":"#fff"},{"offset":1,"color":"#000"}]}}]}}]}"##;
        let style = VectorStyle::from_json(stroke).unwrap();
        let [SymbolLayer::Stroke(s), SymbolLayer::Fill(f)] = &style.rules[0].symbol.layers[..]
        else {
            panic!("a stroke and a fill: {style:?}");
        };
        let g = s.gradient.as_ref().unwrap();
        assert_eq!(g.kind, GradientShape::Radial);
        assert!(g.stops[0].color.sql().is_some());
        let linear = f.gradient.as_ref().unwrap();
        assert_eq!(linear.kind, GradientShape::Linear { angle_deg: 0.0 });
        assert_eq!(
            VectorStyle::from_json(&style.to_json().unwrap()).unwrap(),
            style
        );

        // Without a gradient nothing is written.
        let plain = VectorStyle::default_polygon().to_json().unwrap();
        assert!(!plain.contains("gradient"), "{plain}");
    }

    #[test]
    fn invalid_gradients_are_rejected() {
        let stops = |offsets: &[f64]| {
            offsets
                .iter()
                .map(|o| format!(r##"{{"offset": {o}, "color": "#fff"}}"##))
                .collect::<Vec<_>>()
                .join(",")
        };
        let bad = |layer: &str| {
            let json =
                format!(r#"{{"rules": [{{"name": "r", "symbol": {{"layers": [{layer}]}}}}]}}"#);
            VectorStyle::from_json(&json).unwrap_err().to_string()
        };
        let fill = |gradient: &str| {
            format!(r##"{{"type": "fill", "color": "#000", "gradient": {gradient}}}"##)
        };
        let linear = |stops: &str| {
            fill(&format!(
                r#"{{"kind": {{"type": "linear", "angle_deg": 90}}, "stops": [{stops}]}}"#
            ))
        };
        for (layer, message) in [
            (
                linear(&stops(&[0.0])),
                "fill gradient needs 2 to 8 stops, got 1",
            ),
            (
                linear(&stops(&[0.0, 0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8])),
                "got 9",
            ),
            (linear(&stops(&[0.0, 1.5])), "stop 2 offset must be 0 to 1"),
            (linear(&stops(&[-0.1, 1.0])), "stop 1 offset must be 0 to 1"),
            (
                linear(&stops(&[0.0, 0.6, 0.4])),
                "offsets must ascend: stop 3 at 0.4 comes after 0.6",
            ),
            (
                linear(r##"{"offset": 0, "color": "#fff"}, {"offset": 1, "color": {"sql": " "}}"##),
                "fill gradient stop 2 color has an empty SQL expression",
            ),
            (
                format!(
                    r##"{{"type": "stroke", "color": "#000", "width": 1, "gradient": {{"kind": {{"type": "radial"}}, "stops": [{}]}}}}"##,
                    stops(&[0.5])
                ),
                "stroke gradient needs 2 to 8 stops",
            ),
            (
                format!(
                    r##"{{"type": "marker", "shape": "circle", "size": 4, "fill": "#fff", "stroke": {{"color": "#000", "width": 1, "gradient": {{"kind": {{"type": "radial"}}, "stops": [{}]}}}}}}"##,
                    stops(&[0.0, 1.0])
                ),
                "a marker's stroke takes no gradient",
            ),
        ] {
            let error = bad(&layer);
            assert!(
                error.starts_with("invalid style: rule “r”: ") && error.contains(message),
                "{layer}: {error}"
            );
        }
        assert!(
            bad(&fill(r#"{"kind": {"type": "conic"}, "stops": []}"#))
                .starts_with("invalid style JSON")
        );

        // JSON has no infinity; a style built in code can.
        let mut style = VectorStyle::from_json(LAKES).unwrap();
        if let SymbolLayer::Fill(f) = &mut style.rules[0].symbol.layers[0] {
            f.gradient.as_mut().unwrap().kind = GradientShape::Linear {
                angle_deg: f64::NAN,
            };
        }
        let error = style.validate().unwrap_err().to_string();
        assert!(
            error.contains("fill gradient angle must be a finite number"),
            "{error}"
        );
    }

    #[test]
    fn semantic_validation_paths_preserve_legacy_errors_and_nonfinite_checks() {
        let mut style = VectorStyle::simple(Symbol::default());
        style.rules[0].min_scale = Some(10.0);
        style.rules[0].max_scale = Some(5.0);
        let problem = style.validate_with_path().unwrap_err();
        assert_eq!(problem.path, "/rules/0/min_scale");
        assert!(
            matches!(style.validate(), Err(StyleError::Invalid(message)) if message == problem.message)
        );
        style.rules[0].min_scale = None;
        style.rules[0].max_scale = None;
        style.rules[0].symbol.layers = vec![SymbolLayer::Stroke(StrokeSymbol {
            width: Expr::Constant(f64::NAN),
            ..StrokeSymbol::default()
        })];
        let problem = style.validate_with_path().unwrap_err();
        assert_eq!(problem.path, "/rules/0/symbol/layers/0/width");
        assert!(
            matches!(style.validate(), Err(StyleError::Invalid(message)) if message == problem.message)
        );
    }
}
