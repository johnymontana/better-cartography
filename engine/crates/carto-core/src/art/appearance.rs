//! How artwork is painted: an ordered stack of fill and stroke slots
//! (#866), bottom first, each with its paint, opacity, blend mode and an
//! enabled flag.
//!
//! Build these through their constructors and read them through their
//! accessors only. The common case, at most one fill under at most one
//! stroke with the defaults, keeps the JSON every appearance had before
//! #866, byte for byte:
//! `{"fill": {"type": "solid", "color": "#cc3333"} | null,
//!   "stroke": {"paint": {…}, "width_pt": 0.5} | null}`.
//! Those slots have the fixed ids [`SlotId::LEGACY_FILL`] and
//! [`SlotId::LEGACY_STROKE`], so they keep them across a save and reopen.
//! Any other stack is `{"slots": [AppearanceSlot, …]}`, bottom first.
//!
//! [`Appearance::fill_paint`] and [`Appearance::stroke`] read the first fill
//! and the first stroke slot, and [`Appearance::with_fill`] and
//! [`Appearance::with_stroke`] edit them: what `art.node.set`'s `fill`,
//! `stroke` and `stroke_width_pt` mean on a stack.
//!
//! Slots compile in order ([`layer_items`]): a fill slot directly under a
//! stroke slot, both opaque with the normal blend, is one path item (as a
//! node's fill and stroke always were); every other slot is a path item of
//! its own, in a display-list group with its opacity and blend mode when
//! they are not the defaults. A disabled slot draws nothing.
//!
//! A paint's `color` is a [`ColorValue`] (#854): the bare hex an sRGB
//! colour always was, or a CMYK or spot object. A paint applied from a
//! global swatch also carries `"swatch": "<id>"`; the value is still in the
//! paint, so a reader that ignores swatches draws the same colour.
//!
//! After the slots come the node's effects (#885, [`super::effects`]): a
//! drop shadow or a blur of everything the slots draw. An appearance with
//! effects is written `{"slots": […], "effects": […]}`; without, as above.

use std::collections::HashSet;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use uuid::Uuid;

use super::effects::{self, Effect, MAX_EFFECTS};
use super::{ArtError, ArtField, MAX_ART_EXTENT_PT, SlotId};
use crate::color::{ColorError, ColorValue, PaintRef, Swatch, SwatchId};
use crate::display_list::{self as dl, BlendMode, Group, Item, LineCap, LineJoin};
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
    Gradient(super::surface_paint::ArtGradient),
    Pattern(super::surface_paint::ArtPattern),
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

const CLEAR: ColorValue = ColorValue::Rgb {
    color: Color::TRANSPARENT,
    profile: None,
};

impl Paint {
    pub fn from_surface(surface: super::surface_paint::SurfacePaint) -> Self {
        use super::surface_paint::SurfacePaint;
        Self(match surface {
            SurfacePaint::Gradient(g) => PaintKind::Gradient(g),
            SurfacePaint::Pattern(p) => PaintKind::Pattern(p),
        })
    }

    pub fn gradient(&self) -> Option<&super::surface_paint::ArtGradient> {
        if let PaintKind::Gradient(g) = &self.0 {
            Some(g)
        } else {
            None
        }
    }

    pub fn pattern(&self) -> Option<&super::surface_paint::ArtPattern> {
        if let PaintKind::Pattern(p) = &self.0 {
            Some(p)
        } else {
            None
        }
    }

    pub fn is_surface(&self) -> bool {
        !matches!(self.0, PaintKind::Solid { .. })
    }

    pub fn validate(&self) -> Result<(), ArtError> {
        use super::surface_paint::SurfacePaint;
        match &self.0 {
            PaintKind::Solid { color, .. } => color
                .validate()
                .map_err(|e| ArtError::new(ArtField::SlotPaint, e.to_string())),
            PaintKind::Gradient(g) => SurfacePaint::Gradient(g.clone()).validate(),
            PaintKind::Pattern(p) => SurfacePaint::Pattern(p.clone()).validate(),
        }
    }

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
            PaintKind::Gradient(g) => g.stops.first().map_or(&CLEAR, |s| &s.color),
            PaintKind::Pattern(_) => &CLEAR,
        }
    }

    /// The global swatch the paint is linked to, if any.
    pub fn swatch(&self) -> Option<SwatchId> {
        match &self.0 {
            PaintKind::Solid { swatch, .. } => *swatch,
            _ => None,
        }
    }

    /// Linked solid or gradient-stop colours in paint order.
    pub fn swatch_links(&self) -> impl Iterator<Item = SwatchId> + '_ {
        self.swatch().into_iter().chain(
            self.gradient()
                .into_iter()
                .flat_map(|g| g.stops.iter().filter_map(|s| s.swatch)),
        )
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

/// The most slots one appearance holds.
pub const MAX_APPEARANCE_SLOTS: usize = 64;

/// The most lengths one stroke slot's dash pattern holds.
pub const MAX_DASH_LENGTHS: usize = 64;

impl SlotId {
    /// The id of the fill slot an appearance written as `{"fill", "stroke"}`
    /// reads with, and [`Appearance::with_fill`] gives a new first fill.
    pub const LEGACY_FILL: SlotId =
        SlotId(Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0001));
    /// The id of the stroke slot of `{"fill", "stroke"}`, and the one
    /// [`Appearance::with_stroke`] gives a new first stroke.
    pub const LEGACY_STROKE: SlotId =
        SlotId(Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0002));
}

/// Placement of the stroke relative to a path. Inside and outside apply to closed contours.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum StrokeAlign {
    #[default]
    Center,
    Inside,
    Outside,
}

fn butt() -> LineCap {
    LineCap::Butt
}

fn miter() -> LineJoin {
    LineJoin::Miter
}

fn one() -> f64 {
    1.0
}

fn yes() -> bool {
    true
}

fn is_false(v: &bool) -> bool {
    !*v
}

