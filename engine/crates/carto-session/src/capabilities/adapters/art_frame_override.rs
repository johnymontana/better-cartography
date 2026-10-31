//! `art.frame_override.*` and `art.frame_locator.add` (#859): each handler
//! adapts its arguments to one `Session` method.

use carto_core::art::FrameLayerOverride;

use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{Session, SessionError};

fn list(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let list = s.frame_overrides(&id)?;
    let summary = format!("Overrides of map frame “{}”", list.name);
    Ok(Reply::value(result_json(&list)?, summary))
}

fn set(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let layer = a.layer_id("layer_id")?;
    let patch = FrameLayerOverride {
        visible: a.opt_bool("visible")?,
        labels: a.opt_bool("labels")?,
    };
    let next = match a.opt_bool("clear")? {
        Some(true) if !patch.is_empty() => {
            return Err(a.refuse(
                "clear",
                "range",
                "clear removes the override; it is not given with visible or labels".into(),
            ));
        }
        Some(true) => None,
        _ => Some(patch),
    };
    let changed = s.set_frame_override(&id, &layer, next)?;
    Ok(Reply::value(changed, "Frame override set"))
}

fn add_locator(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let page = a.str("page_id")?;
    let main = a.opt_str("main_art_id")?;
    let record = s.add_locator_frame(&page, main.as_deref())?;
    let summary = format!("Added locator frame “{}”", record.node.name);
    Ok(Reply::value(result_json(&record)?, summary))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("art.frame_override.list", list),
    ("art.frame_override.set", set),
    ("art.frame_locator.add", add_locator),
];
