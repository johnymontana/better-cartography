//! `export.page.run` (#840): one `Session::export_page` job, run inline as
//! `catalog.offline.run` runs its job; `export.pages.run` (#863): one
//! `Session::export_pages` job, several pages into one PDF.

use std::path::PathBuf;

use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::invoke::Outcome;
use crate::{
    FontPolicy, PageExportFormat, PageExportOptions, PagesExportOptions, Session, SessionError,
    Started, SvgUnit,
};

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
    let fonts = a.opt::<FontPolicy>("fonts")?;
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
    if format != PageExportFormat::Pdf && fonts.is_some_and(|f| f != FontPolicy::Embed) {
        return Err(a.refuse(
            "fonts",
            "format",
            "outline_all and refuse apply only to PDF: a PNG and an SVG draw the glyphs".into(),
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
        fonts: fonts.unwrap_or_default(),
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

fn run_pages(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    // Every argument is read before any is refused, so none is dropped.
    let path = PathBuf::from(a.str("path")?);
    let page_ids: Option<Vec<String>> = a.opt("page_ids")?;
    let include_bleed = a.opt_bool("include_bleed")?.unwrap_or(false);
    let fonts = a.opt::<FontPolicy>("fonts")?;
    let request = super::data::job_request(a);
    if !path.is_absolute() || path.file_name().is_none() {
        return Err(a.refuse(
            "path",
            "destination",
            "choose an absolute output file path".into(),
        ));
    }
    if PageExportFormat::from_path(&path) != Some(PageExportFormat::Pdf) {
        return Err(a.refuse(
            "path",
            "format",
            "several pages export to one PDF: the path must end in .pdf".into(),
        ));
    }
    let options = PagesExportOptions {
        include_bleed,
        fonts: fonts.unwrap_or_default(),
    };
    let done = match s.export_pages(page_ids.as_deref(), &path, &options, request, &mut |_| true)? {
        Started::New(done) => done,
        Started::Existing(record) => {
            return Ok(Reply::Outcome(super::data::existing(s, &record)));
        }
    };
    let layers: usize = done.pages.iter().map(|p| p.layers.len()).sum();
    let mut summary = format!(
        "Exported {} page{} to {} with {layers} optional content layer{}; map Undo does not \
         restore an overwritten file",
        done.pages.len(),
        if done.pages.len() == 1 { "" } else { "s" },
        path.display(),
        if layers == 1 { "" } else { "s" },
    );
    // What was drawn other than as asked, never silently.
    for warning in &done.warnings {
        summary.push_str(&format!("; warning: {warning}"));
    }
    Ok(Reply::Outcome(Outcome::Success {
        revision: s.revision(),
        result: result_json(&done)?,
        summary,
    }))
}

pub(super) const HANDLERS: &[(&str, Handler)] =
    &[("export.page.run", run), ("export.pages.run", run_pages)];

#[cfg(test)]
mod tests;
