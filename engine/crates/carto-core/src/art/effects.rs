//! Non-destructive shadows, glows and Gaussian blurs of artwork and map
//! layers (#885, #891), sized in points, each with a
//! stable id and an enabled flag, kept in the node's [`Appearance`] after
//! its fill and stroke slots.
//!
//! # Sizes
//!
//! Every length is in points of the space the node is placed in (the page
//! for a top-level node, its group's space inside a group), not the node's
//! own: the page compiler (`carto_render::effects`) applies the effects to
//! the node's drawing as placed, so a shadow keeps its page direction and
//! length when the node is rotated or scaled, and a resolution never
//! changes them: a backend maps them to pixels through its own transform.
//!
//! Drop shadow and blur softness follow the CSS convention for a
//! shadow's blur: the Gaussian's standard deviation σ is half the given
//! length, `σ = blur_pt / 2` and `σ = radius_pt / 2`. The length is then
//! the width over which a straight edge goes from 15.9 % to 84.1 % (from
//! −σ to +σ), and the effect reaches about `1.5 × length` past the edge
//! (3σ, [`crate::display_list::EFFECT_REACH_SIGMAS`]).
//!
//! # Order and output
//!
//! Effects apply in order, each to what the one before produced, starting
//! from the node's drawing; a disabled effect is kept and draws nothing.
//! A shadow draws under the drawing it is of. The display list carries
//! them on a group ([`crate::display_list::Effect`]); the Skia backends
//! (raster and Metal) draw them as image filters, the SVG writer as a
//! `<filter>`, and PDF samples only the filtered region at the export DPI.
//!
//! An appearance without effects writes exactly the JSON it wrote before
//! #885; with effects it is `{"slots": […], "effects": […]}`.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use super::{Appearance, ArtError, ArtField, EffectId};
use crate::color::ColorValue;
use crate::display_list as dl;
use crate::style::Color;

/// The most effects one appearance holds.
pub const MAX_EFFECTS: usize = 16;

/// The largest shadow offset (on each axis), shadow blur or blur radius,
/// in points: two inches, so that what an effect draws stays within a
/// bounded halo of its node.
pub const MAX_EFFECT_EXTENT_PT: f64 = 144.0;

fn one() -> f64 {
    1.0
}

fn yes() -> bool {
    true
}

/// Physical size sets the full-strength edge and its soft tail. A choke of
/// zero uses the entire size for blur. At one the edge is entirely hard.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EdgeLight {
    pub size_pt: f64,
    #[serde(default)]
    pub choke: f64,
    pub color: ColorValue,
    #[serde(default = "one")]
    pub opacity: f64,
    #[serde(default)]
    pub blend: dl::BlendMode,
}

/// What an effect does.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum EffectKind {
    /// A shadow of the drawing's shape, moved by `dx_pt`, `dy_pt` (y down)
    /// and softened by `blur_pt` (σ = `blur_pt` / 2), painted `color` at
    /// `opacity` under the drawing.
    DropShadow {
        /// −[`MAX_EFFECT_EXTENT_PT`] to [`MAX_EFFECT_EXTENT_PT`].
        dx_pt: f64,
        /// −[`MAX_EFFECT_EXTENT_PT`] to [`MAX_EFFECT_EXTENT_PT`].
        dy_pt: f64,
        /// 0 (a hard shadow) to [`MAX_EFFECT_EXTENT_PT`].
        blur_pt: f64,
        color: ColorValue,
        /// 0 to 1; 1 when absent.
        #[serde(default = "one")]
        opacity: f64,
    },
    InnerShadow {
        dx_pt: f64,
        dy_pt: f64,
        #[serde(flatten)]
        light: EdgeLight,
    },
    InnerGlow(EdgeLight),
    OuterGlow(EdgeLight),
    /// The drawing softened by a Gaussian blur, σ = `radius_pt` / 2.
    Blur {
        /// 0 (no blur) to [`MAX_EFFECT_EXTENT_PT`].
        radius_pt: f64,
    },
}

impl EffectKind {
    /// A drop shadow.
    pub fn drop_shadow(
        dx_pt: f64,
        dy_pt: f64,
        blur_pt: f64,
        color: ColorValue,
        opacity: f64,
    ) -> EffectKind {
        EffectKind::DropShadow {
            dx_pt,
            dy_pt,
            blur_pt,
            color,
            opacity,
        }
    }

