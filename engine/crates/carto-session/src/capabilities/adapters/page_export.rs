//! `export.page.run` (#840): one `Session::export_page` job, run inline as
//! `catalog.offline.run` runs its job.

use std::path::PathBuf;

use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::invoke::Outcome;
use crate::{PageExportFormat, PageExportOptions, Session, SessionError, Started, SvgUnit};

fn run(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    // Every argument is read before any is refused, so none is dropped.
    let page_id = a.str("page_id")?;
    let path = PathBuf::from(a.str("path")?);
    let format = match a.str("format")?.as_str() {
        "png" => PageExportFormat::Png,
        "svg" => PageExportFormat::Svg,
        "pdf" => PageExportFormat::Pdf,
        _ => unreachable!("schema checked"),
    };
    let dpi = a.opt_f64("dpi")?;
    let include_bleed = a.opt_bool("include_bleed")?.unwrap_or(false);
    let unit = a.opt_str("size_attribute_unit")?;
    let request = super::data::job_request(a);
    if !path.is_absolute() || path.file_name().is_none() {
        return Err(a.refuse(
            "path",
            "destination",
            "choose an absolute output file path".into(),
        ));
    }
    if format != PageExportFormat::Svg && unit.is_some() {
        return Err(a.refuse(
            "size_attribute_unit",
            "format",
            "size_attribute_unit applies only to SVG".into(),
        ));
    }
    let options = PageExportOptions {
        format,
        dpi: dpi.unwrap_or(PageExportOptions::default().dpi),
        include_bleed,
        svg_unit: match unit.as_deref().unwrap_or("mm") {
            "mm" => SvgUnit::Mm,
            "pt" => SvgUnit::Pt,
            _ => unreachable!("schema checked"),
        },
    };
    let done = match s.export_page(&page_id, &path, &options, request, &mut |_| true)? {
        Started::New(done) => done,
        Started::Existing(record) => {
            return Ok(Reply::Outcome(super::data::existing(s, &record)));
        }
    };
    let [w, h] = done.size_mm;
    let size = match (done.width_px, done.height_px) {
        (Some(px_w), Some(px_h)) => format!("{px_w} × {px_h} px at {} dpi, ", options.dpi),
        _ => String::new(),
    };
    let mut summary = format!(
        "Exported the page to {} ({size}{w:.1} × {h:.1} mm); map Undo does not restore an overwritten file",
        path.display()
    );
    // What was drawn other than as asked (#845), never silently.
    for warning in &done.warnings {
        summary.push_str(&format!("; warning: {warning}"));
    }
    Ok(Reply::Outcome(Outcome::Success {
        revision: s.revision(),
        result: result_json(&done)?,
        summary,
    }))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[("export.page.run", run)];

#[cfg(test)]
mod tests;
