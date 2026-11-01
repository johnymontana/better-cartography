//! `art.svg.*` (#907): each handler adapts its arguments to one `Session`
//! SVG import method.

use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{Session, SessionError, SvgImportSpec};

fn preview(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let path = a.str("path")?;
    let report = s.svg_import_preview(&path)?;
    let summary = format!(
        "“{}”: {} item(s) to import, {} left out or simplified",
        report.file_name,
        report.supported.len(),
        report.unsupported.len()
    );
    Ok(Reply::value(result_json(&report)?, summary))
}

fn import(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let page = a.str("page_id")?;
    let spec = SvgImportSpec {
        path: a.str("path")?,
        at_pt: a.opt::<[f64; 2]>("at_pt")?,
        name: a.opt_str("name")?,
        index: a.opt::<usize>("index")?,
    };
    let result = s.import_svg(&page, spec)?;
    let summary = format!(
        "Imported “{}”: {} item(s), {} left out or simplified",
        result.report.file_name,
        result.report.supported.len(),
        result.report.unsupported.len()
    );
    Ok(Reply::value(result_json(&result)?, summary))
}

pub(super) const HANDLERS: &[(&str, Handler)] =
    &[("art.svg.preview", preview), ("art.svg.import", import)];