    /// A Gaussian blur.
    pub fn blur(radius_pt: f64) -> EffectKind {
        EffectKind::Blur { radius_pt }
    }

    /// The persisted effect type.
    pub fn name(&self) -> &'static str {
        match self {
            EffectKind::DropShadow { .. } => "drop_shadow",
            EffectKind::Blur { .. } => "blur",
            EffectKind::InnerShadow { .. } => "inner_shadow",
            EffectKind::InnerGlow(_) => "inner_glow",
            EffectKind::OuterGlow(_) => "outer_glow",
        }
    }

    /// The display-list effect: σ = length / 2, the shadow's opacity in its
    /// colour's alpha.
    fn to_ir(&self) -> dl::Effect {
        match self {
            EffectKind::DropShadow {
                dx_pt,
                dy_pt,
                blur_pt,
                color,
                opacity,
            } => {
                let c = Color::from(color);
                let alpha = (f64::from(c.a) * opacity.clamp(0.0, 1.0)).round() as u8;
                dl::Effect::DropShadow {
                    offset: [*dx_pt as f32, *dy_pt as f32],
                    sigma: (*blur_pt / 2.0) as f32,
                    color: Color { a: alpha, ..c },
                }
            }
            EffectKind::InnerShadow { light, .. }
            | EffectKind::InnerGlow(light)
            | EffectKind::OuterGlow(light) => {
                let offset = match self {
                    EffectKind::InnerShadow { dx_pt, dy_pt, .. } => [*dx_pt as f32, *dy_pt as f32],
                    _ => [0.0; 2],
                };
                let color = Color::from(&light.color);
                dl::Effect::EdgeLight {
                    inner: !matches!(self, EffectKind::OuterGlow(_)),
                    offset,
                    spread: (light.size_pt * light.choke) as f32,
                    sigma: (light.size_pt * (1.0 - light.choke) / 2.0) as f32,
                    color: Color {
                        a: (f64::from(color.a) * light.opacity).round() as u8,
                        ..color
                    },
                    blend: light.blend,
                }
            }
            EffectKind::Blur { radius_pt } => dl::Effect::Blur {
                sigma: (*radius_pt / 2.0) as f32,
            },
        }
    }
}

/// One effect of an appearance: its stable id, whether it draws, and what
/// it does. Build it with [`Effect::new`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Effect {
    /// Stable within its appearance.
    id: EffectId,
    /// A disabled effect is kept but draws nothing; enabled when absent.
    #[serde(default = "yes")]
    enabled: bool,
    kind: EffectKind,
}

impl Effect {
    /// An enabled effect of `kind` with a fresh id.
    pub fn new(kind: EffectKind) -> Effect {
        Effect {
            id: EffectId::new(),
            enabled: true,
            kind,
        }
    }

    /// This effect with id `id`.
    pub fn with_id(self, id: EffectId) -> Effect {
        Effect { id, ..self }
    }

    /// This effect, enabled or not.
    pub fn with_enabled(self, enabled: bool) -> Effect {
        Effect { enabled, ..self }
    }

    /// This effect doing `kind`, with its id and enabled flag.
    pub fn with_kind(self, kind: EffectKind) -> Effect {
        Effect { kind, ..self }
    }

