//! `art.hit.query`, `art.transform.apply`, `art.align.apply` and
//! `art.order.set` (#846): each handler adapts its arguments to one
//! `Session` method.

use carto_core::command::ArtOrder;

use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{
    AlignEdge, AlignRequest, AlignTo, Session, SessionError, TransformOp, TransformRequest,
};

fn snap(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let result = s.snap(&a.str("page_id")?, a.get("request")?)?;
    Ok(Reply::value(
        result_json(&result)?,
        "Inspected snap targets",
    ))
}

fn edit_guide(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let changed = s.edit_page_guide(
        &a.str("page_id")?,
        a.opt::<u64>("expected_revision")?
            .unwrap_or_else(|| s.revision()),
        a.get("edit")?,
    )?;
    Ok(Reply::value(
        changed,
        if changed {
            "Edited page guide"
        } else {
            "Guide unchanged"
        },
    ))
}

fn hit(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let page = a.str("page_id")?;
    let point = a.get::<[f64; 2]>("point_pt")?;
    let tolerance = a.f64("tolerance_pt")?;
    let within = a.opt_str("within")?;
    let include_locked = a.opt_bool("include_locked")?.unwrap_or(false);
    let hits = s.art_hit_scoped(&page, point, tolerance, within.as_deref(), include_locked)?;
    let summary = format!("{} artwork item(s) at the point", hits.hits.len());
    Ok(Reply::value(result_json(&hits)?, summary))
}

fn transform(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let request = TransformRequest {
        art_ids: a.get("art_ids")?,
        op: a.get::<TransformOp>("op")?,
        origin_pt: a.opt::<[f64; 2]>("origin_pt")?,
    };
    let records = s.art_transform(request)?;
    let summary = format!("Transformed {} artwork item(s)", records.len());
    Ok(Reply::value(result_json(&records)?, summary))
}

fn align(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let request = AlignRequest {
        art_ids: a.get("art_ids")?,
        edge: a.get::<AlignEdge>("edge")?,
        to: a.opt::<AlignTo>("to")?.unwrap_or_default(),
        distribute: a.opt_bool("distribute")?.unwrap_or(false),
    };
    let verb = if request.distribute {
        "Distributed"
    } else {
        "Aligned"
    };
    let records = s.art_align(request)?;
    let summary = format!("{verb} {} artwork item(s)", records.len());
    Ok(Reply::value(result_json(&records)?, summary))
}

fn order(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let ids: Vec<String> = a.get("art_ids")?;
    let order = a.get::<ArtOrder>("order")?;
    let records = s.art_order(&ids, order)?;
    Ok(Reply::value(result_json(&records)?, order.label()))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("art.align.apply", align),
    ("art.snap.query", snap),
    ("page.guide.set", edit_guide),
    ("art.hit.query", hit),
    ("art.order.set", order),
    ("art.transform.apply", transform),
];
