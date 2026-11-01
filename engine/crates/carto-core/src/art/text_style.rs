//! Paragraph and character styles (#867): named sets of text properties in
//! the document (`Project::text_styles`), the style runs a text's content
//! is divided into, and the cascade that puts a style's values on the text
//! that uses it.
//!
//! # Styles
//!
//! A [`TextStyle`] is a `paragraph` or a `character` style. Every property
//! is optional: a style sets the ones it has and takes the others from the
//! style it is `based_on` (a style of the same kind), and so on up the
//! chain. A paragraph style may set any property; a character style only
//! the character ones (font, size, weight, italic, tracking, fill), and a
//! paragraph property on one (leading, alignment, space before or after,
//! indent) is refused at that field. Names are unique in the document
//! (ignoring case), `based_on` names an existing style of the same kind, a
//! chain never loops and is at most [`MAX_STYLE_DEPTH`] styles deep: all
//! refused when a style is added or edited, and when a file is read.
//!
//! # Runs
//!
//! A text's content is divided into style runs ([`TextRun`]): byte ranges
//! of the content, each on extended grapheme cluster boundaries (so a
//! combining mark never lands in another run than its base), non-empty,
//! sorted and not overlapping, at most [`MAX_TEXT_RUNS`]. A run takes a
//! character style and character properties of its own; the content
//! outside every run is set in the text's own (paragraph) values. A range
//! edit ([`edit_range`]) splits the runs it cuts, [`normalize_runs`] then
//! merges neighbours that are equal and drops runs that change nothing, so
//! the same edit always gives the same runs.
//!
//! # Cascade
//!
//! Values are materialized, as a swatch's are in the paints that use it
//! (`crate::color`): a text's own `font`, `align`, `tracking_pt`, fill and
//! paragraph spacing hold its effective values, and each run's `props` the
//! values its glyphs take where they differ from the paragraph's. A
//! property's effective value is the text's own, then the style chain's from
//! the root down, then the local override: a property listed in the text's
//! (or the run's) `overrides` keeps its local value whatever the style
//! says. [`restyle_node`] applies the styles to one node; editing a style
//! (`command::SetTextStyle`) rewrites every node that uses it in the same
//! undo step, so a text and its style never silently disagree.
//!
//! A run's property that is `None` is the paragraph's: changing the text's
//! size changes the size of every run that does not set one.

use std::collections::HashSet;
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use unicode_segmentation::UnicodeSegmentation;
use uuid::Uuid;

use super::{
    ArtError, ArtField, ArtKind, ArtNode, MAX_ART_EXTENT_PT, MAX_NAME_BYTES, Page, Paint,
    TextAlign, is_valid_name,
};
use crate::color::ColorValue;

/// The longest `based_on` chain, the style itself included.
pub const MAX_STYLE_DEPTH: usize = 16;
/// The most style runs one text holds.
pub const MAX_TEXT_RUNS: usize = 256;
/// The most text styles one document holds.
pub const MAX_TEXT_STYLES: usize = 4096;

/// A text style's stable identity.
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
pub struct TextStyleId(pub Uuid);

impl TextStyleId {
    pub fn new() -> Self {
        TextStyleId(Uuid::new_v4())
    }
}

impl Default for TextStyleId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for TextStyleId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl FromStr for TextStyleId {
    type Err = uuid::Error;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Uuid::parse_str(s.trim()).map(TextStyleId)
    }
}

/// Whether a style is applied to a whole text (paragraph) or to a range of
/// it (character).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TextStyleKind {
    Paragraph,
    Character,
}

impl TextStyleKind {
    /// `"paragraph"` or `"character"`, as serialized.
    pub const fn name(self) -> &'static str {
        match self {
            TextStyleKind::Paragraph => "paragraph",
            TextStyleKind::Character => "character",
        }
    }
}

impl fmt::Display for TextStyleKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl FromStr for TextStyleKind {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "paragraph" | "para" => Ok(TextStyleKind::Paragraph),
            "character" | "char" => Ok(TextStyleKind::Character),
            other => Err(format!(
                "unknown text style kind {other:?}; one of paragraph, character"
            )),
        }
    }
}

/// One text property a style can set and a text can override.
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
#[serde(rename_all = "snake_case")]
pub enum TextProp {
    /// The font family.
    Font,
    SizePt,
    Weight,
    Italic,
    TrackingPt,
    Fill,
    LeadingPt,
    Align,
    SpaceBeforePt,
    SpaceAfterPt,
    IndentPt,
}

impl TextProp {
    pub const ALL: [TextProp; 11] = [
        TextProp::Font,
        TextProp::SizePt,
        TextProp::Weight,
        TextProp::Italic,
        TextProp::TrackingPt,
        TextProp::Fill,
        TextProp::LeadingPt,
        TextProp::Align,
        TextProp::SpaceBeforePt,
        TextProp::SpaceAfterPt,
        TextProp::IndentPt,
    ];

