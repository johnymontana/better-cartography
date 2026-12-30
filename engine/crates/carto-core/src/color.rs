//! Tagged colour for page artwork (#854): sRGB, CMYK with an optional
//! profile reference, or a named spot ink with a tint and an alternate, and
//! the document's swatches.
//!
//! # JSON
//!
//! A [`ColorValue`] is written as compactly as it can be read back exactly:
//!
//! - sRGB without a profile, the meaning of every hex written before #854,
//!   is the bare string `"#rrggbb"` or `"#rrggbbaa"`, so a project, golden
//!   or eval fixture that only uses sRGB is byte-identical;
//! - sRGB with a profile is `{"model": "rgb", "color": "#…", "profile": "…"}`;
//! - CMYK is `{"model": "cmyk", "c": 100.0, "m": 72.0, "y": 0.0, "k": 6.0}`
//!   (percent, 0 to 100, kept as exact `f64`), with an optional
//!   `"profile"`;
//! - a spot ink is `{"model": "spot", "name": "Reflex Blue", "tint": 100.0,
//!   "alternate": "#001489"}`, the alternate an sRGB or CMYK value, never
//!   another spot.
//!
//! A profile is an opaque reference string here; #860 resolves it with ICC.
//!
//! # Display
//!
//! [`Color::from`] gives the sRGB colour the renderers draw. Until #860
//! adds ICC conversion it is a naive placeholder: CMYK is
//! `round(255 · (1 − c/100) · (1 − k/100))` per channel (likewise m and y)
//! with no profile, and a spot ink shows its alternate mixed toward white by
//! its tint (tint 100 is the alternate exactly). Neither is colour-managed
//! here; PDF prints CMYK as process colour and a spot ink as a Separation
//! (#868).
//!
//! # Swatches
//!
//! A [`Swatch`] names a value in the document (`Project::swatches`). The
//! value always lives in each paint too ([`crate::art::Paint`]); a paint
//! applied from a *global* swatch also records the swatch's id, and editing
//! the swatch rewrites every such paint in the same undo step
//! (`command::SetSwatch`), so a paint and its swatch never silently
//! disagree. A paint applied from a local swatch is a copy. A spot swatch is
//! always global, and spot ink names are unique per document (#67).

use std::collections::HashSet;
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::art::{ArtId, Page, is_valid_name};
use crate::command::PaintSlot;
use crate::project::Project;
use crate::style::Color;

/// The longest profile reference or spot ink name, in bytes.
pub const MAX_COLOR_NAME_BYTES: usize = 256;

/// A colour as artwork paints it: sRGB, CMYK or a named spot ink. See the
/// module documentation for its JSON and for how it is displayed.
#[derive(Debug, Clone, PartialEq)]
pub enum ColorValue {
    /// sRGB, the default; `profile` names an ICC profile (#860).
    Rgb {
        color: Color,
        profile: Option<String>,
    },
    /// Process colour, each ink 0 to 100 percent; `profile` names an ICC
    /// output profile (#860).
    Cmyk {
        c: f64,
        m: f64,
        y: f64,
        k: f64,
        profile: Option<String>,
    },
    /// A named spot ink at `tint` percent (0 to 100), shown as `alternate`
    /// (sRGB or CMYK, never another spot) on screen and printed on its own
    /// plate as a PDF Separation (#868).
    Spot {
        name: String,
        tint: f64,
        alternate: Box<ColorValue>,
    },
}

/// A refused colour value: the field it is in (`"c"`, `"tint"`,
/// `"name"`, `"alternate"`, `"profile"`) and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColorError {
    pub field: &'static str,
    pub message: String,
}

impl ColorError {
    fn new(field: &'static str, message: impl Into<String>) -> ColorError {
        ColorError {
            field,
            message: message.into(),
        }
    }
}

impl fmt::Display for ColorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ColorError {}

fn check_label(field: &'static str, what: &str, text: &str) -> Result<(), ColorError> {
    if text.trim().is_empty()
        || text.len() > MAX_COLOR_NAME_BYTES
        || text.chars().any(char::is_control)
    {
        return Err(ColorError::new(
            field,
            format!("{what} {text:?} must be 1–{MAX_COLOR_NAME_BYTES} bytes of printable text"),
        ));
    }
    Ok(())
}

