//! `art.frame.*` (#844, #850): each handler adapts its arguments to one `Session`
//! map-frame method.

use carto_core::color::PaintRef;

use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{FramePatch, FrameSpec, Session, SessionError};

fn add(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let page = a.str("page_id")?;
    let spec = FrameSpec {
        at_pt: a.opt::<[f64; 2]>("at_pt")?,
        size_pt: a.opt::<[f64; 2]>("size_pt")?,
        center: a.opt::<[f64; 2]>("center")?,
        scale_denominator: a.opt_f64("scale_denominator")?,
        rotation_deg: a.opt_f64("rotation_deg")?,
        clip: a.opt_bool("clip")?,
        name: a.opt_str("name")?,
        fill: a.opt::<PaintRef>("fill")?,
        stroke: a.opt::<PaintRef>("stroke")?,
        stroke_width_pt: a.opt_f64("stroke_width_pt")?,
        index: a.opt::<usize>("index")?,
    };
    let record = s.add_frame(&page, spec)?;
    let summary = format!("Added map frame “{}”", record.node.name);
    Ok(Reply::value(result_json(&record)?, summary))
}

fn get(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let frame = s.frame_get(&id)?;
    let summary = format!("Map frame “{}”", frame.record.node.name);
    Ok(Reply::value(result_json(&frame)?, summary))
}

fn set(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let patch = FramePatch {
        center: a.opt::<[f64; 2]>("center")?,
        scale_denominator: a.opt_f64("scale_denominator")?,
        rotation_deg: a.opt_f64("rotation_deg")?,
        clip: a.opt_bool("clip")?,
        // Absent: unchanged; null: the project CRS, or a fixed scale again.
        crs: a.opt::<Option<String>>("crs")?,
        fit_extent: a.opt::<Option<[f64; 4]>>("fit_extent")?,
    };
    Ok(Reply::value(s.set_frame(&id, patch)?, "Map frame edited"))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("art.frame.add", add),
    ("art.frame.get", get),
    ("art.frame.set", set),
];