    /// The properties a character style and a run take.
    pub const CHARACTER: [TextProp; 6] = [
        TextProp::Font,
        TextProp::SizePt,
        TextProp::Weight,
        TextProp::Italic,
        TextProp::TrackingPt,
        TextProp::Fill,
    ];

    /// The JSON field name: `"font"`, `"size_pt"`, …
    pub const fn name(self) -> &'static str {
        match self {
            TextProp::Font => "font",
            TextProp::SizePt => "size_pt",
            TextProp::Weight => "weight",
            TextProp::Italic => "italic",
            TextProp::TrackingPt => "tracking_pt",
            TextProp::Fill => "fill",
            TextProp::LeadingPt => "leading_pt",
            TextProp::Align => "align",
            TextProp::SpaceBeforePt => "space_before_pt",
            TextProp::SpaceAfterPt => "space_after_pt",
            TextProp::IndentPt => "indent_pt",
        }
    }

    /// Whether only a paragraph style and a whole text take it.
    pub const fn is_paragraph(self) -> bool {
        matches!(
            self,
            TextProp::LeadingPt
                | TextProp::Align
                | TextProp::SpaceBeforePt
                | TextProp::SpaceAfterPt
                | TextProp::IndentPt
        )
    }
}

impl fmt::Display for TextProp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl FromStr for TextProp {
    type Err = String;
    /// A field name, with or without its unit suffix (`size` is `size_pt`),
    /// `family` for `font` and `leading` for `leading_pt`.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let s = s.trim().to_ascii_lowercase().replace('-', "_");
        let s = match s.as_str() {
            "family" => "font",
            "size" | "font_size" => "size_pt",
            "tracking" => "tracking_pt",
            "leading" => "leading_pt",
            "space_before" => "space_before_pt",
            "space_after" => "space_after_pt",
            "indent" => "indent_pt",
            other => other,
        };
        TextProp::ALL
            .into_iter()
            .find(|p| p.name() == s)
            .ok_or_else(|| {
                format!(
                    "unknown text property {s:?}; one of {}",
                    TextProp::ALL.map(TextProp::name).join(", ")
                )
            })
    }
}

/// A named paragraph or character style of the document. Every property is
/// optional; one that is absent is the `based_on` style's (see the module
/// documentation).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TextStyle {
    pub id: TextStyleId,
    pub name: String,
    pub kind: TextStyleKind,
    /// The style this one takes its unset properties from: one of the same
    /// kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub based_on: Option<TextStyleId>,
    /// The font family, as the system names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_pt: Option<f64>,
    /// CSS weight, 1–1000.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weight: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub italic: Option<bool>,
    /// The distance from one baseline to the next, in points (paragraph).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leading_pt: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tracking_pt: Option<f64>,
    /// Paragraph.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub align: Option<TextAlign>,
    /// Extra space above and below each paragraph, in points (paragraph).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space_before_pt: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space_after_pt: Option<f64>,
    /// The left indent of every line of each paragraph, in points
    /// (paragraph).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub indent_pt: Option<f64>,
    /// The glyphs' colour. A swatch given when the style is made or edited
    /// is copied in by value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill: Option<ColorValue>,
}

impl TextStyle {
    /// A style named `name` of `kind` that sets nothing yet.
    pub fn new(name: impl Into<String>, kind: TextStyleKind) -> TextStyle {
        TextStyle {
            id: TextStyleId::new(),
            name: name.into(),
            kind,
            based_on: None,
            font: None,
            size_pt: None,
            weight: None,
            italic: None,
            leading_pt: None,
            tracking_pt: None,
            align: None,
            space_before_pt: None,
            space_after_pt: None,
            indent_pt: None,
            fill: None,
        }
    }

    /// The character properties the style sets itself.
    pub fn char_props(&self) -> CharProps {
        CharProps {
            font: self.font.clone(),
            size_pt: self.size_pt,
            weight: self.weight,
            italic: self.italic,
            tracking_pt: self.tracking_pt,
            fill: self.fill.clone(),
        }
    }

    /// The paragraph properties the style sets itself.
    pub fn para_props(&self) -> ParaProps {
        ParaProps {
            leading_pt: self.leading_pt,
            align: self.align,
            space_before_pt: self.space_before_pt,
            space_after_pt: self.space_after_pt,
            indent_pt: self.indent_pt,
        }
    }

    /// Whether the style sets `prop` itself.
    pub fn sets(&self, prop: TextProp) -> bool {
        match prop {
            TextProp::Font => self.font.is_some(),
            TextProp::SizePt => self.size_pt.is_some(),
            TextProp::Weight => self.weight.is_some(),
            TextProp::Italic => self.italic.is_some(),
            TextProp::TrackingPt => self.tracking_pt.is_some(),
            TextProp::Fill => self.fill.is_some(),
            TextProp::LeadingPt => self.leading_pt.is_some(),
            TextProp::Align => self.align.is_some(),
            TextProp::SpaceBeforePt => self.space_before_pt.is_some(),
            TextProp::SpaceAfterPt => self.space_after_pt.is_some(),
            TextProp::IndentPt => self.indent_pt.is_some(),
        }
    }
}