fn check_percent(field: &'static str, value: f64) -> Result<(), ColorError> {
    if value.is_finite() && (0.0..=100.0).contains(&value) {
        Ok(())
    } else {
        Err(ColorError::new(
            field,
            format!("{field} must be a percentage from 0 to 100, not {value}"),
        ))
    }
}

/// `base` mixed toward white: `amount` 1 keeps it, 0 is white.
fn toward_white(base: u8, amount: f64) -> u8 {
    (255.0 - (255.0 - f64::from(base)) * amount)
        .round()
        .clamp(0.0, 255.0) as u8
}

impl ColorValue {
    /// sRGB without a profile: what a bare hex means.
    pub fn rgb(color: Color) -> ColorValue {
        ColorValue::Rgb {
            color,
            profile: None,
        }
    }

    /// CMYK in percent, without a profile.
    pub fn cmyk(c: f64, m: f64, y: f64, k: f64) -> ColorValue {
        ColorValue::Cmyk {
            c,
            m,
            y,
            k,
            profile: None,
        }
    }

    /// A spot ink at `tint` percent shown as `alternate`.
    pub fn spot(name: impl Into<String>, tint: f64, alternate: ColorValue) -> ColorValue {
        ColorValue::Spot {
            name: name.into(),
            tint,
            alternate: Box::new(alternate),
        }
    }

    /// Whether it is CMYK or a spot ink: a colour PDF prints in CMYK or as
    /// a Separation (#868), which the display list tags its paint with.
    pub fn is_tagged(&self) -> bool {
        !matches!(self, ColorValue::Rgb { .. })
    }

    /// The spot ink's name, for a spot colour.
    pub fn spot_name(&self) -> Option<&str> {
        match self {
            ColorValue::Spot { name, .. } => Some(name),
            _ => None,
        }
    }

    /// Check the value: percentages and the tint finite and 0 to 100, a
    /// spot name and a profile reference 1 to [`MAX_COLOR_NAME_BYTES`]
    /// bytes of printable text, and a spot's alternate an sRGB or CMYK
    /// value that is itself valid.
    pub fn validate(&self) -> Result<(), ColorError> {
        let profile = |p: &Option<String>| match p {
            Some(p) => check_label("profile", "profile reference", p),
            None => Ok(()),
        };
        match self {
            ColorValue::Rgb { profile: p, .. } => profile(p),
            ColorValue::Cmyk {
                c,
                m,
                y,
                k,
                profile: p,
            } => {
                check_percent("c", *c)?;
                check_percent("m", *m)?;
                check_percent("y", *y)?;
                check_percent("k", *k)?;
                profile(p)
            }
            ColorValue::Spot {
                name,
                tint,
                alternate,
            } => {
                check_label("name", "spot ink name", name)?;
                check_percent("tint", *tint)?;
                if let ColorValue::Spot { .. } = **alternate {
                    return Err(ColorError::new(
                        "alternate",
                        format!("spot ink “{name}”: an alternate is sRGB or CMYK, not a spot ink"),
                    ));
                }
                alternate.validate().map_err(|e| {
                    ColorError::new(
                        "alternate",
                        format!("spot ink “{name}” alternate: {}", e.message),
                    )
                })
            }
        }
    }
}

/// How a person reads the value: `#cc3333`, `cmyk(100,72,0,6)` (with
/// `@<profile>` when it has one; sRGB likewise) or `spot “Reflex Blue” 100%`.
impl fmt::Display for ColorValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let profile = |f: &mut fmt::Formatter<'_>, p: &Option<String>| match p {
            Some(p) => write!(f, "@{p}"),
            None => Ok(()),
        };
        match self {
            ColorValue::Rgb { color, profile: p } => {
                f.write_str(&color.to_hex())?;
                profile(f, p)
            }
            ColorValue::Cmyk {
                c,
                m,
                y,
                k,
                profile: p,
            } => {
                write!(f, "cmyk({c},{m},{y},{k})")?;
                profile(f, p)
            }
            ColorValue::Spot { name, tint, .. } => write!(f, "spot “{name}” {tint}%"),
        }
    }
}

