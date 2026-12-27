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
fn catalog(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    Ok(Reply::value(
        result_json(&s.thematic_catalog(&a.layer_id("layer_id")?)?)?,
        "Discover fields and thematic starters",
    ))
}
fn preset(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    Ok(Reply::value(
        result_json(&s.thematic_preset(&a.layer_id("layer_id")?)?)?,
        "Reusable thematic preset",
    ))
}
fn rebind(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    Ok(Reply::value(
        result_json(&s.thematic_rebind(
            &a.layer_id("layer_id")?,
            a.get("spec")?,
            a.get("request")?,
        )?)?,
        "Rebound thematic specification",
    ))
}
pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("style.thematic.list", catalog),
    ("style.thematic.get_preset", preset),
    ("style.thematic.query_binding", rebind),
    ("style.thematic.get", get),
    ("style.thematic.query_sizes", sizes),
    ("style.thematic.preview", preview),
    ("style.thematic.apply", apply),
    ("style.thematic.remove_binding", detach),
];