/// Character properties: a run's own values, or what a style chain sets.
/// `None` is the paragraph's value (for a run) or not set (for a style).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct CharProps {
    /// The font family.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size_pt: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub weight: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub italic: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tracking_pt: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fill: Option<ColorValue>,
}

impl CharProps {
    pub fn is_empty(&self) -> bool {
        *self == CharProps::default()
    }

    /// `self` with every property `over` sets replaced by it.
    pub fn overlay(&mut self, over: &CharProps) {
        if over.font.is_some() {
            self.font.clone_from(&over.font);
        }
        if over.size_pt.is_some() {
            self.size_pt = over.size_pt;
        }
        if over.weight.is_some() {
            self.weight = over.weight;
        }
        if over.italic.is_some() {
            self.italic = over.italic;
        }
        if over.tracking_pt.is_some() {
            self.tracking_pt = over.tracking_pt;
        }
        if over.fill.is_some() {
            self.fill.clone_from(&over.fill);
        }
    }

    /// Copy `prop` from `from` (a character property; others are ignored).
    pub fn take(&mut self, prop: TextProp, from: &CharProps) {
        match prop {
            TextProp::Font => self.font.clone_from(&from.font),
            TextProp::SizePt => self.size_pt = from.size_pt,
            TextProp::Weight => self.weight = from.weight,
            TextProp::Italic => self.italic = from.italic,
            TextProp::TrackingPt => self.tracking_pt = from.tracking_pt,
            TextProp::Fill => self.fill.clone_from(&from.fill),
            _ => {}
        }
    }

    /// Whether `prop` is set.
    pub fn sets(&self, prop: TextProp) -> bool {
        match prop {
            TextProp::Font => self.font.is_some(),
            TextProp::SizePt => self.size_pt.is_some(),
            TextProp::Weight => self.weight.is_some(),
            TextProp::Italic => self.italic.is_some(),
            TextProp::TrackingPt => self.tracking_pt.is_some(),
            TextProp::Fill => self.fill.is_some(),
            _ => false,
        }
    }

    /// The properties set, in [`TextProp::CHARACTER`] order.
    pub fn set_props(&self) -> Vec<TextProp> {
        TextProp::CHARACTER
            .into_iter()
            .filter(|p| self.sets(*p))
            .collect()
    }

    /// Check every value set (see [`check_value`]); the error is at the
    /// field.
    pub fn validate(&self) -> Result<(), PropError> {
        check_font(self.font.as_deref())?;
        check_size(self.size_pt)?;
        check_weight(self.weight)?;
        check_tracking(self.tracking_pt)?;
        if let Some(fill) = &self.fill {
            fill.validate().map_err(|e| PropError {
                prop: TextProp::Fill,
                message: format!("fill: {}", e.message),
            })?;
        }
        Ok(())
    }
}

/// Paragraph properties a style chain sets; `None` is not set.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ParaProps {
    pub leading_pt: Option<f64>,
    pub align: Option<TextAlign>,
    pub space_before_pt: Option<f64>,
    pub space_after_pt: Option<f64>,
    pub indent_pt: Option<f64>,
}

impl ParaProps {
    fn overlay(&mut self, over: &ParaProps) {
        if over.leading_pt.is_some() {
            self.leading_pt = over.leading_pt;
        }
        if over.align.is_some() {
            self.align = over.align;
        }
        if over.space_before_pt.is_some() {
            self.space_before_pt = over.space_before_pt;
        }
        if over.space_after_pt.is_some() {
            self.space_after_pt = over.space_after_pt;
        }
        if over.indent_pt.is_some() {
            self.indent_pt = over.indent_pt;
        }
    }
}

/// What a style chain sets, root to leaf overlaid.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Resolved {
    pub char: CharProps,
    pub para: ParaProps,
}

/// One style run of a text's content (see the module documentation).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TextRun {
    /// `[start, end)` in bytes of the content's UTF-8, on grapheme cluster
    /// boundaries.
    pub range: [usize; 2],
    /// The character style the run is set in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub char_style: Option<TextStyleId>,
    /// The run's effective character values where they differ from the
    /// paragraph's: its style's, then its overrides.
    #[serde(default, skip_serializing_if = "CharProps::is_empty")]
    pub props: CharProps,
    /// The properties set locally on purpose, kept when its style changes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub overrides: Vec<TextProp>,
}

impl TextRun {
    /// A run over `range` with nothing set.
    pub fn plain(range: [usize; 2]) -> TextRun {
        TextRun {
            range,
            char_style: None,
            props: CharProps::default(),
            overrides: Vec::new(),
        }
    }

    fn same_style(&self, other: &TextRun) -> bool {
        self.char_style == other.char_style
            && self.props == other.props
            && self.overrides == other.overrides
    }
}

/// A refused property value: which property and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PropError {
    pub prop: TextProp,
    pub message: String,
}

impl fmt::Display for PropError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

fn prop_error(prop: TextProp, message: String) -> Result<(), PropError> {
    Err(PropError { prop, message })
}