/// What a slot paints: the area (`{"type": "fill"}`) or a line along the
/// outline (`{"type": "stroke", "width_pt": …}`), whose caps, joins and
/// alignment default to butt, miter and centre (SVG's defaults, as art
/// strokes always were) and which is solid without a `dash`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum SlotKind {
    Fill,
    Stroke {
        /// 0 to [`MAX_ART_EXTENT_PT`]; 0 draws nothing.
        width_pt: f64,
        #[serde(default = "butt")]
        cap: LineCap,
        #[serde(default = "miter")]
        join: LineJoin,
        /// Dash and gap lengths in points, an even number of them, each 0
        /// to [`MAX_ART_EXTENT_PT`] and not all 0; solid when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dash: Option<Vec<f64>>,
        #[serde(default)]
        align: StrokeAlign,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        width_profile: Vec<[f64; 2]>,
        #[serde(
            default,
            skip_serializing_if = "super::stroke_detail::StrokeMarkers::is_empty"
        )]
        markers: super::stroke_detail::StrokeMarkers,
    },
}

impl SlotKind {
    /// Whether this slot needs a path outline and endpoint geometry.
    pub fn uses_stroke_detail(&self) -> bool {
        matches!(self, Self::Stroke {align,width_profile,markers,..} if *align!=StrokeAlign::Center || !width_profile.is_empty() || !markers.is_empty())
    }

    /// A plain stroke `width_pt` wide: butt caps, miter joins, solid,
    /// centred.
    pub fn stroke(width_pt: f64) -> SlotKind {
        SlotKind::Stroke {
            width_pt,
            cap: LineCap::Butt,
            join: LineJoin::Miter,
            dash: None,
            align: StrokeAlign::Center,
            width_profile: Vec::new(),
            markers: Default::default(),
        }
    }

    /// `"fill"` or `"stroke"`.
    pub fn name(&self) -> &'static str {
        match self {
            SlotKind::Fill => "fill",
            SlotKind::Stroke { .. } => "stroke",
        }
    }

    pub fn is_fill(&self) -> bool {
        matches!(self, SlotKind::Fill)
    }
}

/// One layer of an appearance: what it paints, with which paint, how opaque
/// and blended, and whether it is drawn at all.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AppearanceSlot {
    /// Stable within its appearance.
    pub id: SlotId,
    pub kind: SlotKind,
    pub paint: Paint,
    /// 0 to 1; 1 when absent.
    #[serde(default = "one")]
    pub opacity: f64,
    /// How the slot composites with what is under it; normal when absent.
    #[serde(default)]
    pub blend: BlendMode,
    /// A disabled slot is kept but draws nothing; enabled when absent.
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Overprint the inks under the slot in print instead of knocking them
    /// out (#868): PDF's `op` for a fill, `OP` for a stroke, with `OPM 1`.
    /// Only a CMYK or spot-ink paint overprints; the screen, PNG and SVG
    /// draw the slot as they always do. Absent, and written only, when
    /// false.
    #[serde(default, skip_serializing_if = "is_false")]
    pub overprint: bool,
}

impl AppearanceSlot {
    /// An enabled, opaque, normal slot.
    pub fn new(id: SlotId, kind: SlotKind, paint: Paint) -> AppearanceSlot {
        AppearanceSlot {
            id,
            kind,
            paint,
            opacity: 1.0,
            blend: BlendMode::Normal,
            enabled: true,
            overprint: false,
        }
    }

    /// The display-list paint of the slot: the colour it is displayed in,
    /// tagged with its CMYK or spot-ink value (#868), and its overprint
    /// flag.
    pub fn ir_paint(&self) -> dl::Paint {
        dl::Paint {
            overprint: self.overprint,
            gradient: self.paint.gradient().map(|g| Box::new(g.to_ir())),
            ..dl::Paint::tagged(self.paint.color(), self.paint.value())
        }
    }

    /// Opaque, normal and enabled: what a fill or stroke was before #866.
    fn is_plain(&self) -> bool {
        self.opacity == 1.0 && self.blend == BlendMode::Normal && self.enabled
    }

    /// A valid paint ([`ColorValue::validate`]), an opacity 0 to 1, and for
    /// a stroke a width 0 to [`MAX_ART_EXTENT_PT`] and a dash of an even
    /// number (at most [`MAX_DASH_LENGTHS`]) of lengths 0 to
    /// [`MAX_ART_EXTENT_PT`], not all 0, all finite. The error names the
    /// slot's field; [`Appearance::validate`] adds the slot's index.
    pub fn validate(&self) -> Result<(), ArtError> {
        let what = self.kind.name();
        self.paint
            .validate()
            .map_err(|e| ArtError::new(ArtField::SlotPaint, format!("{what}: {e}")))?;
        if !(self.opacity.is_finite() && (0.0..=1.0).contains(&self.opacity)) {
            return Err(ArtError::new(
                ArtField::SlotOpacity,
                format!("{what} opacity must be 0 to 1, not {}", self.opacity),
            ));
        }
        let SlotKind::Stroke {
            width_pt,
            dash,
            width_profile,
            markers,
            ..
        } = &self.kind
        else {
            return Ok(());
        };
        super::stroke_detail::validate_profile(width_profile)?;
        markers.validate()?;
        if !(width_pt.is_finite() && (0.0..=MAX_ART_EXTENT_PT).contains(width_pt)) {
            return Err(ArtError::new(
                ArtField::SlotWidthPt,
                format!("stroke width must be 0 to {MAX_ART_EXTENT_PT} pt, not {width_pt}"),
            ));
        }
        if let Some(dash) = dash {
            let lengths_ok = dash
                .iter()
                .all(|v| v.is_finite() && (0.0..=MAX_ART_EXTENT_PT).contains(v));
            if dash.is_empty()
                || dash.len() > MAX_DASH_LENGTHS
                || !dash.len().is_multiple_of(2)
                || !lengths_ok
                || dash.iter().all(|v| *v == 0.0)
            {
                return Err(ArtError::new(
                    ArtField::SlotDash,
                    format!(
                        "a dash is an even number (2 to {MAX_DASH_LENGTHS}) of dash and gap \
                         lengths, each 0 to {MAX_ART_EXTENT_PT} pt and not all 0, not {dash:?}"
                    ),
                ));
            }
        }
        Ok(())
    }

