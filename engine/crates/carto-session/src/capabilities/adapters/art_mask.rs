//! `art.mask.add`, `art.mask.set` and `art.mask.remove` (#882): each
//! handler adapts its arguments to one `Session` method.

use carto_core::art::MaskKind;

use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{Session, SessionError};

fn add(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let by = a.opt_str("by")?;
    let kind = a.opt::<MaskKind>("kind")?.unwrap_or_default();
    let invert = a.opt_bool("invert")?.unwrap_or(false);
    let clip = a.opt_bool("clip")?.unwrap_or(true);
    let record = s.art_mask_make(&id, by.as_deref(), kind, invert, clip)?;
    let summary = format!("Masked “{}”", record.node.name);
    Ok(Reply::value(result_json(&record)?, summary))
}

fn set(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let kind = a.opt::<MaskKind>("kind")?;
    let invert = a.opt_bool("invert")?;
    let clip = a.opt_bool("clip")?;
    let record = s.art_mask_set(&id, kind, invert, clip)?;
    let summary = format!("Changed the mask of “{}”", record.node.name);
    Ok(Reply::value(result_json(&record)?, summary))
}

fn remove(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let record = s.art_mask_release(&id)?;
    let summary = format!("Released the mask of “{}”", record.node.name);
    Ok(Reply::value(result_json(&record)?, summary))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("art.mask.add", add),
    ("art.mask.set", set),
    ("art.mask.remove", remove),
];