fn check_font(font: Option<&str>) -> Result<(), PropError> {
    match font {
        Some(f)
            if f.trim().is_empty()
                || f.len() > MAX_NAME_BYTES
                || f.chars().any(char::is_control) =>
        {
            prop_error(
                TextProp::Font,
                format!("font family {f:?} must be 1–{MAX_NAME_BYTES} bytes of printable text"),
            )
        }
        _ => Ok(()),
    }
}

fn check_size(size: Option<f64>) -> Result<(), PropError> {
    match size {
        Some(v) if !(v.is_finite() && v > 0.0 && v <= MAX_ART_EXTENT_PT) => prop_error(
            TextProp::SizePt,
            format!("font size must be more than 0 and at most {MAX_ART_EXTENT_PT} pt, not {v}"),
        ),
        _ => Ok(()),
    }
}

fn check_weight(weight: Option<u16>) -> Result<(), PropError> {
    match weight {
        Some(w) if !(1..=1000).contains(&w) => prop_error(
            TextProp::Weight,
            format!("font weight must be 1 to 1000, not {w}"),
        ),
        _ => Ok(()),
    }
}

fn check_tracking(tracking: Option<f64>) -> Result<(), PropError> {
    match tracking {
        Some(v) if !(v.is_finite() && v.abs() <= MAX_ART_EXTENT_PT) => prop_error(
            TextProp::TrackingPt,
            format!("tracking must be within ±{MAX_ART_EXTENT_PT} pt, not {v}"),
        ),
        _ => Ok(()),
    }
}

/// Leading more than 0, space and indent at least 0, each at most
/// `MAX_ART_EXTENT_PT`.
pub fn check_para(para: &ParaProps) -> Result<(), PropError> {
    if let Some(v) = para.leading_pt
        && !(v.is_finite() && v > 0.0 && v <= MAX_ART_EXTENT_PT)
    {
        return prop_error(
            TextProp::LeadingPt,
            format!("leading must be more than 0 and at most {MAX_ART_EXTENT_PT} pt, not {v}"),
        );
    }
    for (value, prop, what) in [
        (
            para.space_before_pt,
            TextProp::SpaceBeforePt,
            "space before",
        ),
        (para.space_after_pt, TextProp::SpaceAfterPt, "space after"),
        (para.indent_pt, TextProp::IndentPt, "indent"),
    ] {
        if let Some(v) = value
            && !(v.is_finite() && (0.0..=MAX_ART_EXTENT_PT).contains(&v))
        {
            return prop_error(
                prop,
                format!("{what} must be 0 to {MAX_ART_EXTENT_PT} pt, not {v}"),
            );
        }
    }
    Ok(())
}

/// A refused text style: the field it is in (`"name"`, `"based_on"`, a
/// property's name) and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextStyleError {
    pub field: &'static str,
    pub message: String,
}

impl fmt::Display for TextStyleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for TextStyleError {}

fn style_error(field: &'static str, message: String) -> TextStyleError {
    TextStyleError { field, message }
}

/// Check one style's own fields: its name and values, and that a character
/// style sets no paragraph property.
pub fn check_style(style: &TextStyle) -> Result<(), TextStyleError> {
    if !is_valid_name(&style.name) {
        return Err(style_error(
            "name",
            format!(
                "text style name {:?} must be 1–{MAX_NAME_BYTES} bytes of printable text",
                style.name
            ),
        ));
    }
    let in_style = |e: PropError| {
        style_error(
            e.prop.name(),
            format!("text style “{}”: {}", style.name, e.message),
        )
    };
    style.char_props().validate().map_err(in_style)?;
    check_para(&style.para_props()).map_err(in_style)?;
    if style.kind == TextStyleKind::Character
        && let Some(prop) = TextProp::ALL
            .into_iter()
            .find(|p| p.is_paragraph() && style.sets(*p))
    {
        return Err(style_error(
            prop.name(),
            format!(
                "text style “{}” is a character style, which sets no paragraph property \
                 ({}); give it to a paragraph style",
                style.name,
                prop.name()
            ),
        ));
    }
    if style.based_on == Some(style.id) {
        return Err(style_error(
            "based_on",
            format!("text style “{}” cannot be based on itself", style.name),
        ));
    }
    Ok(())
}