impl From<Color> for ColorValue {
    fn from(color: Color) -> ColorValue {
        ColorValue::rgb(color)
    }
}

/// The sRGB colour a renderer draws for `value`: a naive placeholder for
/// CMYK and spot inks until #860 (see the module documentation).
impl From<&ColorValue> for Color {
    fn from(value: &ColorValue) -> Color {
        match value {
            ColorValue::Rgb { color, .. } => *color,
            ColorValue::Cmyk { c, m, y, k, .. } => {
                let ink = |v: f64| (v / 100.0).clamp(0.0, 1.0);
                let channel = |v: f64| (255.0 * (1.0 - ink(v)) * (1.0 - ink(*k))).round() as u8;
                Color::rgb(channel(*c), channel(*m), channel(*y))
            }
            ColorValue::Spot {
                tint, alternate, ..
            } => {
                let base = Color::from(alternate.as_ref());
                let amount = (tint / 100.0).clamp(0.0, 1.0);
                Color::rgba(
                    toward_white(base.r, amount),
                    toward_white(base.g, amount),
                    toward_white(base.b, amount),
                    base.a,
                )
            }
        }
    }
}

/// The object forms of [`ColorValue`], tagged by `"model"`.
#[derive(Serialize, Deserialize)]
#[serde(tag = "model", rename_all = "snake_case", deny_unknown_fields)]
enum Tagged {
    Rgb {
        color: Color,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        profile: Option<String>,
    },
    Cmyk {
        c: f64,
        m: f64,
        y: f64,
        k: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        profile: Option<String>,
    },
    Spot {
        name: String,
        tint: f64,
        alternate: Box<ColorValue>,
    },
}

impl Serialize for ColorValue {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            ColorValue::Rgb {
                color,
                profile: None,
            } => color.serialize(serializer),
            ColorValue::Rgb {
                color,
                profile: Some(p),
            } => Tagged::Rgb {
                color: *color,
                profile: Some(p.clone()),
            }
            .serialize(serializer),
            ColorValue::Cmyk {
                c,
                m,
                y,
                k,
                profile,
            } => Tagged::Cmyk {
                c: *c,
                m: *m,
                y: *y,
                k: *k,
                profile: profile.clone(),
            }
            .serialize(serializer),
            ColorValue::Spot {
                name,
                tint,
                alternate,
            } => Tagged::Spot {
                name: name.clone(),
                tint: *tint,
                alternate: alternate.clone(),
            }
            .serialize(serializer),
        }
    }
}

impl From<Tagged> for ColorValue {
    fn from(tagged: Tagged) -> ColorValue {
        match tagged {
            Tagged::Rgb { color, profile } => ColorValue::Rgb { color, profile },
            Tagged::Cmyk {
                c,
                m,
                y,
                k,
                profile,
            } => ColorValue::Cmyk {
                c,
                m,
                y,
                k,
                profile,
            },
            Tagged::Spot {
                name,
                tint,
                alternate,
            } => ColorValue::Spot {
                name,
                tint,
                alternate,
            },
        }
    }
}

/// A colour value from JSON already read: a hex string or a tagged object.
fn color_value_from(value: Value) -> Result<ColorValue, String> {
    match value {
        Value::String(s) => Color::from_hex(&s)
            .map(ColorValue::rgb)
            .map_err(|e| e.to_string()),
        Value::Object(_) => serde_json::from_value::<Tagged>(value)
            .map(ColorValue::from)
            .map_err(|e| e.to_string()),
        other => Err(format!(
            "a colour is a hex string or an object with a \"model\", not {other}"
        )),
    }
}

