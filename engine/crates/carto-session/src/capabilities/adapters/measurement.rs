use crate::{
    Session, SessionError,
    capabilities::registry::{Arguments, Handler, Reply, result_json},
};

fn get(s: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    Ok(Reply::value(
        result_json(&s.measurement_policy())?,
        "Measurement policy",
    ))
}
fn set(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    Ok(Reply::value(
        s.set_measurement_policy(a.get("expected_revision")?, a.get("policy")?)?,
        "Set measurement policy",
    ))
}
fn measure(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    Ok(Reply::value(
        result_json(&s.inspect_measurement(a.get("request")?)?)?,
        "Horizontal ground measurement",
    ))
}
fn processing(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    Ok(Reply::value(
        result_json(&s.inspect_processing_crs(
            &a.str("source_crs")?,
            a.get("extent")?,
            a.opt_str("target_crs")?.as_deref(),
        )?)?,
        "Inspected processing CRS",
    ))
}
pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("projection.measurement_policy.get", get),
    ("projection.measurement_policy.set", set),
    ("projection.measurement.get", measure),
    ("projection.processing_crs.check", processing),
];