/// The chain of `id`: the style, its `based_on`, … to the root, leaf
/// first. Refused when a style is missing, the chain loops or is deeper
/// than [`MAX_STYLE_DEPTH`].
pub fn chain(styles: &[TextStyle], id: TextStyleId) -> Result<Vec<&TextStyle>, TextStyleError> {
    let find = |id: TextStyleId| styles.iter().find(|s| s.id == id);
    let mut out: Vec<&TextStyle> = Vec::new();
    let mut next = Some(id);
    while let Some(id) = next {
        let Some(style) = find(id) else {
            return Err(match out.last() {
                Some(child) => style_error(
                    "based_on",
                    format!(
                        "text style “{}” is based on {id}, which does not exist",
                        child.name
                    ),
                ),
                None => style_error("id", format!("no text style has the id {id}")),
            });
        };
        if out.iter().any(|s| s.id == id) {
            let names: Vec<&str> = out.iter().map(|s| s.name.as_str()).collect();
            return Err(style_error(
                "based_on",
                format!(
                    "text styles {} are based on each other in a loop",
                    names
                        .iter()
                        .map(|n| format!("“{n}”"))
                        .collect::<Vec<_>>()
                        .join(" → ")
                ),
            ));
        }
        if out.len() == MAX_STYLE_DEPTH {
            return Err(style_error(
                "based_on",
                format!(
                    "text style “{}” is based on a chain of more than {MAX_STYLE_DEPTH} styles",
                    out[0].name
                ),
            ));
        }
        if let Some(child) = out.last()
            && child.kind != style.kind
        {
            return Err(style_error(
                "based_on",
                format!(
                    "text style “{}” is a {} style based on “{}”, a {} style; a style is \
                     based on one of its own kind",
                    child.name, child.kind, style.name, style.kind
                ),
            ));
        }
        out.push(style);
        next = style.based_on;
    }
    Ok(out)
}

/// What style `id` sets with its chain: the root's values, overlaid by each
/// style down to `id`.
pub fn resolve(styles: &[TextStyle], id: TextStyleId) -> Result<Resolved, TextStyleError> {
    let mut resolved = Resolved::default();
    for style in chain(styles, id)?.into_iter().rev() {
        resolved.char.overlay(&style.char_props());
        resolved.para.overlay(&style.para_props());
    }
    Ok(resolved)
}

/// Check the document's styles: each one ([`check_style`]), unique ids and
/// names (ignoring case), at most [`MAX_TEXT_STYLES`], and every chain
/// ([`chain`]).
pub fn validate_text_styles(styles: &[TextStyle]) -> Result<(), TextStyleError> {
    if styles.len() > MAX_TEXT_STYLES {
        return Err(style_error(
            "id",
            format!("a document holds at most {MAX_TEXT_STYLES} text styles"),
        ));
    }
    let mut ids = HashSet::with_capacity(styles.len());
    let mut names = HashSet::with_capacity(styles.len());
    for style in styles {
        check_style(style)?;
        if !ids.insert(style.id) {
            return Err(style_error(
                "id",
                format!("text style id {} is used twice", style.id),
            ));
        }
        if !names.insert(style.name.trim().to_lowercase()) {
            return Err(style_error(
                "name",
                format!("a text style is already named “{}”", style.name),
            ));
        }
    }
    for style in styles {
        chain(styles, style.id)?;
    }
    Ok(())
}

/// Check that a text node's styles exist and are of the right kind: its
/// paragraph style a paragraph style, each run's a character style.
/// Nothing for another kind.
pub fn check_node_links(node: &ArtNode, styles: &[TextStyle]) -> Result<(), ArtError> {
    let ArtKind::Text {
        paragraph_style,
        runs,
        ..
    } = &node.kind
    else {
        return Ok(());
    };
    let check = |id: TextStyleId, kind: TextStyleKind, field: ArtField| match styles
        .iter()
        .find(|s| s.id == id)
    {
        Some(s) if s.kind == kind => Ok(()),
        Some(s) => Err(ArtError::new(
            field,
            format!(
                "text “{}” uses “{}”, a {} style, as a {kind} style",
                node.name, s.name, s.kind
            ),
        )),
        None => Err(ArtError::new(
            field,
            format!(
                "text “{}” uses the text style {id}, which does not exist",
                node.name
            ),
        )),
    };
    if let Some(id) = paragraph_style {
        check(*id, TextStyleKind::Paragraph, ArtField::ParagraphStyle)?;
    }
    for run in runs {
        if let Some(id) = run.char_style {
            check(id, TextStyleKind::Character, ArtField::Runs)?;
        }
    }
    Ok(())
}

/// [`check_node_links`] for `node` and, for a group, every node in it.
pub fn check_tree_links(node: &ArtNode, styles: &[TextStyle]) -> Result<(), ArtError> {
    for n in super::group::all_nodes(std::slice::from_ref(node)) {
        check_node_links(n, styles)?;
    }
    Ok(())
}

/// [`check_node_links`] for every text on `pages`, group children included.
pub fn validate_text_style_links(pages: &[Page], styles: &[TextStyle]) -> Result<(), String> {
    for node in pages.iter().flat_map(|p| super::group::all_nodes(&p.items)) {
        check_node_links(node, styles).map_err(|e| e.message)?;
    }
    Ok(())
}

/// Whether `id` is `style` or one of the styles it is based on.
pub fn uses(styles: &[TextStyle], style: TextStyleId, id: TextStyleId) -> bool {
    chain(styles, style).is_ok_and(|c| c.iter().any(|s| s.id == id))
}

/// The byte offsets of `content`'s extended grapheme cluster boundaries,
/// its start and end included.
pub fn grapheme_boundaries(content: &str) -> Vec<usize> {
    let mut out: Vec<usize> = content.grapheme_indices(true).map(|(i, _)| i).collect();
    out.push(content.len());
    out
}

