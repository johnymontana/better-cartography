//! `color.swatch.*` (#854): each handler adapts its arguments to one
//! `Session` swatch method.

use carto_core::color::ColorValue;

use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{Session, SessionError, SwatchPatch, SwatchSpec};

fn list(s: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    let swatches = s.swatch_list();
    let summary = format!("{} swatch(es)", swatches.len());
    Ok(Reply::value(result_json(&swatches)?, summary))
}

fn add(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let spec = SwatchSpec {
        name: a.str("name")?,
        value: a.get::<ColorValue>("value")?,
        global: a.opt_bool("global")?.unwrap_or(true),
    };
    let swatch = s.swatch_add(spec)?;
    let summary = format!("Added swatch “{}”", swatch.name);
    Ok(Reply::value(result_json(&swatch)?, summary))
}

fn set(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("swatch_id")?;
    let patch = SwatchPatch {
        name: a.opt_str("name")?,
        value: a.opt::<ColorValue>("value")?,
        global: a.opt_bool("global")?,
    };
    Ok(Reply::value(s.swatch_set(&id, patch)?, "Swatch edited"))
}

fn remove(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("swatch_id")?;
    s.swatch_remove(&id)?;
    Ok(Reply::value(true, "Swatch removed"))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("color.swatch.list", list),
    ("color.swatch.add", add),
    ("color.swatch.set", set),
    ("color.swatch.remove", remove),
];