impl<'de> Deserialize<'de> for ColorValue {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        color_value_from(Value::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}

/// `^#rrggbb(aa)?$`: the hex forms written (a read also takes `#rgb`).
const HEX_PATTERN: &str = "^#[0-9a-fA-F]{6}([0-9a-fA-F]{2})?$";

fn hex_branch() -> Value {
    json!({
        "description": "sRGB without a profile: #rrggbb or #rrggbbaa.",
        "type": "string",
        "pattern": HEX_PATTERN,
    })
}

fn profile_schema() -> Value {
    json!({
        "description": "An ICC profile reference, resolved by #860.",
        "type": "string",
        "minLength": 1,
        "maxLength": MAX_COLOR_NAME_BYTES,
    })
}

fn percent(what: &str) -> Value {
    json!({
        "description": format!("{what}, in percent."),
        "type": "number",
        "minimum": 0,
        "maximum": 100,
    })
}

fn rgb_branch() -> Value {
    json!({
        "description": "sRGB with a profile reference.",
        "type": "object",
        "properties": {
            "model": {"type": "string", "const": "rgb"},
            "color": {"type": "string", "pattern": HEX_PATTERN},
            "profile": profile_schema(),
        },
        "additionalProperties": false,
        "required": ["model", "color"],
    })
}

fn cmyk_branch() -> Value {
    json!({
        "description": "CMYK, each ink 0 to 100 percent, kept exactly.",
        "type": "object",
        "properties": {
            "model": {"type": "string", "const": "cmyk"},
            "c": percent("Cyan"),
            "m": percent("Magenta"),
            "y": percent("Yellow"),
            "k": percent("Black"),
            "profile": profile_schema(),
        },
        "additionalProperties": false,
        "required": ["model", "c", "m", "y", "k"],
    })
}

fn spot_branch() -> Value {
    json!({
        "description": "A named spot ink at a tint, shown as its alternate on screen and printed as a PDF Separation (#868).",
        "type": "object",
        "properties": {
            "model": {"type": "string", "const": "spot"},
            "name": {
                "description": "The ink's name, unique per document among swatches (\"Reflex Blue\").",
                "type": "string",
                "minLength": 1,
                "maxLength": MAX_COLOR_NAME_BYTES,
            },
            "tint": percent("The tint"),
            "alternate": {
                "description": "The sRGB or CMYK colour the ink is shown as.",
                "anyOf": [hex_branch(), rgb_branch(), cmyk_branch()],
            },
        },
        "additionalProperties": false,
        "required": ["model", "name", "tint", "alternate"],
    })
}

fn schema_of(value: Value) -> schemars::Schema {
    schemars::Schema::try_from(value).expect("a colour schema is an object")
}

impl schemars::JsonSchema for ColorValue {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "ColorValue".into()
    }

    /// The hex string first: a generated example takes the first branch.
    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schema_of(json!({
            "description": "A tagged colour: a bare #rrggbb(aa) hex is sRGB; otherwise an object whose \"model\" is rgb (with a profile), cmyk or spot.",
            "anyOf": [hex_branch(), rgb_branch(), cmyk_branch(), spot_branch()],
        }))
    }
}

/// A document swatch's stable identity.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    schemars::JsonSchema,
)]
#[serde(transparent)]
pub struct SwatchId(pub Uuid);

impl SwatchId {
    pub fn new() -> Self {
        SwatchId(Uuid::new_v4())
    }
}

impl Default for SwatchId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for SwatchId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl FromStr for SwatchId {
    type Err = uuid::Error;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Uuid::parse_str(s).map(SwatchId)
    }
}

/// A named colour of the document. A paint applied from a `global` swatch
/// stays linked to it: editing the swatch rewrites the paint. A spot
/// swatch is always global.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Swatch {
    pub id: SwatchId,
    pub name: String,
    pub value: ColorValue,
    pub global: bool,
}

/// How a fill or stroke is given: a colour value, or a swatch whose value
/// it takes (linked when the swatch is global). JSON: a hex string, a
/// [`ColorValue`] object, or `{"swatch": "<uuid>"}`.
#[derive(Debug, Clone, PartialEq)]
pub enum PaintRef {
    Value(ColorValue),
    Swatch { swatch: SwatchId },
}

impl From<Color> for PaintRef {
    fn from(color: Color) -> PaintRef {
        PaintRef::Value(ColorValue::rgb(color))
    }
}

impl From<ColorValue> for PaintRef {
    fn from(value: ColorValue) -> PaintRef {
        PaintRef::Value(value)
    }
}

