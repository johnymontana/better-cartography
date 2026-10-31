//! `art.clip.add` and `art.clip.remove` (#879): each handler adapts its
//! arguments to one `Session` method.

use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{Session, SessionError};

fn add(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let by = a.opt_str("by")?;
    let record = s.art_clip_make(&id, by.as_deref())?;
    let summary = format!("Clipped “{}”", record.node.name);
    Ok(Reply::value(result_json(&record)?, summary))
}

fn remove(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let record = s.art_clip_release(&id)?;
    let summary = format!("Released the clip of “{}”", record.node.name);
    Ok(Reply::value(result_json(&record)?, summary))
}

pub(super) const HANDLERS: &[(&str, Handler)] =
    &[("art.clip.add", add), ("art.clip.remove", remove)];