    pub fn id(&self) -> EffectId {
        self.id
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn kind(&self) -> &EffectKind {
        &self.kind
    }

    /// The colour this effect paints: a shadow's; a blur has none.
    pub fn color(&self) -> Option<&ColorValue> {
        match &self.kind {
            EffectKind::DropShadow { color, .. } => Some(color),
            EffectKind::InnerShadow { light, .. }
            | EffectKind::InnerGlow(light)
            | EffectKind::OuterGlow(light) => Some(&light.color),
            EffectKind::Blur { .. } => None,
        }
    }

    /// Lengths within ±[`MAX_EFFECT_EXTENT_PT`] (softness 0 to it), an
    /// opacity 0 to 1, a valid colour, all finite. The error names the
    /// effect's field; [`Appearance::validate`] adds the effect's index.
    pub fn validate(&self) -> Result<(), ArtError> {
        let length = |field: ArtField, v: f64, signed: bool| {
            let low = if signed { -MAX_EFFECT_EXTENT_PT } else { 0.0 };
            if v.is_finite() && (low..=MAX_EFFECT_EXTENT_PT).contains(&v) {
                Ok(())
            } else {
                Err(ArtError::new(
                    field,
                    format!(
                        "{} {} must be {low} to {MAX_EFFECT_EXTENT_PT} pt, not {v}",
                        self.kind.name().replace('_', " "),
                        field.name(),
                    ),
                ))
            }
        };
        match &self.kind {
            EffectKind::DropShadow {
                dx_pt,
                dy_pt,
                blur_pt,
                color,
                opacity,
            } => {
                length(ArtField::EffectDxPt, *dx_pt, true)?;
                length(ArtField::EffectDyPt, *dy_pt, true)?;
                length(ArtField::EffectBlurPt, *blur_pt, false)?;
                color.validate().map_err(|e| {
                    ArtError::new(ArtField::EffectColor, format!("drop shadow colour: {e}"))
                })?;
                if !(opacity.is_finite() && (0.0..=1.0).contains(opacity)) {
                    return Err(ArtError::new(
                        ArtField::EffectOpacity,
                        format!("drop shadow opacity must be 0 to 1, not {opacity}"),
                    ));
                }
                Ok(())
            }
            EffectKind::InnerShadow { light, .. }
            | EffectKind::InnerGlow(light)
            | EffectKind::OuterGlow(light) => {
                if let EffectKind::InnerShadow { dx_pt, dy_pt, .. } = &self.kind {
                    length(ArtField::EffectDxPt, *dx_pt, true)?;
                    length(ArtField::EffectDyPt, *dy_pt, true)?;
                }
                length(ArtField::EffectSizePt, light.size_pt, false)?;
                for (field, value) in [
                    (ArtField::EffectChoke, light.choke),
                    (ArtField::EffectOpacity, light.opacity),
                ] {
                    if !(0.0..=1.0).contains(&value) {
                        return Err(ArtError::new(
                            field,
                            format!("{} must be between 0 and 1", field.name()),
                        ));
                    }
                }
                light
                    .color
                    .validate()
                    .map_err(|e| ArtError::new(ArtField::EffectColor, e.to_string()))
            }
            EffectKind::Blur { radius_pt } => length(ArtField::EffectRadiusPt, *radius_pt, false),
        }
    }
}

/// Map scene effects operate on sRGB pixels. A CMYK value or a spot with a
/// CMYK alternate needs the artwork colour resolver before it can be drawn
/// or converted between working profiles. Disabled effects are persisted too.
pub fn validate_layer(effects: &[Effect]) -> Result<(), ArtError> {
    validate(effects)?;
    if let Some(i) = effects.iter().position(|effect| {
        effect
            .color()
            .and_then(crate::color_profile::cmyk_part)
            .is_some()
    }) {
        return Err(ArtError {
            effect: Some(i),
            ..ArtError::new(
                ArtField::EffectColor,
                "map-layer effects require sRGB or a spot ink with an sRGB alternate",
            )
        });
    }
    Ok(())
}

/// At most [`MAX_EFFECTS`] effects with unique ids, each valid; an
/// effect's error carries its index.
pub fn validate(effects: &[Effect]) -> Result<(), ArtError> {
    if effects.len() > MAX_EFFECTS {
        return Err(ArtError::new(
            ArtField::Effects,
            format!(
                "an appearance holds at most {MAX_EFFECTS} effects, not {}",
                effects.len()
            ),
        ));
    }
    let mut ids = HashSet::with_capacity(effects.len());
    for (i, effect) in effects.iter().enumerate() {
        effect.validate().map_err(|e| ArtError {
            effect: Some(i),
            ..e
        })?;
        if !ids.insert(effect.id) {
            return Err(ArtError {
                effect: Some(i),
                ..ArtError::new(
                    ArtField::EffectId,
                    format!("effect id {} is used twice", effect.id),
                )
            });
        }
    }
    Ok(())
}

/// The display-list effects of `effects`' enabled ones, in order.
pub fn ir_effects(effects: &[Effect]) -> Vec<dl::Effect> {
    effects
        .iter()
        .filter(|e| e.enabled)
        .map(|e| e.kind.to_ir())
        .collect()
}

/// How far the enabled `effects` draw past what they apply to,
/// `[left, top, right, bottom]` in points (each 0 or more): about 3σ of
/// each blur plus a shadow's offset ([`dl::effects_outset`]).
pub fn outset_pt(effects: &[Effect]) -> [f64; 4] {
    dl::effects_outset(&ir_effects(effects)).map(f64::from)
}

impl Appearance {
    pub(crate) fn contains_edge_effect(&self) -> bool {
        self.effects().iter().any(|effect| {
            matches!(
                effect.kind(),
                EffectKind::InnerShadow { .. }
                    | EffectKind::InnerGlow(_)
                    | EffectKind::OuterGlow(_)
            )
        })
    }

