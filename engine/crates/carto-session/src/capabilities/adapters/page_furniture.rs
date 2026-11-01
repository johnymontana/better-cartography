//! `page.scale_bar.*` (#853) and `page.north_arrow.*` (#865): each handler
//! adapts its arguments to one `Session` scale-bar or north-arrow method.

use carto_core::art::{FontSpec, NorthArrowStyle, NorthMode, ScaleBarStyle, ScaleUnits};
use carto_core::color::PaintRef;
use carto_core::command::FontPatch;

use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{
    NorthArrowPatch, NorthArrowSpec, NorthReferenceSpec, ScaleBarPatch, ScaleBarSpec, Session,
    SessionError,
};

fn add(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let page = a.str("page_id")?;
    let spec = ScaleBarSpec {
        frame: a.str("frame")?,
        at_pt: a.get::<[f64; 2]>("at_pt")?,
        length_hint_pt: a.opt_f64("length_hint_pt")?,
        units: a.opt::<ScaleUnits>("units")?,
        segments: a.opt::<u8>("segments")?,
        style: a.opt::<ScaleBarStyle>("style")?,
        font: a.opt::<FontSpec>("font")?,
        show_note: a.opt_bool("show_note")?,
        name: a.opt_str("name")?,
        fill: a.opt::<PaintRef>("fill")?,
        index: a.opt::<usize>("index")?,
    };
    let record = s.add_scale_bar(&page, spec)?;
    let summary = format!("Added scale bar “{}”", record.record.node.name);
    Ok(Reply::value(result_json(&record)?, summary))
}

fn get(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let bar = s.scale_bar_get(&id)?;
    let summary = format!("Scale bar “{}”", bar.record.node.name);
    Ok(Reply::value(result_json(&bar)?, summary))
}

fn set(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let patch = ScaleBarPatch {
        frame: a.opt_str("frame")?,
        units: a.opt::<ScaleUnits>("units")?,
        segments: a.opt::<u8>("segments")?,
        length_hint_pt: a.opt_f64("length_hint_pt")?,
        style: a.opt::<ScaleBarStyle>("style")?,
        font: a.opt::<FontPatch>("font")?,
        show_note: a.opt_bool("show_note")?,
    };
    Ok(Reply::value(
        s.set_scale_bar(&id, patch)?,
        "Scale bar edited",
    ))
}

fn north_add(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let page = a.str("page_id")?;
    let spec = NorthArrowSpec {
        frame: a.str("frame")?,
        at_pt: a.get::<[f64; 2]>("at_pt")?,
        mode: a.opt::<NorthMode>("mode")?,
        reference: a.opt::<NorthReferenceSpec>("reference")?,
        style: a.opt::<NorthArrowStyle>("style")?,
        size_pt: a.opt_f64("size_pt")?,
        font: a.opt::<FontSpec>("font")?,
        name: a.opt_str("name")?,
        fill: a.opt::<PaintRef>("fill")?,
        index: a.opt::<usize>("index")?,
    };
    let record = s.add_north_arrow(&page, spec)?;
    let summary = format!("Added north arrow “{}”", record.record.node.name);
    Ok(Reply::value(result_json(&record)?, summary))
}

fn north_get(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let arrow = s.north_arrow_get(&id)?;
    let summary = format!("North arrow “{}”", arrow.record.node.name);
    Ok(Reply::value(result_json(&arrow)?, summary))
}

fn north_set(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let patch = NorthArrowPatch {
        frame: a.opt_str("frame")?,
        mode: a.opt::<NorthMode>("mode")?,
        reference: a.opt::<NorthReferenceSpec>("reference")?,
        style: a.opt::<NorthArrowStyle>("style")?,
        size_pt: a.opt_f64("size_pt")?,
        font: a.opt::<FontPatch>("font")?,
    };
    Ok(Reply::value(
        s.set_north_arrow(&id, patch)?,
        "North arrow edited",
    ))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("page.scale_bar.add", add),
    ("page.scale_bar.get", get),
    ("page.scale_bar.set", set),
    ("page.north_arrow.add", north_add),
    ("page.north_arrow.get", north_get),
    ("page.north_arrow.set", north_set),
];
