use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{PreflightRequest, Session, SessionError};

fn run(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let report = s.preflight_run(&PreflightRequest {
        profile: a.get("profile")?,
        scope: a.opt("scope")?.unwrap_or_default(),
        effect_dpi: a.opt_f64("effect_dpi")?,
        include_bleed: a.opt_bool("include_bleed")?.unwrap_or(false),
        output_intent: a.opt_str("output_intent")?,
    })?;
    Ok(Reply::value(
        result_json(&report)?,
        format!(
            "{} preflight finding(s) at revision {}",
            report.findings.len(),
            report.revision
        ),
    ))
}
fn required_names(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let result = s.required_names(
        a.get("page_id")?,
        a.get("art_id")?,
        a.u64("expected_revision")?,
        a.get("names")?,
    )?;
    Ok(Reply::value(
        result,
        format!("Checked frame names at revision {}", s.revision()),
    ))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("page.preflight.run", run),
    ("page.required_names.get", required_names),
];