/// Refuse `range` unless it is non-empty, inside `content` and on grapheme
/// cluster boundaries: refused at `runs/range` with the nearest boundaries
/// named, never rounded.
pub fn check_range(content: &str, range: [usize; 2]) -> Result<(), ArtError> {
    let fail = |message: String| Err(ArtError::new(ArtField::RunsRange, message));
    let [start, end] = range;
    if start >= end {
        return fail(format!(
            "a style range must not be empty: {start}–{end} starts at or after its end"
        ));
    }
    if end > content.len() {
        return fail(format!(
            "the style range {start}–{end} ends past the content, which is {} bytes",
            content.len()
        ));
    }
    let boundaries = grapheme_boundaries(content);
    for offset in [start, end] {
        if boundaries.binary_search(&offset).is_err() {
            let after = boundaries.partition_point(|b| *b < offset);
            let (below, above) = (boundaries[after - 1], boundaries[after]);
            return fail(format!(
                "byte {offset} is inside the character “{}” (bytes {below}–{above}); a style \
                 range starts and ends on a character boundary: use {below} or {above}",
                content[below..above].escape_debug()
            ));
        }
    }
    Ok(())
}

/// Check a text's runs: at most [`MAX_TEXT_RUNS`], each range valid
/// ([`check_range`]), sorted and not overlapping, its props valid and its
/// overrides character properties, each once, and only on a run with a
/// character style.
pub fn validate_runs(content: &str, runs: &[TextRun]) -> Result<(), ArtError> {
    if runs.len() > MAX_TEXT_RUNS {
        return Err(ArtError::new(
            ArtField::Runs,
            format!(
                "a text holds at most {MAX_TEXT_RUNS} style runs, not {}",
                runs.len()
            ),
        ));
    }
    let mut end = 0;
    for run in runs {
        check_range(content, run.range)?;
        if run.range[0] < end {
            return Err(ArtError::new(
                ArtField::RunsRange,
                format!(
                    "the style run {}–{} overlaps the one before it, or is out of order",
                    run.range[0], run.range[1]
                ),
            ));
        }
        end = run.range[1];
        run.props.validate().map_err(|e| {
            ArtError::new(
                ArtField::Runs,
                format!("style run {}–{}: {e}", run.range[0], run.range[1]),
            )
        })?;
        check_overrides(&run.overrides, true)?;
        if run.char_style.is_none() && !run.overrides.is_empty() {
            return Err(ArtError::new(
                ArtField::Runs,
                format!(
                    "the style run {}–{} has no character style, so it has nothing to override",
                    run.range[0], run.range[1]
                ),
            ));
        }
    }
    Ok(())
}

/// Each property once; for a run, character properties only.
pub fn check_overrides(overrides: &[TextProp], run: bool) -> Result<(), ArtError> {
    let field = if run {
        ArtField::Runs
    } else {
        ArtField::Overrides
    };
    let mut seen = HashSet::new();
    for prop in overrides {
        if !seen.insert(*prop) {
            return Err(ArtError::new(
                field,
                format!("the override {prop} is listed twice"),
            ));
        }
        if run && prop.is_paragraph() {
            return Err(ArtError::new(
                field,
                format!("a style run takes character properties only, not {prop}"),
            ));
        }
    }
    Ok(())
}

/// A text's own character values: what a run's `None` is.
#[derive(Debug, Clone, PartialEq)]
pub struct CharBase {
    pub font: String,
    pub size_pt: f64,
    pub weight: u16,
    pub italic: bool,
    pub tracking_pt: f64,
    pub fill: Option<ColorValue>,
}

impl CharBase {
    /// The base of a text node: its font, tracking and fill.
    pub fn of(node: &ArtNode) -> Option<CharBase> {
        let ArtKind::Text {
            font, tracking_pt, ..
        } = &node.kind
        else {
            return None;
        };
        Some(CharBase {
            font: font.family.clone(),
            size_pt: font.size_pt,
            weight: font.weight,
            italic: font.italic,
            tracking_pt: *tracking_pt,
            fill: node.appearance.fill_paint().map(|p| p.value().clone()),
        })
    }

    /// Whether `props` changes nothing: each property it sets is the
    /// base's.
    pub fn is_base(&self, props: &CharProps) -> bool {
        props.font.as_ref().is_none_or(|f| *f == self.font)
            && props.size_pt.is_none_or(|v| v == self.size_pt)
            && props.weight.is_none_or(|v| v == self.weight)
            && props.italic.is_none_or(|v| v == self.italic)
            && props.tracking_pt.is_none_or(|v| v == self.tracking_pt)
            && (props.fill.is_none() || props.fill == self.fill)
    }

    /// The effective values of a run with `props`.
    pub fn with(&self, props: &CharProps) -> CharBase {
        CharBase {
            font: props.font.clone().unwrap_or_else(|| self.font.clone()),
            size_pt: props.size_pt.unwrap_or(self.size_pt),
            weight: props.weight.unwrap_or(self.weight),
            italic: props.italic.unwrap_or(self.italic),
            tracking_pt: props.tracking_pt.unwrap_or(self.tracking_pt),
            fill: props.fill.clone().or_else(|| self.fill.clone()),
        }
    }
}

