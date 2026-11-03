//! `art.text.*` (#845) and `art.text_layout.get` (#851): each handler
//! adapts its arguments to one `Session` text method.

use carto_core::art::{FontSpec, TextAlign, TextFrame};
use carto_core::color::PaintRef;
use carto_core::command::FontPatch;

use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{Session, SessionError, TextPatch, TextSpec};

fn add(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let page = a.str("page_id")?;
    let spec = TextSpec {
        at_pt: a.get("at_pt")?,
        content: a.str("content")?,
        font: a.get::<FontSpec>("font")?,
        align: a.opt::<TextAlign>("align")?,
        tracking_pt: a.opt_f64("tracking_pt")?,
        name: a.opt_str("name")?,
        fill: a.opt::<PaintRef>("fill")?,
        index: a.opt::<usize>("index")?,
        frame: a.opt::<TextFrame>("frame")?,
    };
    let record = s.add_text(&page, spec)?;
    let summary = format!("Added text “{}”", record.node.name);
    Ok(Reply::value(result_json(&record)?, summary))
}

fn get(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let text = match a.opt::<[usize; 2]>("range")? {
        Some(range) => s.text_get_range(&id, Some(range))?,
        None => s.text_get(&id)?,
    };
    let layout = &text.layout;
    let face = match (&layout.resolved_family, layout.substituted) {
        (Some(family), false) => format!("set in {family}"),
        (Some(family), true) => format!(
            "set in {family} instead of {} (not installed)",
            layout.requested_family
        ),
        (None, _) => format!("{} cannot be set", layout.requested_family),
    };
    let summary = format!(
        "Text “{}”: {} line(s), {face}",
        text.record.node.name,
        layout.lines.len()
    );
    Ok(Reply::value(result_json(&text)?, summary))
}

fn set(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let patch = TextPatch {
        content: a.opt_str("content")?,
        font: a.opt::<FontPatch>("font")?,
        align: a.opt::<TextAlign>("align")?,
        tracking_pt: a.opt_f64("tracking_pt")?,
    };
    Ok(Reply::value(s.set_text(&id, patch)?, "Text edited"))
}

fn set_frame(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let frame = a.get::<TextFrame>("frame")?;
    let summary = format!("Text frame set to {}", frame.name());
    Ok(Reply::value(s.set_text_frame(&id, frame)?, summary))
}

fn layout(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let layout = s.text_layout(&id)?;
    let summary = format!(
        "{} of {} line(s) drawn{}",
        layout.visible_line_count,
        layout.line_count,
        if layout.overset { ", overset" } else { "" }
    );
    Ok(Reply::value(result_json(&layout)?, summary))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("art.text.add", add),
    ("art.text.get", get),
    ("art.text.set", set),
    ("art.text.set_frame", set_frame),
    ("art.text_layout.get", layout),
];
