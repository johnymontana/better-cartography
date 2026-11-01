//! `page.attribution.*` (#884): each handler adapts its arguments to one
//! `Session` attribution-block method.

use carto_core::art::{AttributionScope, FontSpec, TextAlign};
use carto_core::color::PaintRef;
use carto_core::command::FontPatch;

use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{AttributionPatch, AttributionSpec, Session, SessionError};

fn add(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let page = a.str("page_id")?;
    let spec = AttributionSpec {
        at_pt: a.get("at_pt")?,
        font: a.get::<FontSpec>("font")?,
        scope: a.opt::<AttributionScope>("scope")?,
        align: a.opt::<TextAlign>("align")?,
        tracking_pt: a.opt_f64("tracking_pt")?,
        separator: a.opt_str("separator")?,
        prefix: a.opt_str("prefix")?,
        suffix: a.opt_str("suffix")?,
        name: a.opt_str("name")?,
        fill: a.opt::<PaintRef>("fill")?,
        index: a.opt::<usize>("index")?,
    };
    let record = s.add_attribution(&page, spec)?;
    let summary = format!("Added attribution block “{}”", record.node.name);
    Ok(Reply::value(result_json(&record)?, summary))
}

fn get(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let block = s.attribution_get(&id)?;
    let summary = format!(
        "Attribution block “{}”: {} credit(s){}, {} diagnostic(s)",
        block.record.node.name,
        block.current.len(),
        if block.stale { ", stale" } else { "" },
        block.diagnostics.len()
    );
    Ok(Reply::value(result_json(&block)?, summary))
}

fn set(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let patch = AttributionPatch {
        scope: a.opt::<AttributionScope>("scope")?,
        font: a.opt::<FontPatch>("font")?,
        align: a.opt::<TextAlign>("align")?,
        tracking_pt: a.opt_f64("tracking_pt")?,
        separator: a.opt_str("separator")?,
        prefix: a.opt_str("prefix")?,
        suffix: a.opt_str("suffix")?,
    };
    Ok(Reply::value(
        s.set_attribution(&id, patch)?,
        "Attribution block edited",
    ))
}

fn apply(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let regeneration = s.regenerate_attribution(&id)?;
    let summary = if regeneration.changed {
        format!(
            "Credits regenerated: {} → {} line(s)",
            regeneration.before.len(),
            regeneration.after.len()
        )
    } else {
        "Credits already current".to_string()
    };
    Ok(Reply::value(result_json(&regeneration)?, summary))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("page.attribution.add", add),
    ("page.attribution.get", get),
    ("page.attribution.set", set),
    ("page.attribution.apply", apply),
];