    /// The effects, in the order they apply.
    pub fn effects(&self) -> &[Effect] {
        &self.effects
    }

    /// The effect `id`.
    pub fn effect(&self, id: EffectId) -> Option<&Effect> {
        self.effects.iter().find(|e| e.id == id)
    }

    /// This appearance with `effects` instead of its own (not checked).
    pub fn with_effects(mut self, effects: Vec<Effect>) -> Appearance {
        self.effects = effects;
        self
    }

    /// The display-list effects of the enabled effects, in order: what the
    /// page compiler puts on the node's drawing.
    pub fn ir_effects(&self) -> Vec<dl::Effect> {
        ir_effects(&self.effects)
    }

    /// Paint effect `id` (a shadow) `value` instead of its colour, keeping
    /// everything else; `false` when there is no such effect or it paints
    /// no colour (a blur). Used by the colour-profile conversion (#860).
    pub fn set_effect_color(&mut self, id: EffectId, value: ColorValue) -> bool {
        match self.effects.iter_mut().find(|e| e.id == id) {
            Some(Effect {
                kind: EffectKind::DropShadow { color, .. },
                ..
            }) => {
                *color = value;
                true
            }
            Some(Effect {
                kind:
                    EffectKind::InnerShadow { light, .. }
                    | EffectKind::InnerGlow(light)
                    | EffectKind::OuterGlow(light),
                ..
            }) => {
                light.color = value;
                true
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::art::{Paint, SlotId, Stroke};

    fn shadow() -> Effect {
        Effect::new(EffectKind::drop_shadow(
            2.0,
            3.0,
            4.0,
            ColorValue::rgb(Color::BLACK),
            0.6,
        ))
    }

    #[test]
    fn effects_write_after_the_slots_and_read_back_exactly() {
        let legacy = Appearance::fill(Paint::solid(Color::WHITE))
            .with_stroke(Some(Stroke::solid(Color::BLACK, 1.0)));
        let before = serde_json::to_string(&legacy).unwrap();
        assert_eq!(
            before,
            r##"{"fill":{"type":"solid","color":"#ffffff"},"stroke":{"paint":{"type":"solid","color":"#000000"},"width_pt":1.0}}"##,
            "no effects: the JSON of before #885"
        );
        let blur = Effect::new(EffectKind::blur(3.0)).with_enabled(false);
        let with = legacy.clone().with_effects(vec![shadow(), blur.clone()]);
        with.validate().unwrap();
        let json = serde_json::to_value(&with).unwrap();
        assert_eq!(json.as_object().unwrap().len(), 2, "{json}");
        assert_eq!(json["slots"][0]["id"], SlotId::LEGACY_FILL.to_string());
        assert_eq!(
            json["effects"][0]["kind"],
            serde_json::json!({"type": "drop_shadow", "dx_pt": 2.0, "dy_pt": 3.0,
                "blur_pt": 4.0, "color": "#000000", "opacity": 0.6})
        );
        assert_eq!(
            json["effects"][1],
            serde_json::json!({"id": blur.id().to_string(), "enabled": false,
                "kind": {"type": "blur", "radius_pt": 3.0}})
        );
        let back: Appearance = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(back, with);
        assert_eq!(serde_json::to_value(&back).unwrap(), json);
        // Removing them writes the legacy form again, byte for byte.
        assert_eq!(
            serde_json::to_string(&back.with_effects(Vec::new())).unwrap(),
            before
        );
        // The legacy form may carry effects too; `enabled` and `opacity`
        // default on read.
        let read: Appearance = serde_json::from_str(&format!(
            r##"{{"fill":null,"stroke":null,"effects":[{{"id":"{}","kind":{{"type":"drop_shadow","dx_pt":1,"dy_pt":1,"blur_pt":0,"color":"#ff0000"}}}}]}}"##,
            blur.id()
        ))
        .unwrap();
        let effect = &read.effects()[0];
        assert!(effect.enabled());
        assert!(matches!(
            effect.kind(),
            EffectKind::DropShadow { opacity, .. } if *opacity == 1.0
        ));
        assert!(read.slots().is_empty());
        assert!(
            serde_json::to_string(&read)
                .unwrap()
                .starts_with(r#"{"slots":[],"effects":"#)
        );
    }

    #[test]
    fn unknown_effects_and_fields_are_refused() {
        for bad in [
            r#"{"slots":[],"effects":[{"id":"00000000-0000-4000-8000-000000000001","kind":{"type":"glow","radius_pt":1}}]}"#,
            r#"{"slots":[],"effects":[{"id":"00000000-0000-4000-8000-000000000001","kind":{"type":"blur","radius_pt":1,"sigma":1}}]}"#,
            r#"{"slots":[],"effects":[{"id":"00000000-0000-4000-8000-000000000001","kind":{"type":"blur","radius_pt":1},"z":1}]}"#,
            r#"{"slots":[],"effects":[{"kind":{"type":"blur","radius_pt":1}}]}"#,
        ] {
            assert!(serde_json::from_str::<Appearance>(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn invalid_effects_are_refused_at_their_index_and_field() {
        let refused = |effects: Vec<Effect>| {
            let e = Appearance::none()
                .with_effects(effects)
                .validate()
                .unwrap_err();
            (e.effect, e.field)
        };
        let kind = |dx, dy, blur, opacity| {
            Effect::new(EffectKind::drop_shadow(
                dx,
                dy,
                blur,
                ColorValue::rgb(Color::BLACK),
                opacity,
            ))
        };
        assert_eq!(
            refused(vec![shadow(), kind(145.0, 0.0, 1.0, 1.0)]),
            (Some(1), ArtField::EffectDxPt)
        );
        assert_eq!(
            refused(vec![kind(0.0, f64::NAN, 1.0, 1.0)]),
            (Some(0), ArtField::EffectDyPt)
        );
        assert_eq!(
            refused(vec![kind(0.0, 0.0, -1.0, 1.0)]),
            (Some(0), ArtField::EffectBlurPt)
        );
        assert_eq!(
            refused(vec![kind(-144.0, 144.0, 144.0, 1.5)]),
            (Some(0), ArtField::EffectOpacity)
        );
        let cmyk = Effect::new(EffectKind::drop_shadow(
            0.0,
            0.0,
            0.0,
            ColorValue::cmyk(0.0, 0.0, 0.0, 101.0),
            1.0,
        ));
        assert_eq!(refused(vec![cmyk]), (Some(0), ArtField::EffectColor));
        assert_eq!(
            refused(vec![Effect::new(EffectKind::blur(200.0))]),
            (Some(0), ArtField::EffectRadiusPt)
        );
        let twice = shadow();
        assert_eq!(
            refused(vec![twice.clone(), twice]),
            (Some(1), ArtField::EffectId)
        );
        assert_eq!(
            refused(vec![shadow(); MAX_EFFECTS + 1]),
            (None, ArtField::Effects)
        );
    }

    #[test]
    fn enabled_effects_compile_with_half_their_length_as_sigma() {
        let blur = Effect::new(EffectKind::blur(3.0));
        let off = Effect::new(EffectKind::blur(9.0)).with_enabled(false);
        let effects = [shadow(), off, blur];
        assert_eq!(
            ir_effects(&effects),
            [
                dl::Effect::DropShadow {
                    offset: [2.0, 3.0],
                    sigma: 2.0,
                    color: Color::rgba(0, 0, 0, 153),
                },
                dl::Effect::Blur { sigma: 1.5 },
            ]
        );
        // The shadow reaches 3σ = 6 pt past its moved copy (2, 3 pt away);
        // the blur then 4.5 pt further on every side.
        assert_eq!(outset_pt(&effects), [8.5, 7.5, 12.5, 13.5]);
        assert_eq!(outset_pt(&[]), [0.0; 4]);
    }
}