    /// The display-list stroke of a stroke slot that draws a line.
    fn ir_stroke(&self, paint: &mut dyn FnMut(&AppearanceSlot) -> dl::Paint) -> Option<dl::Stroke> {
        match &self.kind {
            SlotKind::Stroke {
                width_pt,
                cap,
                join,
                dash,
                align: StrokeAlign::Center,
                width_profile,
                markers,
            } if width_profile.is_empty() && markers.is_empty() && *width_pt > 0.0 => {
                Some(dl::Stroke {
                    paint: paint(self),
                    width: *width_pt as f32,
                    cap: *cap,
                    join: *join,
                    dash: dash.as_ref().map(|d| d.iter().map(|v| *v as f32).collect()),
                })
            }
            _ => None,
        }
    }
}

/// A node's fill and stroke slots, bottom first; none draws nothing. Then
/// its effects (#885), applied in order to what the slots draw.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Appearance {
    slots: Vec<AppearanceSlot>,
    pub(super) effects: Vec<Effect>,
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

    /// `slots`, bottom first, as given (not checked), without effects.
    pub fn from_slots(slots: Vec<AppearanceSlot>) -> Appearance {
        Appearance {
            slots,
            effects: Vec::new(),
        }
    }

    /// This appearance with `slots` instead of its own (not checked),
    /// keeping its effects (#885).
    pub fn with_slots(self, slots: Vec<AppearanceSlot>) -> Appearance {
        Appearance { slots, ..self }
    }

    /// The first fill slot painted with `fill`, or removed when `None`. A
    /// new first fill goes at the bottom, with id [`SlotId::LEGACY_FILL`]
    /// when no slot has it.
    pub fn with_fill(mut self, fill: Option<Paint>) -> Appearance {
        let at = self.slots.iter().position(|s| s.kind.is_fill());
        match (at, fill) {
            (Some(i), Some(paint)) => self.slots[i].paint = paint,
            (Some(i), None) => {
                self.slots.remove(i);
            }
            (None, Some(paint)) => {
                let id = self.unused(SlotId::LEGACY_FILL);
                self.slots
                    .insert(0, AppearanceSlot::new(id, SlotKind::Fill, paint));
            }
            (None, None) => {}
        }
        self
    }

    /// The first stroke slot given `stroke`'s paint and width (keeping its
    /// caps, joins, dash, opacity and blend), or removed when `None`. A new
    /// first stroke goes on top, with id [`SlotId::LEGACY_STROKE`] when no
    /// slot has it, butt caps and miter joins.
    pub fn with_stroke(mut self, stroke: Option<Stroke>) -> Appearance {
        let at = self.slots.iter().position(|s| !s.kind.is_fill());
        match (at, stroke) {
            (Some(i), Some(stroke)) => {
                let slot = &mut self.slots[i];
                slot.paint = stroke.paint;
                if let SlotKind::Stroke { width_pt, .. } = &mut slot.kind {
                    *width_pt = stroke.width_pt;
                }
            }
            (Some(i), None) => {
                self.slots.remove(i);
            }
            (None, Some(stroke)) => {
                let id = self.unused(SlotId::LEGACY_STROKE);
                self.slots.push(AppearanceSlot::new(
                    id,
                    SlotKind::stroke(stroke.width_pt),
                    stroke.paint,
                ));
            }
            (None, None) => {}
        }
        self
    }

    /// `id`, unless a slot has it already: then a fresh one.
    fn unused(&self, id: SlotId) -> SlotId {
        if self.slots.iter().any(|s| s.id == id) {
            SlotId::new()
        } else {
            id
        }
    }

    /// The first fill slot's paint.
    pub fn fill_paint(&self) -> Option<&Paint> {
        self.slots
            .iter()
            .find(|s| s.kind.is_fill())
            .map(|s| &s.paint)
    }

    /// The first fill slot's display-list paint
    /// ([`AppearanceSlot::ir_paint`]): what text is filled with, tagged
    /// with its CMYK or spot-ink value (#868).
    pub fn fill_ir_paint(&self) -> Option<dl::Paint> {
        self.slots
            .iter()
            .find(|s| s.kind.is_fill())
            .map(AppearanceSlot::ir_paint)
    }

    /// The first stroke slot's paint and width.
    pub fn stroke(&self) -> Option<Stroke> {
        self.slots.iter().find_map(|s| match &s.kind {
            SlotKind::Stroke { width_pt, .. } => Some(Stroke::new(s.paint.clone(), *width_pt)),
            SlotKind::Fill => None,
        })
    }

    /// Earliest reader that preserves every saved appearance slot and effect.
    pub(crate) fn required_reader(&self) -> u32 {
        if self.slots.iter().any(|slot| slot.kind.uses_stroke_detail()) {
            crate::project::STROKE_SCHEMA_VERSION
        } else if self.contains_surface_paint() {
            crate::project::ART_PAINT_SCHEMA_VERSION
        } else if self.contains_edge_effect() {
            crate::project::LAYER_EFFECT_SCHEMA_VERSION
        } else {
            crate::project::BASE_SCHEMA_VERSION
        }
    }

    pub(crate) fn contains_surface_paint(&self) -> bool {
        self.slots.iter().any(|slot| slot.paint.is_surface())
    }

    pub fn slots(&self) -> &[AppearanceSlot] {
        &self.slots
    }

    /// The slot `id`.
    pub fn slot(&self, id: SlotId) -> Option<&AppearanceSlot> {
        self.slots.iter().find(|s| s.id == id)
    }

    /// Every slot's paint, bottom first, disabled slots' too.
    pub fn paints(&self) -> impl Iterator<Item = &Paint> {
        self.slots.iter().map(|s| &s.paint)
    }

    /// Give slot `id` `paint`; `false` when there is no such slot.
    pub fn set_slot_paint(&mut self, id: SlotId, paint: Paint) -> bool {
        match self.slots.iter_mut().find(|s| s.id == id) {
            Some(slot) => {
                slot.paint = paint;
                true
            }
            None => false,
        }
    }

    /// The fill slots alone, in order: what a map frame draws under its map.
    pub fn fills_only(&self) -> Appearance {
        Appearance::from_slots(
            self.slots
                .iter()
                .filter(|s| s.kind.is_fill())
                .cloned()
                .collect(),
        )
    }

    /// The stroke slots alone, in order: a map frame's neatline.
    pub fn strokes_only(&self) -> Appearance {
        Appearance::from_slots(
            self.slots
                .iter()
                .filter(|s| !s.kind.is_fill())
                .cloned()
                .collect(),
        )
    }

    /// Whether any stroke slot, enabled or not, has a width or a dash that
    /// a transform's scale would change on the page.
    pub fn has_scalable_stroke(&self) -> bool {
        self.slots.iter().any(|s| {
            matches!(&s.kind, SlotKind::Stroke { width_pt, dash, width_profile, markers, .. }
                if *width_pt > 0.0 || dash.is_some() || width_profile.iter().any(|v| v[1] > 0.) || !markers.is_empty())
        })
    }

    /// This stack with every stroke slot's width and dash lengths, enabled
    /// or not, multiplied by `factor`: what keeps a whole stack's lines as
    /// wide on the page when a uniform scale by `1 / factor` is applied to
    /// its node (a casing stays a casing).
    pub fn with_strokes_scaled(&self, factor: f64) -> Appearance {
        let mut next = self.clone();
        for slot in &mut next.slots {
            if let SlotKind::Stroke {
                width_pt,
                dash,
                width_profile,
                markers,
                ..
            } = &mut slot.kind
            {
                *width_pt *= factor;
                for stop in width_profile {
                    stop[1] *= factor;
                }
                for marker in [&mut markers.start, &mut markers.end].into_iter().flatten() {
                    marker.size_pt *= factor;
                }
                if let Some(dash) = dash {
                    for v in dash.iter_mut() {
                        *v *= factor;
                    }
                }
            }
        }
        next
    }

    /// Width of the widest enabled centered constant-width slot. Detailed
    /// slots are hit-tested against the filled geometry they draw.
    pub fn widest_enabled_stroke_pt(&self) -> Option<f64> {
        self.slots
            .iter()
            .filter(|s| s.enabled && !s.kind.uses_stroke_detail())
            .filter_map(|s| match s.kind {
                SlotKind::Stroke { width_pt, .. } if width_pt > 0.0 => Some(width_pt),
                _ => None,
            })
            .reduce(f64::max)
    }

    /// The first fill and the first stroke when the stack is at most one
    /// plain fill with id [`SlotId::LEGACY_FILL`] under at most one plain,
    /// solid, centred, butt-capped and miter-joined stroke with id
    /// [`SlotId::LEGACY_STROKE`], neither overprinting (#868): the
    /// appearances `{"fill", "stroke"}` writes. `None` for any other stack.
    fn legacy(&self) -> Option<(Option<&Paint>, Option<Stroke>)> {
        let mut rest = self.slots.as_slice();
        let mut fill = None;
        if let [first, tail @ ..] = rest
            && first.id == SlotId::LEGACY_FILL
            && first.kind.is_fill()
            && first.is_plain()
            && !first.overprint
        {
            fill = Some(&first.paint);
            rest = tail;
        }
        let mut stroke = None;
        if let [first, tail @ ..] = rest
            && first.id == SlotId::LEGACY_STROKE
            && first.is_plain()
            && !first.overprint
            && let SlotKind::Stroke {
                width_pt,
                cap: LineCap::Butt,
                join: LineJoin::Miter,
                dash: None,
                align: StrokeAlign::Center,
                width_profile,
                markers,
            } = &first.kind
            && width_profile.is_empty()
            && markers.is_empty()
        {
            stroke = Some(Stroke::new(first.paint.clone(), *width_pt));
            rest = tail;
        }
        rest.is_empty().then_some((fill, stroke))
    }

    /// At most [`MAX_APPEARANCE_SLOTS`] slots with unique ids, each valid
    /// ([`AppearanceSlot::validate`]). A slot's error carries its index,
    /// except in the `{"fill", "stroke"}` form, whose errors are at
    /// [`ArtField::Fill`], [`ArtField::Stroke`] and
    /// [`ArtField::StrokeWidthPt`] as they were before #866. Then at most
    /// [`MAX_EFFECTS`] effects with unique ids, each valid
    /// ([`Effect::validate`]); an effect's error carries its index (#885).
    pub fn validate(&self) -> Result<(), ArtError> {
        self.validate_slots()?;
        effects::validate(&self.effects)
    }

    fn validate_slots(&self) -> Result<(), ArtError> {
        if self.slots.len() > MAX_APPEARANCE_SLOTS {
            return Err(ArtError::new(
                ArtField::Slots,
                format!(
                    "an appearance holds at most {MAX_APPEARANCE_SLOTS} slots, not {}",
                    self.slots.len()
                ),
            ));
        }
        let legacy = self.legacy().is_some();
        let mut ids = HashSet::with_capacity(self.slots.len());
        for (i, slot) in self.slots.iter().enumerate() {
            slot.validate().map_err(|e| {
                if !legacy {
                    return ArtError { slot: Some(i), ..e };
                }
                let field = match (e.field, &slot.kind) {
                    (ArtField::SlotPaint, SlotKind::Fill) => ArtField::Fill,
                    (ArtField::SlotPaint, SlotKind::Stroke { .. }) => ArtField::Stroke,
                    (ArtField::SlotWidthPt, _) => ArtField::StrokeWidthPt,
                    (field, _) => field,
                };
                ArtError { field, ..e }
            })?;
            if !ids.insert(slot.id) {
                return Err(ArtError::in_slot(
                    i,
                    ArtField::SlotId,
                    format!("slot id {} is used twice", slot.id),
                ));
            }
        }
        Ok(())
    }

    /// At most one fill slot, opaque, normal and enabled, and no stroke:
    /// what text draws, its glyphs coloured with one fill (#845). The
    /// error is at the slot that asks for more.
    pub(super) fn check_one_plain_fill(&self) -> Result<(), ArtError> {
        for (i, slot) in self.slots.iter().enumerate() {
            let refused = |field, what: &str| {
                Err(ArtError::in_slot(
                    i,
                    field,
                    format!("text takes one fill colour, {what}"),
                ))
            };
            if !slot.kind.is_fill() {
                return refused(ArtField::SlotKind, "and no stroke");
            }
            if i > 0 {
                return refused(ArtField::SlotKind, "not several");
            }
            if slot.opacity != 1.0 {
                return refused(ArtField::SlotOpacity, "fully opaque");
            }
            if slot.blend != BlendMode::Normal {
                return refused(ArtField::SlotBlend, "with the normal blend");
            }
            if !slot.enabled {
                return refused(ArtField::SlotEnabled, "enabled");
            }
        }
        Ok(())
    }
}