impl Serialize for PaintRef {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            PaintRef::Value(value) => value.serialize(serializer),
            PaintRef::Swatch { swatch } => {
                #[derive(Serialize)]
                struct Link {
                    swatch: SwatchId,
                }
                Link { swatch: *swatch }.serialize(serializer)
            }
        }
    }
}

impl<'de> Deserialize<'de> for PaintRef {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let value = Value::deserialize(deserializer)?;
        match &value {
            Value::String(_) => color_value_from(value)
                .map(PaintRef::Value)
                .map_err(D::Error::custom),
            Value::Object(map) if map.contains_key("swatch") => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Link {
                    swatch: SwatchId,
                }
                serde_json::from_value::<Link>(value)
                    .map(|l| PaintRef::Swatch { swatch: l.swatch })
                    .map_err(D::Error::custom)
            }
            Value::Object(map) if map.contains_key("model") => color_value_from(value)
                .map(PaintRef::Value)
                .map_err(D::Error::custom),
            other => Err(D::Error::custom(format!(
                "a paint is a hex string, a colour object with a \"model\", or \
                 {{\"swatch\": \"<id>\"}}, not {other}"
            ))),
        }
    }
}

impl schemars::JsonSchema for PaintRef {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "PaintRef".into()
    }

    /// The hex string first, then the colour objects, then a swatch link.
    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schema_of(json!({
            "description": "A fill or stroke: a #rrggbb(aa) hex (sRGB), a colour object whose \"model\" is rgb, cmyk or spot, or {\"swatch\": id} to take a document swatch's value (linked when the swatch is global).",
            "anyOf": [
                hex_branch(),
                rgb_branch(),
                cmyk_branch(),
                spot_branch(),
                {
                    "description": "A document swatch, by the id color.swatch.list reports.",
                    "type": "object",
                    "properties": {
                        "swatch": {
                            "type": "string",
                            "pattern": "^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$",
                        },
                    },
                    "additionalProperties": false,
                    "required": ["swatch"],
                },
            ],
        }))
    }
}

/// Check the document's swatches: unique ids, valid names
/// ([`is_valid_name`]) and values, every spot swatch global, and spot ink
/// names unique (#67: one ink, one plate).
pub fn validate_swatches(swatches: &[Swatch]) -> Result<(), String> {
    let mut ids = HashSet::with_capacity(swatches.len());
    let mut inks = HashSet::new();
    for swatch in swatches {
        if !ids.insert(swatch.id) {
            return Err(format!("swatch id {} is used twice", swatch.id));
        }
        if !is_valid_name(&swatch.name) {
            return Err(format!(
                "swatch name {:?} must be 1–{} bytes of printable text",
                swatch.name,
                crate::art::MAX_NAME_BYTES
            ));
        }
        swatch
            .value
            .validate()
            .map_err(|e| format!("swatch “{}”: {}", swatch.name, e.message))?;
        if let Some(ink) = swatch.value.spot_name() {
            if !swatch.global {
                return Err(format!(
                    "swatch “{}” is the spot ink “{ink}”, which is always global",
                    swatch.name
                ));
            }
            if !inks.insert(ink) {
                return Err(format!("spot ink “{ink}” has two swatches"));
            }
        }
    }
    Ok(())
}

pub(crate) fn validate_stop_links(
    paint: &crate::art::Paint,
    name: &str,
    swatches: &[Swatch],
) -> Result<(), String> {
    if let Some(g) = paint.gradient() {
        for stop in &g.stops {
            let Some(id) = stop.swatch else { continue };
            if !swatches
                .iter()
                .any(|s| s.id == id && s.global && s.value == stop.color)
            {
                return Err(format!(
                    "artwork “{}” has a gradient stop that no longer matches global swatch {id}",
                    name
                ));
            }
        }
    }
    Ok(())
}

