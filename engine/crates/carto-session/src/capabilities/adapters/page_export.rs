//! `export.page.run` (#840): one `Session::export_page` job, run inline as
//! `catalog.offline.run` runs its job; `export.pages.run` (#863): one
//! `Session::export_pages` job, several pages into one PDF.

use std::path::PathBuf;

use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::invoke::Outcome;
use crate::{
    FontPolicy, PageExportFormat, PageExportOptions, PagesExportOptions, PdfxReport, PdfxRequest,
    Session, SessionError, Started, SvgUnit,
};

/// The `pdfx` and `output_intent` arguments (#899), read (both, before
/// either is refused): the PDF/X request, if any. `output_intent` without
/// `pdfx` x4 is refused, never dropped.
fn pdfx_request(a: &mut Arguments) -> Result<Option<PdfxRequest>, SessionError> {
    let pdfx = a.opt_str("pdfx")?;
    let output_intent = a.opt_str("output_intent")?;
    match (pdfx.as_deref(), output_intent) {
        (Some("x4"), output_intent) => Ok(Some(PdfxRequest {
            output_intent,
            ..PdfxRequest::x4()
        })),
        (_, Some(_)) => Err(a.refuse(
            "output_intent",
            "pdfx_incompatible",
            "output_intent is the output intent of a PDF/X export: give pdfx x4 with it".into(),
        )),
        (Some("none") | None, None) => Ok(None),
        (Some(_), None) => unreachable!("schema checked"),
    }
}

/// `; PDF/X-4 for “<condition>” (<intent>)`, for a PDF/X export.
fn pdfx_summary(pdfx: Option<&PdfxReport>) -> String {
    pdfx.map(|p| {
        format!(
            " as {} for “{}” ({})",
            p.version, p.output_condition, p.output_intent
        )
    })
    .unwrap_or_default()
}

fn run_frame_raster(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let path = PathBuf::from(a.str("path")?);
    let options = a.get::<crate::FrameRasterOptions>("options")?;
    let request = super::data::job_request(a);
    if !path.is_absolute() || path.file_name().is_none() {
        return Err(a.refuse(
            "path",
            "destination",
            "Choose an absolute output filename.".into(),
        ));
    }
    let job = s.prepare_frame_raster(&options)?;
    match job.run(&s.jobs(), request, &path, &mut |_| true, &|| false)? {
        Started::Existing(record) => Ok(Reply::Outcome(super::data::existing(s, &record))),
        Started::New(done) => Ok(Reply::Outcome(Outcome::Success {
            revision: s.revision(),
            result: result_json(&done)?,
            summary: format!(
                "Exported {} × {} georeferenced pixels to {}",
                done.width,
                done.height,
                path.display()
            ),
        })),
    }
}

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
    let pdfx = pdfx_request(a);
    let fonts = a.opt::<FontPolicy>("fonts")?;
    let request = super::data::job_request(a);
    let pdfx = pdfx?;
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
    // File approval grants no network authority. Apply the same conservative
    // source check as a local map export before compiling any frame. Terrain
    // workers additionally retain their rejecting local-only URL resolver.
    if s.active_agent_run().is_some() {
        let control = carto_terrain::TerrainReadControl::new(128 << 20)?;
        if crate::output::network_denial(s, "export.page.run", None, true, &control)?.is_some() {
            return Ok(Reply::Outcome(Outcome::problem(
                "/operation_id",
                "network_authority_required",
                "Agent page export requires local sources. No remote source was opened.",
            )));
        }
    }
    let options = PageExportOptions {
        format,
        dpi: dpi.unwrap_or(if format == PageExportFormat::Pdf {
            carto_render::pdf::DEFAULT_EFFECT_DPI
        } else {
            PageExportOptions::default().dpi
        }),
        include_bleed,
        svg_unit: match unit.as_deref().unwrap_or("mm") {
            "mm" => SvgUnit::Mm,
            "pt" => SvgUnit::Pt,
            _ => unreachable!("schema checked"),
        },
        fonts: fonts.unwrap_or_default(),
    };
    let started = match &pdfx {
        Some(pdfx) => s.export_page_pdfx(&page_id, &path, &options, pdfx, request, &mut |_| true),
        None => s.export_page(&page_id, &path, &options, request, &mut |_| true),
    };
    let done = match started? {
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
        "Exported the page to {}{} ({size}{w:.1} × {h:.1} mm); map Undo does not restore an overwritten file",
        path.display(),
        pdfx_summary(done.pdfx.as_ref()),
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
    let effect_dpi = a
        .opt_f64("dpi")?
        .unwrap_or(carto_render::pdf::DEFAULT_EFFECT_DPI);
    let pdfx = pdfx_request(a);
    let fonts = a.opt::<FontPolicy>("fonts")?;
    let request = super::data::job_request(a);
    let pdfx = pdfx?;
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
        effect_dpi,
        include_bleed,
        fonts: fonts.unwrap_or_default(),
    };
    let ids = page_ids.as_deref();
    let started = match &pdfx {
        Some(pdfx) => s.export_pages_pdfx(ids, &path, &options, pdfx, request, &mut |_| true),
        None => s.export_pages(ids, &path, &options, request, &mut |_| true),
    };
    let done = match started? {
        Started::New(done) => done,
        Started::Existing(record) => {
            return Ok(Reply::Outcome(super::data::existing(s, &record)));
        }
    };
    let layers: usize = done.pages.iter().map(|p| p.layers.len()).sum();
    let mut summary = format!(
        "Exported {} page{} to {}{} with {layers} optional content layer{}; map Undo does not \
         restore an overwritten file",
        done.pages.len(),
        if done.pages.len() == 1 { "" } else { "s" },
        path.display(),
        pdfx_summary(done.pdfx.as_ref()),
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

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("export.frame_raster.run", run_frame_raster),
    ("export.page.run", run),
    ("export.pages.run", run_pages),
];

#[cfg(test)]
mod tests;