/// Exactly as it reads: `{"fill", "stroke"}` for the stacks it can hold
/// ([`Appearance::legacy`]) without effects, byte for byte as before #866,
/// and `{"slots": […]}` otherwise, with `"effects": […]` after the slots
/// when there are any (#885).
impl Serialize for Appearance {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Legacy<'a> {
            fill: Option<&'a Paint>,
            stroke: Option<Stroke>,
        }
        #[derive(Serialize)]
        struct Slots<'a> {
            slots: &'a [AppearanceSlot],
            #[serde(skip_serializing_if = "<[Effect]>::is_empty")]
            effects: &'a [Effect],
        }
        match self.legacy() {
            Some((fill, stroke)) if self.effects.is_empty() => {
                Legacy { fill, stroke }.serialize(serializer)
            }
            _ => Slots {
                slots: &self.slots,
                effects: &self.effects,
            }
            .serialize(serializer),
        }
    }
}

/// `Some(value)` for a field that is present, `null` included.
fn present<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}

/// Either form: `{"fill", "stroke"}` (each optional, `null` for none), its
/// slots given the legacy ids, or `{"slots": […]}`; not both. Either may
/// carry `"effects": […]` (#885).
impl<'de> Deserialize<'de> for Appearance {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            #[serde(default, deserialize_with = "present")]
            fill: Option<Option<Paint>>,
            #[serde(default, deserialize_with = "present")]
            stroke: Option<Option<Stroke>>,
            #[serde(default)]
            slots: Option<Vec<AppearanceSlot>>,
            #[serde(default)]
            effects: Vec<Effect>,
        }
        let wire = Wire::deserialize(deserializer)?;
        let appearance = match wire.slots {
            Some(_) if wire.fill.is_some() || wire.stroke.is_some() => {
                return Err(serde::de::Error::custom(
                    "an appearance gives slots, or fill and stroke, not both",
                ));
            }
            Some(slots) => Appearance::from_slots(slots),
            None => Appearance::none()
                .with_fill(wire.fill.flatten())
                .with_stroke(wire.stroke.flatten()),
        };
        Ok(appearance.with_effects(wire.effects))
    }
}

