//! A node's effects (#885): read its drop shadows and blurs, add one, edit
//! one and remove one. Each edit is one undo step through
//! `carto_core::command::SetArtAppearance`, labelled `Edit appearance of
//! “<name>”` like every other change to a node's appearance; the CLI
//! (`carto art effect`), the FFI (`Engine.art_effect_*`) and the
//! `art.effect.*` rows call these.
//!
//! Lengths are points in the space the node is placed in (page points for
//! a node on the page), σ half of each (`carto_core::art::effects`). A
//! refused value of the effect being added or edited is reported at the
//! argument that holds it (`/dx_pt`, `/blur_pt`, `/color`, …); one of
//! another effect at `/effects/<i>/<field>`. Every kind of node takes
//! effects, a group and a text included. A locked node refuses every edit.

use carto_core::art::{ArtError, ArtId, Effect, EffectId, EffectKind, effects};
use carto_core::color::ColorValue;
use carto_core::style::Color;
use serde::{Deserialize, Serialize};

use super::{invalid, refused};
use crate::{Session, SessionError, ValidationProblem};

/// A drop shadow's offset when none is given, in points: down and right.
pub const DEFAULT_SHADOW_OFFSET_PT: f64 = 2.0;
/// A drop shadow's blur, and a blur's radius, when none is given, in points.
pub const DEFAULT_EFFECT_SOFTNESS_PT: f64 = 4.0;
/// A drop shadow's opacity when none is given.
pub const DEFAULT_SHADOW_OPACITY: f64 = 0.5;

/// What a new effect does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EffectKindName {
    DropShadow,
    Blur,
}

/// A new effect: its kind, a drop shadow's offset, blur, colour and
/// opacity or a blur's radius, and optionally whether it is enabled and
/// its position among the effects. A field of the other kind is refused.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EffectSpec {
    pub kind: EffectKindName,
    /// A drop shadow's offset to the right, in points; 2 when absent.
    #[serde(default)]
    pub dx_pt: Option<f64>,
    /// A drop shadow's offset down, in points; 2 when absent.
    #[serde(default)]
    pub dy_pt: Option<f64>,
    /// A drop shadow's softness in points (σ = blur_pt / 2); 4 when absent.
    #[serde(default)]
    pub blur_pt: Option<f64>,
    /// A drop shadow's colour (a hex, or a CMYK or spot object); black
    /// when absent.
    #[serde(default)]
    pub color: Option<ColorValue>,
    /// A drop shadow's opacity, 0 to 1; 0.5 when absent.
    #[serde(default)]
    pub opacity: Option<f64>,
    /// A blur's radius in points (σ = radius_pt / 2); 4 when absent.
    #[serde(default)]
    pub radius_pt: Option<f64>,
    /// True when absent.
    #[serde(default)]
    pub enabled: Option<bool>,
    /// Zero-based position among the effects, in the order they apply,
    /// clamped to the end; last when absent.
    #[serde(default)]
    pub index: Option<usize>,
}

impl EffectSpec {
    /// An effect of `kind`, every option absent.
    pub fn new(kind: EffectKindName) -> EffectSpec {
        EffectSpec {
            kind,
            dx_pt: None,
            dy_pt: None,
            blur_pt: None,
            color: None,
            opacity: None,
            radius_pt: None,
            enabled: None,
            index: None,
        }
    }
}

/// A change to one effect; absent fields are left as they are. A field of
/// the other kind is refused.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct EffectPatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dx_pt: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dy_pt: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blur_pt: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<ColorValue>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opacity: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub radius_pt: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
}

/// A node's effects as `art.effect.get` reports them: whose they are and
/// the effects, in the order they apply, with how far they reach past the
/// node's drawing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct EffectRecord {
    pub art_id: ArtId,
    pub name: String,
    pub effects: Vec<Effect>,
    /// `[left, top, right, bottom]` in points: how far the enabled effects
    /// draw past the node's drawing (about 3σ of each blur plus a shadow's
    /// offset).
    pub outset_pt: [f64; 4],
}

fn missing_effect(effect_id: &str) -> SessionError {
    SessionError::Validation(vec![ValidationProblem {
        path: "/effect_id".into(),
        code: "missing_target".into(),
        message: format!("the appearance has no effect with the id {effect_id}"),
    }])
}

/// Refuse the fields given for the other kind, at the first one.
fn no_fields_of(other: &str, given: &[(bool, &str)]) -> Result<(), SessionError> {
    match given.iter().find(|(given, _)| *given) {
        Some((_, field)) => Err(invalid(
            &format!("/{field}"),
            format!("a {other} has no {field}"),
        )),
        None => Ok(()),
    }
}

/// A refused effect value: at `/<field>` when it is in the effect at
/// `edited` (the one being added or edited) or in none, at
/// `/effects/<i>/<field>` in another effect.
fn effect_refusal(e: ArtError, edited: Option<usize>) -> SessionError {
    let effect = e.effect.filter(|i| Some(*i) != edited);
    refused("", ArtError { effect, ..e })
}

/// The index of effect `effect_id` among `effects`, or `missing_target` at
/// `/effect_id`.
fn effect_index(effects: &[Effect], effect_id: &str) -> Result<usize, SessionError> {
    let id = effect_id
        .trim()
        .parse::<EffectId>()
        .map_err(|_| missing_effect(effect_id))?;
    effects
        .iter()
        .position(|e| e.id() == id)
        .ok_or_else(|| missing_effect(effect_id))
}

