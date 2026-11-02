//! `page.legend.*` (#856): each handler adapts its arguments to one
//! `Session` legend method.

use carto_core::art::{FontSpec, LegendPolicy, TextAlign};
use carto_core::color::PaintRef;
use carto_core::command::FontPatch;

use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{LegendPatch, LegendSpec, Session, SessionError};

fn add(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let page = a.str("page_id")?;
    let spec = LegendSpec {
        frame: a.str("frame")?,
        at_pt: a.get::<[f64; 2]>("at_pt")?,
        entries_policy: a.opt::<LegendPolicy>("entries_policy")?,
        columns: a.opt::<u8>("columns")?,
        max_height_pt: a.opt_f64("max_height_pt")?,
        heading: a.opt_str("heading")?,
        font: a.opt::<FontSpec>("font")?,
        align: a.opt::<TextAlign>("align")?,
        tracking_pt: a.opt_f64("tracking_pt")?,
        name: a.opt_str("name")?,
        fill: a.opt::<PaintRef>("fill")?,
        index: a.opt::<usize>("index")?,
    };
    let record = s.add_legend(&page, spec)?;
    let summary = format!("Added legend “{}”", record.record.node.name);
    Ok(Reply::value(result_json(&record)?, summary))
}

fn get(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let legend = s.legend_get(&id)?;
    let summary = format!("Legend “{}”", legend.record.node.name);
    Ok(Reply::value(result_json(&legend)?, summary))
}

fn set(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let patch = LegendPatch {
        frame: a.opt_str("frame")?,
        entries_policy: a.opt::<LegendPolicy>("entries_policy")?,
        columns: a.opt::<u8>("columns")?,
        // Absent: unchanged; null: no limit, no heading.
        max_height_pt: a.opt::<Option<f64>>("max_height_pt")?,
        heading: a.opt::<Option<String>>("heading")?,
        font: a.opt::<FontPatch>("font")?,
        align: a.opt::<TextAlign>("align")?,
        tracking_pt: a.opt_f64("tracking_pt")?,
    };
    Ok(Reply::value(s.set_legend(&id, patch)?, "Legend edited"))
}

fn overrides(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    Ok(Reply::value(
        result_json(&s.legend_overrides(&id)?)?,
        "Legend entries and orphaned edits",
    ))
}

fn edit_override(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let revision = a.get::<u64>("expected_revision")?;
    let action = a.get::<crate::LegendOverrideAction>("action")?;
    Ok(Reply::value(
        s.edit_legend_override(&id, revision, action)?,
        "Legend entry edit",
    ))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("page.legend.add", add),
    ("page.legend.get", get),
    ("page.legend.set", set),
    ("page.legend_override.list", overrides),
    ("page.legend_override.apply", edit_override),
];
