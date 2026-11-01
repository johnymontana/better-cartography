//! `art.effect.*` (#885): each handler adapts its arguments to one
//! `Session` effect method.

use carto_core::color::ColorValue;

use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{EffectKindName, EffectPatch, EffectSpec, Session, SessionError};

fn get(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let record = s.art_effect_get(&id)?;
    let summary = format!("“{}” has {} effect(s)", record.name, record.effects.len());
    Ok(Reply::value(result_json(&record)?, summary))
}

fn add(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let spec = EffectSpec {
        kind: a.get::<EffectKindName>("kind")?,
        dx_pt: a.opt_f64("dx_pt")?,
        dy_pt: a.opt_f64("dy_pt")?,
        blur_pt: a.opt_f64("blur_pt")?,
        color: a.opt::<ColorValue>("color")?,
        opacity: a.opt_f64("opacity")?,
        radius_pt: a.opt_f64("radius_pt")?,
        enabled: a.opt_bool("enabled")?,
        index: a.opt::<usize>("index")?,
    };
    let effect = s.art_effect_add(&id, spec)?;
    let summary = format!("Added a {}", effect.kind().name().replace('_', " "));
    Ok(Reply::value(result_json(&effect)?, summary))
}

fn set(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let effect = a.str("effect_id")?;
    let patch = EffectPatch {
        dx_pt: a.opt_f64("dx_pt")?,
        dy_pt: a.opt_f64("dy_pt")?,
        blur_pt: a.opt_f64("blur_pt")?,
        color: a.opt::<ColorValue>("color")?,
        opacity: a.opt_f64("opacity")?,
        radius_pt: a.opt_f64("radius_pt")?,
        enabled: a.opt_bool("enabled")?,
    };
    Ok(Reply::value(
        s.art_effect_set(&id, &effect, patch)?,
        "Effect edited",
    ))
}

fn remove(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let effect = a.str("effect_id")?;
    Ok(Reply::value(
        s.art_effect_remove(&id, &effect)?,
        "Effect removed",
    ))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("art.effect.get", get),
    ("art.effect.add", add),
    ("art.effect.set", set),
    ("art.effect.remove", remove),
];