impl schemars::JsonSchema for Appearance {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Appearance".into()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        let paint = generator.subschema_for::<Paint>();
        let stroke = generator.subschema_for::<Stroke>();
        let slot = generator.subschema_for::<AppearanceSlot>();
        let effect = generator.subschema_for::<Effect>();
        let effects = schemars::json_schema!({
            "type": "array",
            "items": effect,
            "maxItems": MAX_EFFECTS,
            "default": [],
        });
        schemars::json_schema!({
            "description": "How a node is painted: at most one fill under at most one stroke as {fill, stroke} (each optional, null for none), or any stack of fill and stroke slots as {slots: [...]}, bottom first (#866); either with its effects, applied in order, as effects: [...] (#885).",
            "anyOf": [
                {
                    "type": "object",
                    "properties": {
                        "fill": {"anyOf": [paint, {"type": "null"}], "default": null},
                        "stroke": {"anyOf": [stroke, {"type": "null"}], "default": null},
                        "effects": effects.clone(),
                    },
                    "additionalProperties": false,
                },
                {
                    "type": "object",
                    "properties": {
                        "slots": {
                            "type": "array",
                            "items": slot,
                            "maxItems": MAX_APPEARANCE_SLOTS,
                        },
                        "effects": effects,
                    },
                    "required": ["slots"],
                    "additionalProperties": false,
                },
            ],
        })
    }
}

/// The display-list items of `appearance`'s slots, bottom first: `make`
/// draws the kind's geometry with a fill, a stroke or both, as
/// [`ArtKind::to_items`](super::ArtKind::to_items) always did for a fill
/// and a stroke. A disabled slot and a stroke 0 wide draw nothing. A fill
/// slot directly under a stroke slot (among those drawn), both opaque with
/// the normal blend, is one `make(fill, stroke)` call; every other slot is
/// one call of its own, wrapped in a [`Group`] with its opacity and blend
/// mode when they are not the defaults, so it composites as a whole (every
/// backend isolates such a group).
pub(super) fn layer_items(
    appearance: &Appearance,
    make: impl Fn(Option<dl::Paint>, Option<dl::Stroke>) -> Vec<Item>,
) -> Vec<Item> {
    layer_items_with(appearance, &mut AppearanceSlot::ir_paint, make, |_, _| {
        Vec::new()
    })
}