impl Session {
    /// The effects of artwork `art_id`, in the order they apply.
    pub fn art_effect_get(&self, art_id: &str) -> Result<EffectRecord, SessionError> {
        let id = self.existing_art(art_id)?;
        let node = self.project.art(id).expect("checked above");
        let list = node.appearance.effects().to_vec();
        Ok(EffectRecord {
            art_id: id,
            name: node.name.clone(),
            outset_pt: effects::outset_pt(&list),
            effects: list,
        })
    }

    /// Add an effect to artwork `art_id` as one undo step, and return it
    /// with its new id. Refused for a locked node.
    pub fn art_effect_add(
        &mut self,
        art_id: &str,
        spec: EffectSpec,
    ) -> Result<Effect, SessionError> {
        let id = self.existing_art(art_id)?;
        self.check_art_unlocked(id)?;
        let kind = match spec.kind {
            EffectKindName::DropShadow => {
                no_fields_of("drop shadow", &[(spec.radius_pt.is_some(), "radius_pt")])?;
                EffectKind::drop_shadow(
                    spec.dx_pt.unwrap_or(DEFAULT_SHADOW_OFFSET_PT),
                    spec.dy_pt.unwrap_or(DEFAULT_SHADOW_OFFSET_PT),
                    spec.blur_pt.unwrap_or(DEFAULT_EFFECT_SOFTNESS_PT),
                    spec.color.unwrap_or(ColorValue::rgb(Color::BLACK)),
                    spec.opacity.unwrap_or(DEFAULT_SHADOW_OPACITY),
                )
            }
            EffectKindName::Blur => {
                no_fields_of(
                    "blur",
                    &[
                        (spec.dx_pt.is_some(), "dx_pt"),
                        (spec.dy_pt.is_some(), "dy_pt"),
                        (spec.blur_pt.is_some(), "blur_pt"),
                        (spec.color.is_some(), "color"),
                        (spec.opacity.is_some(), "opacity"),
                    ],
                )?;
                EffectKind::blur(spec.radius_pt.unwrap_or(DEFAULT_EFFECT_SOFTNESS_PT))
            }
        };
        let effect = Effect::new(kind).with_enabled(spec.enabled.unwrap_or(true));
        effect.validate().map_err(|e| refused("", e))?;
        // More than `carto_core::art::MAX_EFFECTS` is refused at `/effects` on commit.
        let mut list = self.appearance_of(id).effects().to_vec();
        let index = spec.index.map_or(list.len(), |i| i.min(list.len()));
        list.insert(index, effect.clone());
        self.commit_effects(id, list, Some(index))?;
        Ok(effect)
    }

    /// Edit effect `effect_id` of artwork `art_id` as one undo step;
    /// `false`, and no step, when the patch changes nothing. Refused for a
    /// locked node.
    pub fn art_effect_set(
        &mut self,
        art_id: &str,
        effect_id: &str,
        patch: EffectPatch,
    ) -> Result<bool, SessionError> {
        let id = self.existing_art(art_id)?;
        self.check_art_unlocked(id)?;
        let before = self.appearance_of(id);
        let index = effect_index(before.effects(), effect_id)?;
        let effect = before.effects()[index].clone();
        let kind = match effect.kind().clone() {
            EffectKind::DropShadow {
                dx_pt,
                dy_pt,
                blur_pt,
                color,
                opacity,
            } => {
                no_fields_of("drop shadow", &[(patch.radius_pt.is_some(), "radius_pt")])?;
                EffectKind::drop_shadow(
                    patch.dx_pt.unwrap_or(dx_pt),
                    patch.dy_pt.unwrap_or(dy_pt),
                    patch.blur_pt.unwrap_or(blur_pt),
                    patch.color.clone().unwrap_or(color),
                    patch.opacity.unwrap_or(opacity),
                )
            }
            EffectKind::Blur { radius_pt } => {
                no_fields_of(
                    "blur",
                    &[
                        (patch.dx_pt.is_some(), "dx_pt"),
                        (patch.dy_pt.is_some(), "dy_pt"),
                        (patch.blur_pt.is_some(), "blur_pt"),
                        (patch.color.is_some(), "color"),
                        (patch.opacity.is_some(), "opacity"),
                    ],
                )?;
                EffectKind::blur(patch.radius_pt.unwrap_or(radius_pt))
            }
        };
        let enabled = patch.enabled.unwrap_or(effect.enabled());
        let edited = effect.with_kind(kind).with_enabled(enabled);
        edited.validate().map_err(|e| refused("", e))?;
        let mut list = before.effects().to_vec();
        list[index] = edited;
        self.commit_effects(id, list, Some(index))
    }

    /// Remove effect `effect_id` from artwork `art_id` as one undo step.
    /// Refused for a locked node.
    pub fn art_effect_remove(
        &mut self,
        art_id: &str,
        effect_id: &str,
    ) -> Result<bool, SessionError> {
        let id = self.existing_art(art_id)?;
        self.check_art_unlocked(id)?;
        let before = self.appearance_of(id);
        let index = effect_index(before.effects(), effect_id)?;
        let mut list = before.effects().to_vec();
        list.remove(index);
        self.commit_effects(id, list, None)
    }

    /// Give artwork `id` the effects `list` (the one at `edited` reported
    /// at its own fields) as one undo step; `false`, and no step, when
    /// they are what it has.
    fn commit_effects(
        &mut self,
        id: ArtId,
        list: Vec<Effect>,
        edited: Option<usize>,
    ) -> Result<bool, SessionError> {
        let before = self.appearance_of(id);
        let after = before.clone().with_effects(list);
        after.validate().map_err(|e| effect_refusal(e, edited))?;
        self.commit_appearance(id, before, after, None)
    }
}

#[cfg(test)]
mod tests;