/// Check that every paint linked to a swatch names one of `swatches` that
/// is global.
pub fn validate_links(pages: &[Page], swatches: &[Swatch]) -> Result<(), String> {
    // Children of groups too (#855).
    for node in pages
        .iter()
        .flat_map(|p| crate::art::group::all_nodes(&p.items))
    {
        for paint in node.appearance.paints() {
            validate_stop_links(paint, &node.name, swatches)?;
            let Some(id) = paint.swatch() else { continue };
            match swatches.iter().find(|s| s.id == id) {
                Some(s) if s.global => {}
                Some(s) => {
                    return Err(format!(
                        "artwork “{}” is linked to swatch “{}”, which is not global",
                        node.name, s.name
                    ));
                }
                None => {
                    return Err(format!(
                        "artwork “{}” is linked to swatch {id}, which does not exist",
                        node.name
                    ));
                }
            }
        }
    }
    Ok(())
}

impl Project {
    /// One description per linked paint slot in document order. Owner and
    /// slot positions distinguish duplicate names and repeated gradient stops.
    pub fn swatch_usage(&self) -> std::collections::BTreeMap<String, Vec<String>> {
        use crate::art::{Appearance, SlotKind, group};
        let mut out = std::collections::BTreeMap::<String, Vec<String>>::new();
        let mut record = |owner: &str, appearance: &Appearance| {
            for (index, slot) in appearance.slots().iter().enumerate() {
                let kind = match slot.kind {
                    SlotKind::Fill => "Fill",
                    SlotKind::Stroke { .. } => "Stroke",
                };
                let mut seen = std::collections::HashSet::new();
                for id in slot.paint.swatch_links().filter(|id| seen.insert(*id)) {
                    out.entry(id.to_string())
                        .or_default()
                        .push(format!("{owner} · {kind} (slot {})", index + 1));
                }
            }
        };
        let pages = self.pages.iter().map(|p| ("Page", &p.name, &p.items));
        let symbols = self.symbols.iter().map(|s| ("Symbol", &s.name, &s.items));
        for (index, (scope, name, items)) in pages.enumerate().chain(symbols.enumerate()) {
            let mut context = format!("{scope} {}", index + 1);
            if !name.is_empty() && name != &context {
                context.push_str(" · ");
                context.push_str(name);
            }
            for (item, node) in group::all_nodes(items).into_iter().enumerate() {
                let owner = format!("{context} · {}. {}", item + 1, node.name);
                record(&owner, &node.appearance);
            }
        }
        for (index, style) in self.graphic_styles.iter().enumerate() {
            record(
                &format!("Graphic style {} · {}", index + 1, style.name),
                &style.appearance,
            );
        }
        out
    }

    pub fn swatch(&self, id: SwatchId) -> Option<&Swatch> {
        self.swatches.iter().find(|s| s.id == id)
    }

