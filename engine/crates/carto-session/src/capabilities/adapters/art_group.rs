//! `art.tree.group`, `art.tree.ungroup` and `art.tree.move` (#855): each
//! handler adapts its arguments to one `Session` method.

use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{Session, SessionError};

fn group(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let ids: Vec<String> = a.get("art_ids")?;
    let name = a.opt_str("name")?;
    let record = s.art_group(&ids, name.as_deref())?;
    let summary = format!(
        "Grouped {} artwork item(s) as “{}”",
        ids.len(),
        record.node.name
    );
    Ok(Reply::value(result_json(&record)?, summary))
}

fn ungroup(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let records = s.art_ungroup(&id)?;
    let summary = format!("Ungrouped {} artwork item(s)", records.len());
    Ok(Reply::value(result_json(&records)?, summary))
}

fn move_(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let parent = a.opt_str("parent_id")?;
    let index = a.opt::<usize>("index")?;
    let record = s.art_reparent(&id, parent.as_deref(), index)?;
    let summary = format!("Moved “{}”", record.node.name);
    Ok(Reply::value(result_json(&record)?, summary))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("art.tree.group", group),
    ("art.tree.move", move_),
    ("art.tree.ungroup", ungroup),
];
