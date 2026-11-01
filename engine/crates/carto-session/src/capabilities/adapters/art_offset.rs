//! `art.offset.preview|apply`, `art.outline_stroke.preview|apply` and
//! `art.path_preview.cancel` (#889): each handler adapts its arguments to
//! one `Session` method.

use carto_core::art::offset::{DEFAULT_MITER_LIMIT, OffsetOptions, parse_join};
use carto_core::display_list::LineJoin;

use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{Session, SessionError};

/// `distance_pt`, `join` (miter when absent) and `miter_limit` (4 when
/// absent).
fn options(a: &mut Arguments) -> Result<OffsetOptions, SessionError> {
    let distance_pt = a.f64("distance_pt")?;
    let join = match a.opt_str("join")? {
        Some(name) => parse_join(&name).map_err(|message| a.refuse("join", "format", message))?,
        None => LineJoin::Miter,
    };
    let miter_limit = a.opt_f64("miter_limit")?.unwrap_or(DEFAULT_MITER_LIMIT);
    Ok(OffsetOptions {
        distance_pt,
        join,
        miter_limit,
    })
}

fn offset_preview(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let options = options(a)?;
    let preview = s.art_offset_preview(&id, options)?;
    let summary = format!(
        "Previewed an offset of {} pt (preview {})",
        options.distance_pt, preview.preview_id
    );
    Ok(Reply::value(result_json(&preview)?, summary))
}

fn offset_apply(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let options = options(a)?;
    let preview_id = a.opt_str("preview_id")?;
    let records = s.art_offset_apply(&id, options, preview_id.as_deref())?;
    let summary = format!(
        "Offset “{}” by {} pt",
        records.first().map_or("", |r| r.node.name.as_str()),
        options.distance_pt
    );
    Ok(Reply::value(result_json(&records)?, summary))
}

fn outline_preview(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let slot = a.str("slot_id")?;
    let preview = s.art_outline_stroke_preview(&id, &slot)?;
    let summary = format!(
        "Previewed outlining a stroke into {} node(s) (preview {})",
        preview.nodes.len(),
        preview.preview_id
    );
    Ok(Reply::value(result_json(&preview)?, summary))
}

fn outline_apply(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let slot = a.str("slot_id")?;
    let preview_id = a.opt_str("preview_id")?;
    let records = s.art_outline_stroke_apply(&id, &slot, preview_id.as_deref())?;
    let summary = format!(
        "Outlined a stroke into “{}”",
        records.last().map_or("", |r| r.node.name.as_str())
    );
    Ok(Reply::value(result_json(&records)?, summary))
}

fn cancel(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let preview_id = a.str("preview_id")?;
    let dropped = s.art_path_preview_cancel(&preview_id);
    let summary = if dropped {
        "Cancelled the preview"
    } else {
        "No such preview"
    };
    Ok(Reply::value(dropped, summary))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("art.offset.preview", offset_preview),
    ("art.offset.apply", offset_apply),
    ("art.outline_stroke.preview", outline_preview),
    ("art.outline_stroke.apply", outline_apply),
    ("art.path_preview.cancel", cancel),
];
