//! `page.frame_grid.*` (#872): each handler adapts its arguments to one
//! `Session` method.

use carto_core::art::FrameGrid;

use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{Session, SessionError};

fn list(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let list = s.frame_grids(&id)?;
    let summary = format!("Grids of map frame “{}”", list.name);
    Ok(Reply::value(result_json(&list)?, summary))
}

fn set(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let grids: Vec<FrameGrid> = a.get("grids")?;
    let changed = s.set_frame_grids(&id, grids)?;
    Ok(Reply::value(changed, "Frame grids set"))
}

pub(super) const HANDLERS: &[(&str, Handler)] =
    &[("page.frame_grid.list", list), ("page.frame_grid.set", set)];
