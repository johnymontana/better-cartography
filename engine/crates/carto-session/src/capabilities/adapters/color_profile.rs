//! `color.profile.*` (#860): each handler adapts its arguments to one
//! `Session` colour profile method.

use carto_core::color_profile::RenderingIntent;

use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{ProfileReport, ProfileRequest, Session, SessionError};

fn request(a: &mut Arguments) -> Result<ProfileRequest, SessionError> {
    Ok(ProfileRequest {
        to: a.str("to")?,
        intent: a.opt::<RenderingIntent>("intent")?,
    })
}

fn summary(report: &ProfileReport) -> String {
    let verb = match (report.operation, report.applied) {
        (crate::ProfileOperation::Assign, true) => "Assigned the profile",
        (crate::ProfileOperation::Convert, true) => "Converted",
        (crate::ProfileOperation::Assign, false) => "Assigning would read anew",
        (crate::ProfileOperation::Convert, false) => "Converting would rewrite",
    };
    format!(
        "{verb}: {} value(s), {} skipped",
        report.values.len(),
        report.skipped.len()
    )
}

fn get(s: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    let info = s.color_profile_inspect();
    let summary = match &info.working_cmyk {
        Some(cmyk) => match &cmyk.message {
            None => format!("Working CMYK profile {}", cmyk.profile),
            Some(why) => format!("Working CMYK profile unusable: {why}"),
        },
        None => "No working CMYK profile".to_string(),
    };
    Ok(Reply::value(result_json(&info)?, summary))
}

fn preview(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let operation = a.str("operation")?;
    let request = request(a)?;
    let report = if operation == "convert" {
        s.color_profile_convert(request, true)?
    } else {
        s.color_profile_assign(request, true)?
    };
    let summary = summary(&report);
    Ok(Reply::value(result_json(&report)?, summary))
}

fn assign(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let report = s.color_profile_assign(request(a)?, false)?;
    let summary = summary(&report);
    Ok(Reply::value(result_json(&report)?, summary))
}

fn convert(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let report = s.color_profile_convert(request(a)?, false)?;
    let summary = summary(&report);
    Ok(Reply::value(result_json(&report)?, summary))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("color.profile.get", get),
    ("color.profile.preview", preview),
    ("color.profile.set_assign", assign),
    ("color.profile.set_convert", convert),
];
