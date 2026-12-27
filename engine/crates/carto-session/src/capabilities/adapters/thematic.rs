use crate::{
    Session, SessionError,
    capabilities::registry::{Arguments, Handler, Reply, result_json},
};

fn sizes(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    Ok(Reply::value(
        result_json(&s.thematic_sizes(&a.layer_id("layer_id")?, a.get("probe")?)?)?,
        "Effective magnitude sizes",
    ))
}
fn get(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    Ok(Reply::value(
        result_json(&s.thematic_inspect(&a.layer_id("layer_id")?)?)?,
        "Fixed thematic classification",
    ))
}
fn preview(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    Ok(Reply::value(
        result_json(&s.thematic_preview(&a.layer_id("layer_id")?, a.get("spec")?)?)?,
        "Classification preview",
    ))
}
fn apply(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    Ok(Reply::value(
        s.thematic_apply(&a.layer_id("layer_id")?, a.get("review")?)?,
        "Applied reviewed classification",
    ))
}
fn detach(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    Ok(Reply::value(
        s.thematic_detach(&a.layer_id("layer_id")?, a.get("expected_revision")?)?,
        "Detached classification, keeping its rules",
    ))
}
pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("style.thematic.get", get),
    ("style.thematic.query_sizes", sizes),
    ("style.thematic.preview", preview),
    ("style.thematic.apply", apply),
    ("style.thematic.remove_binding", detach),
];