/// `runs` made canonical: sorted, a run without a character style keeping
/// no overrides, runs that change nothing against `base` dropped and equal
/// neighbours merged. Refused when a range is invalid or two overlap, and
/// when more than [`MAX_TEXT_RUNS`] are left.
pub fn normalize_runs(
    content: &str,
    mut runs: Vec<TextRun>,
    base: &CharBase,
) -> Result<Vec<TextRun>, ArtError> {
    runs.sort_by_key(|r| r.range);
    let mut out: Vec<TextRun> = Vec::with_capacity(runs.len());
    for mut run in runs {
        check_range(content, run.range)?;
        if run.char_style.is_none() {
            run.overrides.clear();
            if base.is_base(&run.props) {
                continue;
            }
        }
        run.overrides.sort();
        run.overrides.dedup();
        if let Some(last) = out.last_mut() {
            if run.range[0] < last.range[1] {
                return Err(ArtError::new(
                    ArtField::RunsRange,
                    format!(
                        "the style runs {}–{} and {}–{} overlap",
                        last.range[0], last.range[1], run.range[0], run.range[1]
                    ),
                ));
            }
            if run.range[0] == last.range[1] && last.same_style(&run) {
                last.range[1] = run.range[1];
                continue;
            }
        }
        out.push(run);
    }
    if out.len() > MAX_TEXT_RUNS {
        return Err(ArtError::new(
            ArtField::Runs,
            format!(
                "the edit leaves {} style runs; a text holds at most {MAX_TEXT_RUNS}",
                out.len()
            ),
        ));
    }
    Ok(out)
}

/// `runs` with every run inside `range` passed to `edit`: the runs `range`
/// cuts are split at its ends, and the parts of `range` no run covers get a
/// plain run first, so `edit` sees exactly the content in `range`. The
/// result is not normalized ([`normalize_runs`]). Refused when `range` is
/// not a valid style range of `content` ([`check_range`]).
pub fn edit_range(
    content: &str,
    runs: &[TextRun],
    range: [usize; 2],
    mut edit: impl FnMut(&mut TextRun),
) -> Result<Vec<TextRun>, ArtError> {
    check_range(content, range)?;
    let [start, end] = range;
    let mut out = Vec::with_capacity(runs.len() + 2);
    let mut cursor = start;
    let mut inside: Vec<TextRun> = Vec::new();
    for run in runs {
        let [a, b] = run.range;
        if b <= start || a >= end {
            out.push(run.clone());
            continue;
        }
        // The part before the range and the part after keep the run.
        if a < start {
            out.push(TextRun {
                range: [a, start],
                ..run.clone()
            });
        }
        if b > end {
            out.push(TextRun {
                range: [end, b],
                ..run.clone()
            });
        }
        let (a, b) = (a.max(start), b.min(end));
        if a > cursor {
            inside.push(TextRun::plain([cursor, a]));
        }
        inside.push(TextRun {
            range: [a, b],
            ..run.clone()
        });
        cursor = b;
    }
    if cursor < end {
        inside.push(TextRun::plain([cursor, end]));
    }
    for run in &mut inside {
        edit(run);
    }
    out.extend(inside);
    out.sort_by_key(|r| r.range);
    Ok(out)
}

/// Whether `content` still holds every run of `runs` where it was in
/// `before`: each range inside it, on its boundaries, over the same text.
/// A content edit that would cut a run is refused rather than dropping its
/// styling silently.
pub fn runs_survive(before: &str, content: &str, runs: &[TextRun]) -> Result<(), ArtError> {
    for run in runs {
        let [a, b] = run.range;
        let same = content
            .get(a..b)
            .is_some_and(|t| Some(t) == before.get(a..b));
        if !same || check_range(content, run.range).is_err() {
            return Err(ArtError::new(
                ArtField::Content,
                format!(
                    "the new content would cut the style run over bytes {a}–{b} \
                     (“{}”); remove or move the run first (art.text.remove_override, or give \
                     the runs with the content)",
                    before.get(a..b).unwrap_or("").escape_debug()
                ),
            ));
        }
    }
    Ok(())
}