pub(super) fn layer_items_with(
    appearance: &Appearance,
    paint: &mut dyn FnMut(&AppearanceSlot) -> dl::Paint,
    make: impl Fn(Option<dl::Paint>, Option<dl::Stroke>) -> Vec<Item>,
    detailed: impl Fn(&AppearanceSlot, dl::Paint) -> Vec<Item>,
) -> Vec<Item> {
    let drawn: Vec<&AppearanceSlot> = appearance
        .slots
        .iter()
        .filter(|s| {
            s.enabled
                && (s.kind.is_fill()
                    || s.kind.uses_stroke_detail()
                    || matches!(s.kind, SlotKind::Stroke { width_pt, .. } if width_pt > 0.0))
        })
        .collect();
    let mut items = Vec::new();
    let mut i = 0;
    while i < drawn.len() {
        let slot = drawn[i];
        let fill = slot.kind.is_fill().then(|| paint(slot));
        if fill.is_some()
            && slot.is_plain()
            && let Some(next) = drawn.get(i + 1)
            && next.is_plain()
            && let Some(stroke) = next.ir_stroke(paint)
        {
            items.extend(make(fill, Some(stroke)));
            i += 2;
            continue;
        }
        let own = if slot.kind.uses_stroke_detail() {
            detailed(slot, paint(slot))
        } else {
            make(fill, slot.ir_stroke(paint))
        };
        if slot.is_plain() {
            items.extend(own);
        } else if !own.is_empty() {
            items.push(Item::Group(Group {
                opacity: slot.opacity as f32,
                blend: slot.blend,
                items: own,
                ..Group::default()
            }));
        }
        i += 1;
    }
    items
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

    fn slot(kind: SlotKind, color: Color) -> AppearanceSlot {
        AppearanceSlot::new(SlotId::new(), kind, Paint::solid(color))
    }

    /// Five slots: a fill, a dashed round-capped stroke at half opacity, a
    /// multiplied fill, a disabled stroke and a plain stroke on top.
    fn five() -> Appearance {
        Appearance::from_slots(vec![
            slot(SlotKind::Fill, Color::rgb(0x44, 0xaa, 0x77)),
            AppearanceSlot {
                opacity: 0.5,
                ..slot(
                    SlotKind::Stroke {
                        width_pt: 4.0,
                        cap: LineCap::Round,
                        join: LineJoin::Bevel,
                        dash: Some(vec![6.0, 2.0]),
                        align: StrokeAlign::Center,
                        width_profile: Vec::new(),
                        markers: Default::default(),
                    },
                    Color::WHITE,
                )
            },
            AppearanceSlot {
                blend: BlendMode::Multiply,
                ..slot(SlotKind::Fill, Color::rgb(0xcc, 0x33, 0x33))
            },
            AppearanceSlot {
                enabled: false,
                ..slot(SlotKind::stroke(8.0), Color::BLACK)
            },
            slot(SlotKind::stroke(2.0), Color::rgb(0x33, 0x33, 0x33)),
        ])
    }

    #[test]
    fn legacy_appearances_keep_their_json_and_their_slot_ids() {
        for json in [
            r#"{"fill":null,"stroke":null}"#,
            r##"{"fill":{"type":"solid","color":"#cc3333"},"stroke":null}"##,
            r##"{"fill":null,"stroke":{"paint":{"type":"solid","color":"#000000"},"width_pt":0.5}}"##,
            r##"{"fill":{"type":"solid","color":"#cc3333"},"stroke":{"paint":{"type":"solid","color":"#000000"},"width_pt":0.0}}"##,
        ] {
            let appearance: Appearance = serde_json::from_str(json).unwrap();
            assert_eq!(serde_json::to_string(&appearance).unwrap(), json);
        }
        // Absent fields read as none; the fill is below the stroke.
        let read: Appearance = serde_json::from_str(
            r##"{"stroke":{"paint":{"type":"solid","color":"#000000"},"width_pt":1.0},"fill":{"type":"solid","color":"#ffffff"}}"##,
        )
        .unwrap();
        let ids: Vec<SlotId> = read.slots().iter().map(|s| s.id).collect();
        assert_eq!(ids, [SlotId::LEGACY_FILL, SlotId::LEGACY_STROKE]);
        assert_eq!(
            SlotId::LEGACY_FILL.to_string(),
            "00000000-0000-4000-8000-000000000001"
        );
        assert_eq!(
            SlotId::LEGACY_STROKE.to_string(),
            "00000000-0000-4000-8000-000000000002"
        );
        assert_eq!(
            read.slots()[1].kind,
            SlotKind::stroke(1.0),
            "butt caps and miter joins, as art strokes always drew"
        );
        assert_eq!(
            serde_json::from_str::<Appearance>("{}").unwrap(),
            Appearance::none()
        );
        // The constructors make the same stack.
        assert_eq!(
            Appearance::fill(Paint::solid(Color::WHITE))
                .with_stroke(Some(Stroke::solid(Color::BLACK, 1.0))),
            read
        );
    }

    #[test]
    fn a_stack_writes_its_slots_and_reads_back_exactly() {
        let five = five();
        five.validate().unwrap();
        let json = serde_json::to_value(&five).unwrap();
        assert_eq!(json.as_object().unwrap().len(), 1, "{json}");
        assert_eq!(json["slots"].as_array().unwrap().len(), 5);
        assert_eq!(
            json["slots"][1]["kind"],
            serde_json::json!({"type": "stroke", "width_pt": 4.0, "cap": "round",
                "join": "bevel", "dash": [6.0, 2.0], "align": "center"})
        );
        assert_eq!(
            json["slots"][4]["kind"],
            serde_json::json!({"type": "stroke", "width_pt": 2.0, "cap": "butt",
                "join": "miter", "align": "center"})
        );
        assert_eq!(json["slots"][2]["blend"], "multiply");
        assert_eq!(json["slots"][3]["enabled"], false);
        assert_eq!(json["slots"][0]["opacity"], 1.0);
        let back: Appearance = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(back, five);
        assert_eq!(serde_json::to_value(&back).unwrap(), json);
        // The accessors read the first fill and the first stroke.
        assert_eq!(five.fill_paint(), Some(&five.slots()[0].paint));
        assert_eq!(five.stroke(), Some(Stroke::solid(Color::WHITE, 4.0)));
        assert_eq!(five.paints().count(), 5);
        assert_eq!(five.widest_enabled_stroke_pt(), Some(4.0));
        assert_eq!(five.fills_only().slots().len(), 2);
        assert_eq!(five.strokes_only().slots().len(), 3);
        // Optional slot fields default on read; a stack of legacy-looking
        // slots that is not the legacy stack keeps the slots form.
        let short: Appearance = serde_json::from_str(&format!(
            r##"{{"slots":[{{"id":"{}","kind":{{"type":"stroke","width_pt":1}},"paint":{{"type":"solid","color":"#000000"}}}}]}}"##,
            SlotId::LEGACY_FILL
        ))
        .unwrap();
        assert_eq!(short.slots()[0].kind, SlotKind::stroke(1.0));
        assert!((short.slots()[0].enabled, short.slots()[0].opacity) == (true, 1.0));
        assert!(
            serde_json::to_string(&short)
                .unwrap()
                .starts_with(r#"{"slots":"#)
        );
        // A legacy stack given as slots is written in the legacy form.
        let legacy = Appearance::fill(Paint::solid(Color::WHITE));
        let as_slots = serde_json::json!({"slots": serde_json::to_value(legacy.slots()).unwrap()});
        let read: Appearance = serde_json::from_value(as_slots).unwrap();
        assert_eq!(
            serde_json::to_string(&read).unwrap(),
            r##"{"fill":{"type":"solid","color":"#ffffff"},"stroke":null}"##
        );
    }

    #[test]
    fn both_forms_or_unknown_fields_are_refused() {
        for bad in [
            r#"{"fill":null,"slots":[]}"#,
            r#"{"stack":[]}"#,
            r##"{"slots":[{"id":"00000000-0000-4000-8000-000000000001","kind":{"type":"fill"},"paint":{"type":"solid","color":"#000000"},"glow":1}]}"##,
            r##"{"slots":[{"id":"00000000-0000-4000-8000-000000000001","kind":{"type":"stroke","width_pt":1,"alignment":"inside"},"paint":{"type":"solid","color":"#000000"}}]}"##,
            r##"{"slots":[{"id":"00000000-0000-4000-8000-000000000001","kind":{"type":"stroke","width_pt":1,"align":"diagonal"},"paint":{"type":"solid","color":"#000000"}}]}"##,
            r##"{"slots":[{"id":"00000000-0000-4000-8000-000000000001","kind":{"type":"hatch"},"paint":{"type":"solid","color":"#000000"}}]}"##,
        ] {
            assert!(serde_json::from_str::<Appearance>(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn with_fill_and_with_stroke_edit_the_first_fill_and_stroke() {
        let five = five();
        let red = Paint::solid(Color::rgb(0xff, 0, 0));
        let edited = five
            .clone()
            .with_fill(Some(red.clone()))
            .with_stroke(Some(Stroke::new(red.clone(), 3.0)));
        assert_eq!(edited.slots().len(), 5);
        assert_eq!(edited.slots()[0].paint, red);
        assert_eq!(edited.slots()[1].paint, red);
        let SlotKind::Stroke {
            width_pt,
            cap,
            dash,
            ..
        } = &edited.slots()[1].kind
        else {
            panic!("a stroke");
        };
        assert_eq!(
            (*width_pt, *cap, dash.is_some()),
            (3.0, LineCap::Round, true)
        );
        assert_eq!(edited.slots()[1].opacity, 0.5, "the slot keeps its look");
        assert_eq!(edited.slots()[2..], five.slots()[2..]);
        // None removes the first fill and the first stroke only.
        let fewer = five.clone().with_fill(None).with_stroke(None);
        assert_eq!(fewer.slots(), &five.slots()[2..]);
        // A new first stroke goes on top, a new first fill at the bottom.
        let only_fills = five.fills_only();
        let stroked = only_fills
            .clone()
            .with_stroke(Some(Stroke::solid(Color::BLACK, 1.0)));
        assert_eq!(stroked.slots().last().unwrap().id, SlotId::LEGACY_STROKE);
        let filled = five.strokes_only().with_fill(Some(red));
        assert_eq!(filled.slots()[0].id, SlotId::LEGACY_FILL);
    }

    #[test]
    fn invalid_slots_are_refused_at_their_index_and_field() {
        let refused = |appearance: &Appearance| {
            let e = appearance.validate().unwrap_err();
            (e.slot, e.field)
        };
        let mut slots = five().slots().to_vec();
        slots[2].opacity = 1.5;
        assert_eq!(
            refused(&Appearance::from_slots(slots)),
            (Some(2), ArtField::SlotOpacity)
        );
        for dash in [
            vec![],
            vec![1.0],
            vec![0.0, 0.0],
            vec![1.0, -1.0],
            vec![f64::NAN, 1.0],
        ] {
            let mut slots = five().slots().to_vec();
            if let SlotKind::Stroke { dash: d, .. } = &mut slots[1].kind {
                *d = Some(dash.clone());
            }
            assert_eq!(
                refused(&Appearance::from_slots(slots)),
                (Some(1), ArtField::SlotDash),
                "{dash:?}"
            );
        }
        let mut slots = five().slots().to_vec();
        slots[4].kind = SlotKind::stroke(-1.0);
        assert_eq!(
            refused(&Appearance::from_slots(slots)),
            (Some(4), ArtField::SlotWidthPt)
        );
        let mut slots = five().slots().to_vec();
        slots[3].paint = Paint::from_value(ColorValue::cmyk(0.0, 0.0, 0.0, 101.0));
        assert_eq!(
            refused(&Appearance::from_slots(slots)),
            (Some(3), ArtField::SlotPaint)
        );
        let mut slots = five().slots().to_vec();
        slots[4].id = slots[0].id;
        assert_eq!(
            refused(&Appearance::from_slots(slots)),
            (Some(4), ArtField::SlotId)
        );
        let many = vec![slot(SlotKind::Fill, Color::BLACK); MAX_APPEARANCE_SLOTS + 1];
        assert_eq!(
            refused(&Appearance::from_slots(many)),
            (None, ArtField::Slots)
        );
        // The legacy form reports at the fields it always did.
        let wide = Appearance::none().with_stroke(Some(Stroke::solid(Color::BLACK, -1.0)));
        assert_eq!(refused(&wide), (None, ArtField::StrokeWidthPt));
    }

    /// A path item's fill colour, and its stroke's width and colour.
    type Drawn = (Option<Color>, Option<(f32, Color)>);

    fn paths(items: &[Item]) -> Vec<Drawn> {
        items
            .iter()
            .map(|i| match i {
                Item::Path(p) => (
                    p.fill.as_ref().map(|f| f.color),
                    p.stroke.as_ref().map(|s| (s.width, s.paint.color)),
                ),
                other => panic!("{other:?}"),
            })
            .collect()
    }

    fn square(fill: Option<dl::Paint>, stroke: Option<dl::Stroke>) -> Vec<Item> {
        vec![Item::Path(dl::PathItem {
            path: dl::Path::new(),
            fill,
            stroke,
            feature: None,
        })]
    }

    #[test]
    fn slots_compile_in_order_and_a_plain_fill_and_stroke_coalesce() {
        let legacy = Appearance::fill(Paint::solid(Color::WHITE))
            .with_stroke(Some(Stroke::solid(Color::BLACK, 1.0)));
        assert_eq!(
            paths(&layer_items(&legacy, square)),
            [(Some(Color::WHITE), Some((1.0, Color::BLACK)))]
        );
        // A cased line: the wide white stroke under the narrow grey one.
        let grey = Color::rgb(0x33, 0x33, 0x33);
        let cased = Appearance::from_slots(vec![
            slot(SlotKind::stroke(4.0), Color::WHITE),
            slot(SlotKind::stroke(2.0), grey),
        ]);
        assert_eq!(
            paths(&layer_items(&cased, square)),
            [(None, Some((4.0, Color::WHITE))), (None, Some((2.0, grey)))]
        );
        // The five: the fill and the half-opaque stroke apart, the latter
        // in a group; the multiplied fill in a group; the disabled stroke
        // absent; the top stroke last.
        let items = layer_items(&five(), square);
        assert_eq!(items.len(), 4, "{items:?}");
        assert_eq!(
            paths(&items[..1]),
            [(Some(Color::rgb(0x44, 0xaa, 0x77)), None)]
        );
        let Item::Group(half) = &items[1] else {
            panic!("{:?}", items[1]);
        };
        assert_eq!((half.opacity, half.blend), (0.5, BlendMode::Normal));
        assert_eq!(paths(&half.items), [(None, Some((4.0, Color::WHITE)))]);
        let Item::Path(dashed) = &half.items[0] else {
            unreachable!()
        };
        let stroke = dashed.stroke.as_ref().unwrap();
        assert_eq!(
            (stroke.cap, stroke.join, stroke.dash.clone()),
            (LineCap::Round, LineJoin::Bevel, Some(vec![6.0, 2.0]))
        );
        let Item::Group(multiplied) = &items[2] else {
            panic!("{:?}", items[2]);
        };
        assert_eq!(
            (multiplied.opacity, multiplied.blend),
            (1.0, BlendMode::Multiply)
        );
        assert_eq!(paths(&items[3..]), [(None, Some((2.0, grey)))]);
        // A disabled slot is absent, and enabling it brings it back.
        let all_off = Appearance::from_slots(
            five()
                .slots()
                .iter()
                .map(|s| AppearanceSlot {
                    enabled: false,
                    ..s.clone()
                })
                .collect(),
        );
        assert!(layer_items(&all_off, square).is_empty());
        assert_eq!(all_off.widest_enabled_stroke_pt(), None);
        // A fill under a disabled stroke under a plain stroke coalesces
        // with the plain one: they draw in that order either way.
        let mut skip = five().slots().to_vec();
        skip.drain(1..3);
        let skip = Appearance::from_slots(skip);
        assert_eq!(
            paths(&layer_items(&skip, square)),
            [(Some(Color::rgb(0x44, 0xaa, 0x77)), Some((2.0, grey)))]
        );
    }

    /// An overprinting slot (#868) leaves the `{"fill", "stroke"}` form and
    /// writes `"overprint": true`; without it the JSON is as before.
    #[test]
    fn overprint_is_written_only_when_set_and_leaves_the_legacy_form() {
        let navy = Paint::from_value(ColorValue::cmyk(100.0, 72.0, 0.0, 6.0));
        let legacy =
            Appearance::fill(navy.clone()).with_stroke(Some(Stroke::solid(Color::BLACK, 1.0)));
        let json = serde_json::to_string(&legacy).unwrap();
        assert!(
            json.starts_with(r#"{"fill":"#) && !json.contains("overprint"),
            "{json}"
        );
        let mut slots = legacy.slots().to_vec();
        slots[1].overprint = true;
        let over = Appearance::from_slots(slots);
        let json = serde_json::to_string(&over).unwrap();
        assert!(json.starts_with(r#"{"slots":"#), "{json}");
        assert_eq!(json.matches(r#""overprint":true"#).count(), 1, "{json}");
        let read: Appearance = serde_json::from_str(&json).unwrap();
        assert_eq!(read, over);
        assert!(read.slots()[1].overprint && !read.slots()[0].overprint);
    }

    /// Display-list paints carry the CMYK or spot value and the overprint
    /// flag; sRGB stays untagged, so an sRGB list is what it always was.
    #[test]
    fn ir_paints_are_tagged_with_cmyk_and_spot_values() {
        let navy = ColorValue::cmyk(100.0, 72.0, 0.0, 6.0);
        let blue = ColorValue::spot("Reflex Blue", 40.0, ColorValue::cmyk(100.0, 73.0, 0.0, 2.0));
        let red = Color::rgb(0xcc, 0x33, 0x33);
        let appearance = Appearance::from_slots(vec![
            slot(SlotKind::Fill, red),
            AppearanceSlot::new(
                SlotId::new(),
                SlotKind::Fill,
                Paint::from_value(navy.clone()),
            ),
            AppearanceSlot {
                overprint: true,
                ..AppearanceSlot::new(
                    SlotId::new(),
                    SlotKind::stroke(2.0),
                    Paint::from_value(blue.clone()),
                )
            },
        ]);
        let items = layer_items(&appearance, square);
        let paint = |i: usize| -> (Option<dl::Paint>, Option<dl::Paint>) {
            match &items[i] {
                Item::Path(p) => (p.fill.clone(), p.stroke.as_ref().map(|s| s.paint.clone())),
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(paint(0), (Some(dl::Paint::from(red)), None));
        let (fill, stroke) = paint(1);
        let fill = fill.unwrap();
        assert_eq!(fill.tagged.as_deref(), Some(&navy));
        assert_eq!(fill.color, Color::from(&navy));
        assert!(!fill.overprint);
        let stroke = stroke.unwrap();
        assert_eq!(stroke.tagged.as_deref(), Some(&blue));
        assert!(stroke.overprint);
        assert_eq!(appearance.fill_ir_paint(), Some(dl::Paint::from(red)));
    }
}
