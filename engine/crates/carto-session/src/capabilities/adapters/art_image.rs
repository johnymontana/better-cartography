//! `art.image.*` (#874): each handler adapts its arguments to one `Session`
//! placed-image method.

use carto_core::color::PaintRef;

use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{ImagePatch, ImageSpec, Session, SessionError};

fn place(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let page = a.str("page_id")?;
    let spec = ImageSpec {
        path: a.str("path")?,
        at_pt: a.opt::<[f64; 2]>("at_pt")?,
        width_pt: a.opt_f64("width_pt")?,
        height_pt: a.opt_f64("height_pt")?,
        crop_px: a.opt::<[f64; 4]>("crop_px")?,
        name: a.opt_str("name")?,
        fill: a.opt::<PaintRef>("fill")?,
        stroke: a.opt::<PaintRef>("stroke")?,
        stroke_width_pt: a.opt_f64("stroke_width_pt")?,
        index: a.opt::<usize>("index")?,
    };
    let record = s.add_image(&page, spec)?;
    let summary = format!("Placed image “{}”", record.node.name);
    Ok(Reply::value(result_json(&record)?, summary))
}

fn get(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let image = s.image_get(&id)?;
    let summary = format!("Image “{}”", image.record.node.name);
    Ok(Reply::value(result_json(&image)?, summary))
}

fn crop(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let patch = ImagePatch {
        crop_px: a.get::<[f64; 4]>("crop_px")?,
        keep_scale: a.opt_bool("keep_scale")?.unwrap_or(true),
    };
    Ok(Reply::value(s.set_image_crop(&id, patch)?, "Image cropped"))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("art.image.add", place),
    ("art.image.get", get),
    ("art.image.set", crop),
];
