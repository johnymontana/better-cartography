//! `art.boolean.apply`, `art.compound.group` and `art.compound.ungroup`
//! (#873): each handler adapts its arguments to one `Session` method.

use carto_core::art::FillRule;
use carto_core::art::boolean::BooleanOp;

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

fn apply(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let op: BooleanOp = parsed(a, "op")?;
    let ids: Vec<String> = a.get("art_ids")?;
    let record = s.art_boolean(op, &ids)?;
    let summary = format!(
        "{} {} artwork item(s) into “{}”",
        op.verb(),
        ids.len(),
        record.node.name
    );
    Ok(Reply::value(result_json(&record)?, summary))
}

fn group(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let ids: Vec<String> = a.get("art_ids")?;
    let rule: FillRule = parsed(a, "fill_rule")?;
    let record = s.art_compound_make(&ids, rule)?;
    let summary = format!(
        "Made compound path “{}” of {} artwork item(s), {}",
        record.node.name,
        ids.len(),
        rule.name()
    );
    Ok(Reply::value(result_json(&record)?, summary))
}

fn ungroup(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let records = s.art_compound_release(&id)?;
    let summary = format!("Released a compound path into {} path(s)", records.len());
    Ok(Reply::value(result_json(&records)?, summary))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("art.boolean.apply", apply),
    ("art.compound.group", group),
    ("art.compound.ungroup", ungroup),
];
