//! `art.path_node.{move,set_mode,add,remove}` and
//! `art.subpath.{close,open,apply}` (#861): each handler adapts its
//! arguments to one `Session` node-editing method.

use carto_core::art::NodeMode;
use carto_core::art::path_edit::NodePart;

use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{Session, SessionError, ValidationProblem};

/// `name`'s string parsed as `T`, refused at `/<name>` (`format`).
fn parsed<T: std::str::FromStr<Err = String>>(
    a: &mut Arguments,
    name: &str,
) -> Result<T, SessionError> {
    a.str(name)?.parse().map_err(|message| {
        SessionError::Validation(vec![ValidationProblem {
            path: format!("/{name}"),
            code: "format".into(),
            message,
        }])
    })
}

fn changed(done: bool, what: &str, node: u32) -> String {
    if done {
        format!("{what} node {node}")
    } else {
        format!("Node {node} unchanged")
    }
}

fn move_node(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let node: u32 = a.get("node_id")?;
    let part = match a.opt_str("part")? {
        Some(part) => part.parse::<NodePart>().map_err(|message| {
            SessionError::Validation(vec![ValidationProblem {
                path: "/part".into(),
                code: "format".into(),
                message,
            }])
        })?,
        None => NodePart::Anchor,
    };
    let x = a.opt_f64("x_pt")?;
    let y = a.opt_f64("y_pt")?;
    let done = s.path_node_move(&id, node, part, x, y)?;
    let what = match part {
        NodePart::Anchor => "Moved the anchor of",
        NodePart::In => "Moved the in handle of",
        NodePart::Out => "Moved the out handle of",
    };
    Ok(Reply::value(done, changed(done, what, node)))
}

fn set_mode(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let node: u32 = a.get("node_id")?;
    let mode: NodeMode = parsed(a, "mode")?;
    let done = s.path_node_set_mode(&id, node, mode)?;
    let what = format!("Made {} a", mode.name());
    Ok(Reply::value(done, changed(done, &what, node)))
}

fn add(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let node: u32 = a.get("node_id")?;
    let t = a.f64("t")?;
    let new = s.path_node_insert(&id, node, t)?;
    Ok(Reply::value(
        new,
        format!("Inserted node {new} after node {node}"),
    ))
}

fn remove(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let node: u32 = a.get("node_id")?;
    let done = s.path_node_delete(&id, node)?;
    Ok(Reply::value(done, format!("Deleted node {node}")))
}

fn close(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let node: u32 = a.get("node_id")?;
    let done = s.path_close(&id, node)?;
    let summary = if done {
        format!("Closed the subpath of node {node}")
    } else {
        format!("The subpath of node {node} was closed")
    };
    Ok(Reply::value(done, summary))
}

fn open(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let node: u32 = a.get("node_id")?;
    let done = s.path_open(&id, node)?;
    let summary = if done {
        format!("Opened the subpath of node {node}")
    } else {
        format!("The subpath of node {node} was open")
    };
    Ok(Reply::value(done, summary))
}

fn apply(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let op = a.str("op")?;
    let id = a.str("art_id")?;
    let node: Option<u32> = a.opt("node_id")?;
    let other: Option<u32> = a.opt("other_node_id")?;
    let needed = |a: &mut Arguments, name: &str, value: Option<u32>| {
        value.ok_or_else(|| a.refuse(name, "missing_required", format!("{op} needs {name}")))
    };
    if op != "join" && other.is_some() {
        return Err(a.refuse(
            "other_node_id",
            "range",
            format!("only join takes other_node_id, not {op}"),
        ));
    }
    let summary = match op.as_str() {
        "split" => {
            let node = needed(a, "node_id", node)?;
            let copy = s.path_split(&id, node)?;
            format!("Split the path at node {node}; its copy is node {copy}")
        }
        "join" => {
            let node = needed(a, "node_id", node)?;
            let other = needed(a, "other_node_id", other)?;
            s.path_join(&id, node, other)?;
            format!("Joined nodes {node} and {other}")
        }
        "reverse" => {
            s.path_reverse(&id, node)?;
            match node {
                Some(node) => format!("Reversed the subpath of node {node}"),
                None => "Reversed every subpath".into(),
            }
        }
        other => {
            return Err(a.refuse(
                "op",
                "format",
                format!("unknown op {other:?}; one of split, join, reverse"),
            ));
        }
    };
    let path = s.path_get(&id)?;
    Ok(Reply::value(result_json(&path)?, summary))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("art.path_node.move", move_node),
    ("art.path_node.set_mode", set_mode),
    ("art.path_node.add", add),
    ("art.path_node.remove", remove),
    ("art.subpath.close", close),
    ("art.subpath.open", open),
    ("art.subpath.apply", apply),
];