    /// The appearance slots, fills and strokes, linked to swatch `id`
    /// (#866: every slot, disabled ones too), in page, item and slot order.
    pub fn paints_linked_to(&self, id: SwatchId) -> Vec<(ArtId, PaintSlot)> {
        let mut out = Vec::new();
        for (art, appearance) in self.resource_nodes().map(|n| (n.id, &n.appearance)).chain(
            self.graphic_styles
                .iter()
                .map(|s| (ArtId(s.id.0), &s.appearance)),
        ) {
            for slot in appearance.slots() {
                if slot.paint.swatch_links().any(|linked| linked == id) {
                    out.push((art, slot.id));
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn navy() -> ColorValue {
        ColorValue::cmyk(100.0, 72.0, 0.0, 6.0)
    }

    fn reflex_blue() -> ColorValue {
        ColorValue::spot(
            "Reflex Blue",
            100.0,
            ColorValue::rgb(Color::rgb(0, 0x14, 0x89)),
        )
    }

    #[test]
    fn a_hex_is_srgb_and_writes_back_as_the_same_string() {
        for hex in ["#cc3333", "#cc333380"] {
            let value: ColorValue = serde_json::from_str(&format!("\"{hex}\"")).unwrap();
            assert!(matches!(value, ColorValue::Rgb { profile: None, .. }));
            assert_eq!(serde_json::to_string(&value).unwrap(), format!("\"{hex}\""));
            assert_eq!(Color::from(&value).to_hex(), hex);
        }
        // `#rgb` reads, and is written in full as a Color always was.
        let short: ColorValue = serde_json::from_str("\"#c33\"").unwrap();
        assert_eq!(serde_json::to_string(&short).unwrap(), "\"#cc3333\"");
    }

    #[test]
    fn cmyk_and_spot_round_trip_exactly() {
        let json = serde_json::to_string(&navy()).unwrap();
        assert_eq!(
            json,
            r#"{"model":"cmyk","c":100.0,"m":72.0,"y":0.0,"k":6.0}"#
        );
        assert_eq!(serde_json::from_str::<ColorValue>(&json).unwrap(), navy());
        // Exact f64, not a rounded print.
        let odd = ColorValue::cmyk(0.1 + 0.2, 33.333_333_333_333_336, 1e-9, 99.999_999);
        let back: ColorValue = serde_json::from_str(&serde_json::to_string(&odd).unwrap()).unwrap();
        assert_eq!(back, odd);
        let json = serde_json::to_string(&reflex_blue()).unwrap();
        assert_eq!(
            json,
            r##"{"model":"spot","name":"Reflex Blue","tint":100.0,"alternate":"#001489"}"##
        );
        assert_eq!(
            serde_json::from_str::<ColorValue>(&json).unwrap(),
            reflex_blue()
        );
        let profiled = ColorValue::Rgb {
            color: Color::rgb(1, 2, 3),
            profile: Some("Display P3".into()),
        };
        let json = serde_json::to_string(&profiled).unwrap();
        assert_eq!(
            json,
            r##"{"model":"rgb","color":"#010203","profile":"Display P3"}"##
        );
        assert_eq!(serde_json::from_str::<ColorValue>(&json).unwrap(), profiled);
    }

    #[test]
    fn values_display_readably() {
        assert_eq!(navy().to_string(), "cmyk(100,72,0,6)");
        assert_eq!(reflex_blue().to_string(), "spot “Reflex Blue” 100%");
        assert_eq!(
            ColorValue::rgb(Color::rgb(0xcc, 0x33, 0x33)).to_string(),
            "#cc3333"
        );
        let profiled = ColorValue::Cmyk {
            c: 12.5,
            m: 0.0,
            y: 0.0,
            k: 0.0,
            profile: Some("ISO Coated v2".into()),
        };
        assert_eq!(profiled.to_string(), "cmyk(12.5,0,0,0)@ISO Coated v2");
    }

    #[test]
    fn unknown_forms_are_refused_when_read() {
        for bad in [
            r#""red""#,
            r#"12"#,
            r#"{"model":"lab","l":50}"#,
            r#"{"model":"cmyk","c":1,"m":1,"y":1}"#,
            r#"{"model":"cmyk","c":1,"m":1,"y":1,"k":1,"extra":true}"#,
        ] {
            assert!(serde_json::from_str::<ColorValue>(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_display_colour_is_the_naive_conversion() {
        assert_eq!(Color::from(&navy()), Color::rgb(0, 67, 240));
        assert_eq!(Color::from(&reflex_blue()), Color::rgb(0, 0x14, 0x89));
        let half = ColorValue::spot("Reflex Blue", 50.0, ColorValue::rgb(Color::rgb(0, 0, 0)));
        assert_eq!(Color::from(&half), Color::rgb(128, 128, 128));
        let none = ColorValue::spot("Reflex Blue", 0.0, navy());
        assert_eq!(Color::from(&none), Color::WHITE);
        assert_eq!(
            Color::from(&ColorValue::cmyk(0.0, 0.0, 0.0, 100.0)),
            Color::BLACK
        );
    }

    #[test]
    fn each_refusal_names_its_field() {
        let field = |v: ColorValue| v.validate().unwrap_err().field;
        assert_eq!(field(ColorValue::cmyk(101.0, 0.0, 0.0, 0.0)), "c");
        assert_eq!(field(ColorValue::cmyk(0.0, -1.0, 0.0, 0.0)), "m");
        assert_eq!(field(ColorValue::cmyk(0.0, 0.0, f64::NAN, 0.0)), "y");
        assert_eq!(field(ColorValue::cmyk(0.0, 0.0, 0.0, f64::INFINITY)), "k");
        assert_eq!(
            field(ColorValue::spot(
                "Ink",
                120.0,
                ColorValue::rgb(Color::BLACK)
            )),
            "tint"
        );
        assert_eq!(
            field(ColorValue::spot(" ", 100.0, ColorValue::rgb(Color::BLACK))),
            "name"
        );
        assert_eq!(
            field(ColorValue::spot("x".repeat(257), 100.0, navy())),
            "name"
        );
        assert_eq!(
            field(ColorValue::spot("A", 100.0, reflex_blue())),
            "alternate"
        );
        assert_eq!(
            field(ColorValue::spot(
                "A",
                100.0,
                ColorValue::cmyk(0.0, 0.0, 0.0, 200.0)
            )),
            "alternate"
        );
        assert_eq!(
            field(ColorValue::Cmyk {
                c: 0.0,
                m: 0.0,
                y: 0.0,
                k: 0.0,
                profile: Some(String::new()),
            }),
            "profile"
        );
        navy().validate().unwrap();
        reflex_blue().validate().unwrap();
    }

    #[test]
    fn paint_refs_read_three_forms() {
        let id = SwatchId::new();
        assert_eq!(
            serde_json::from_str::<PaintRef>("\"#001489\"").unwrap(),
            PaintRef::from(Color::rgb(0, 0x14, 0x89))
        );
        let link: PaintRef = serde_json::from_str(&format!("{{\"swatch\":\"{id}\"}}")).unwrap();
        assert_eq!(link, PaintRef::Swatch { swatch: id });
        assert_eq!(
            serde_json::to_string(&link).unwrap(),
            format!("{{\"swatch\":\"{id}\"}}")
        );
        let cmyk: PaintRef =
            serde_json::from_str(r#"{"model":"cmyk","c":100,"m":72,"y":0,"k":6}"#).unwrap();
        assert_eq!(cmyk, PaintRef::Value(navy()));
        let error = serde_json::from_str::<PaintRef>(r##"{"colour":"#000"}"##)
            .unwrap_err()
            .to_string();
        assert!(error.contains("a paint is a hex string"), "{error}");
        assert!(serde_json::from_str::<PaintRef>(r#"{"swatch":"nope"}"#).is_err());
    }

    #[test]
    fn swatches_refuse_duplicates_and_local_spots() {
        let swatch = |name: &str, value: ColorValue, global: bool| Swatch {
            id: SwatchId::new(),
            name: name.into(),
            value,
            global,
        };
        let blue = swatch("Reflex Blue", reflex_blue(), true);
        validate_swatches(&[blue.clone(), swatch("Navy", navy(), false)]).unwrap();
        let error = validate_swatches(&[blue.clone(), blue.clone()]).unwrap_err();
        assert!(error.contains("used twice"), "{error}");
        let error =
            validate_swatches(&[blue.clone(), swatch("Other", reflex_blue(), true)]).unwrap_err();
        assert!(error.contains("two swatches"), "{error}");
        let error = validate_swatches(&[swatch("Ink", reflex_blue(), false)]).unwrap_err();
        assert!(error.contains("always global"), "{error}");
        let error = validate_swatches(&[swatch("", navy(), false)]).unwrap_err();
        assert!(error.contains("swatch name"), "{error}");
        let error =
            validate_swatches(&[swatch("Bad", ColorValue::cmyk(0.0, 0.0, 0.0, 300.0), false)])
                .unwrap_err();
        assert!(error.contains("k must be"), "{error}");
    }

    #[test]
    fn the_schema_lists_the_hex_string_first() {
        let schema = serde_json::to_value(schemars::schema_for!(PaintRef)).unwrap();
        assert_eq!(schema["anyOf"][0]["type"], "string");
        assert_eq!(schema["anyOf"][4]["required"], json!(["swatch"]));
        let schema = serde_json::to_value(schemars::schema_for!(ColorValue)).unwrap();
        assert_eq!(schema["anyOf"][0]["pattern"], HEX_PATTERN);
        assert_eq!(schema["anyOf"].as_array().unwrap().len(), 4);
    }
}
