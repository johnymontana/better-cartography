//! `art.path.*` (#842): each handler adapts its arguments to one `Session`
//! path method.

use carto_core::art::{FillRule, Subpath};
use carto_core::color::PaintRef;

use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{PathNodes, PathSpec, Session, SessionError};

fn add(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let page = a.str("page_id")?;
    let spec = PathSpec {
        subpaths: a.opt::<Vec<Subpath>>("subpaths")?,
        svg_d: a.opt_str("svg_d")?,
        at_pt: a.opt::<[f64; 2]>("at_pt")?,
        fill_rule: a.opt::<FillRule>("fill_rule")?,
        name: a.opt_str("name")?,
        fill: a.opt::<PaintRef>("fill")?,
        stroke: a.opt::<PaintRef>("stroke")?,
        stroke_width_pt: a.opt_f64("stroke_width_pt")?,
        index: a.opt::<usize>("index")?,
    };
    let record = s.add_path(&page, spec)?;
    let summary = format!("Added path “{}”", record.node.name);
    Ok(Reply::value(result_json(&record)?, summary))
}

fn get(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let path = s.path_get(&id)?;
    let summary = format!(
        "Path “{}”: {} node(s)",
        path.record.node.name, path.node_count
    );
    Ok(Reply::value(result_json(&path)?, summary))
}

fn set_nodes(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let nodes = PathNodes {
        subpaths: a.opt::<Vec<Subpath>>("subpaths")?,
        svg_d: a.opt_str("svg_d")?,
        fill_rule: a.opt::<FillRule>("fill_rule")?,
    };
    Ok(Reply::value(
        s.set_path_nodes(&id, nodes)?,
        "Path nodes replaced",
    ))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("art.path.add", add),
    ("art.path.get", get),
    ("art.path.set_nodes", set_nodes),
];