/// Apply the document's `styles` to `node` (see the module documentation):
/// its paragraph style's values to every paragraph property it does not
/// override, each run's character style's to every character property the
/// run does not override, and the runs normalized. `Ok(None)` when nothing
/// changes or `node` is not text; refused when a style is missing or the
/// result is not valid text.
pub fn restyle_node(node: &ArtNode, styles: &[TextStyle]) -> Result<Option<ArtNode>, ArtError> {
    let ArtKind::Text {
        paragraph_style,
        runs,
        ..
    } = &node.kind
    else {
        return Ok(None);
    };
    if paragraph_style.is_none() && runs.iter().all(|r| r.char_style.is_none()) {
        return Ok(None);
    }
    let resolve = |id: TextStyleId, field: ArtField| {
        resolve(styles, id).map_err(|e| ArtError::new(field, format!("{}: {e}", node.name)))
    };
    let mut next = node.clone();
    if let Some(id) = *paragraph_style {
        let r = resolve(id, ArtField::ParagraphStyle)?;
        let overrides = match &next.kind {
            ArtKind::Text { overrides, .. } => overrides.clone(),
            _ => unreachable!("text above"),
        };
        apply_paragraph(&mut next, &r, &overrides);
    }
    let base = CharBase::of(&next).expect("text");
    let ArtKind::Text {
        content, runs: r, ..
    } = &mut next.kind
    else {
        unreachable!("text above");
    };
    let mut restyled = Vec::with_capacity(r.len());
    for run in r.iter() {
        let mut run = run.clone();
        if let Some(id) = run.char_style {
            let style = resolve(id, ArtField::Runs)?;
            for prop in TextProp::CHARACTER {
                if !run.overrides.contains(&prop) {
                    run.props.take(prop, &style.char);
                }
            }
        }
        restyled.push(run);
    }
    *r = normalize_runs(content, restyled, &base)?;
    next.validate()?;
    Ok((next != *node).then_some(next))
}

/// Put `r`'s values on text `node`: every property `r` sets that
/// `overrides` does not list.
fn apply_paragraph(node: &mut ArtNode, r: &Resolved, overrides: &[TextProp]) {
    let local = |p: TextProp| overrides.contains(&p);
    if let (Some(fill), false) = (&r.char.fill, local(TextProp::Fill))
        && node.appearance.fill_paint().map(Paint::value) != Some(fill)
    {
        node.appearance = node
            .appearance
            .clone()
            .with_fill(Some(Paint::from_value(fill.clone())));
    }
    let ArtKind::Text {
        font,
        align,
        tracking_pt,
        leading_pt,
        space_before_pt,
        space_after_pt,
        indent_pt,
        ..
    } = &mut node.kind
    else {
        return;
    };
    if let (Some(v), false) = (&r.char.font, local(TextProp::Font)) {
        font.family.clone_from(v);
    }
    if let (Some(v), false) = (r.char.size_pt, local(TextProp::SizePt)) {
        font.size_pt = v;
    }
    if let (Some(v), false) = (r.char.weight, local(TextProp::Weight)) {
        font.weight = v;
    }
    if let (Some(v), false) = (r.char.italic, local(TextProp::Italic)) {
        font.italic = v;
    }
    if let (Some(v), false) = (r.char.tracking_pt, local(TextProp::TrackingPt)) {
        *tracking_pt = v;
    }
    if let (Some(v), false) = (r.para.leading_pt, local(TextProp::LeadingPt)) {
        *leading_pt = Some(v);
    }
    if let (Some(v), false) = (r.para.align, local(TextProp::Align)) {
        *align = v;
    }
    if let (Some(v), false) = (r.para.space_before_pt, local(TextProp::SpaceBeforePt)) {
        *space_before_pt = v;
    }
    if let (Some(v), false) = (r.para.space_after_pt, local(TextProp::SpaceAfterPt)) {
        *space_after_pt = v;
    }
    if let (Some(v), false) = (r.para.indent_pt, local(TextProp::IndentPt)) {
        *indent_pt = v;
    }
}

/// `node` with its links to style `id` removed, each property keeping its
/// value: a paragraph style link and its overrides, and each run's link
/// and overrides; runs normalized. `None` when `node` does not use `id`.
pub fn unlink_node(node: &ArtNode, id: TextStyleId) -> Result<Option<ArtNode>, ArtError> {
    let base = match CharBase::of(node) {
        Some(base) => base,
        None => return Ok(None),
    };
    let mut next = node.clone();
    let ArtKind::Text {
        content,
        paragraph_style,
        overrides,
        runs,
        ..
    } = &mut next.kind
    else {
        return Ok(None);
    };
    let mut changed = false;
    if *paragraph_style == Some(id) {
        *paragraph_style = None;
        overrides.clear();
        changed = true;
    }
    if runs.iter().any(|r| r.char_style == Some(id)) {
        let unlinked = runs
            .iter()
            .cloned()
            .map(|mut r| {
                if r.char_style == Some(id) {
                    r.char_style = None;
                    r.overrides.clear();
                }
                r
            })
            .collect();
        *runs = normalize_runs(content, unlinked, &base)?;
        changed = true;
    }
    Ok(changed.then_some(next))
}

/// Whether text `node` uses a style (its own or a run's) whose chain
/// includes `id`.
pub fn node_uses(node: &ArtNode, styles: &[TextStyle], id: TextStyleId) -> bool {
    let ArtKind::Text {
        paragraph_style,
        runs,
        ..
    } = &node.kind
    else {
        return false;
    };
    paragraph_style.is_some_and(|s| uses(styles, s, id))
        || runs
            .iter()
            .any(|r| r.char_style.is_some_and(|s| uses(styles, s, id)))
}

#[cfg(test)]
#[path = "text_style_tests.rs"]
mod tests;
