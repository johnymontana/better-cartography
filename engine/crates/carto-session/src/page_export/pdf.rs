//! A page export as PDF (#848): the compiled page through the render
//! crate's PDF writer (`carto_render::pdf`), its boxes from the page and
//! an optional content group per layer of each of its map frames (#863).

use std::path::Path;

use carto_core::art::{ArtKind, Page};
use carto_core::display_list::DisplayList;
use carto_render::pdf::{
    PdfError, PdfFrame, PdfOptions, PdfPage, PdfPageLayers, check, write_pdf_document,
};

use super::PageExportJob;
use crate::{ExportProgress, SessionError, ValidationProblem};

/// Refuse a page the PDF writer cannot write, before any job or file: a
/// validation problem at `/format`, code `unsupported` naming the slice
/// that adds what it cannot encode yet ("gradients and patterns in PDF
/// arrive with #875"), or code `font_not_embeddable` naming a font whose licence forbids
/// embedding (outlining arrives with #862) or whose glyphs are colour
/// images, such as emoji (#857). Shapes the page's text to find its fonts.
pub(super) fn refuse_unsupported(dl: &DisplayList) -> Result<(), SessionError> {
    let (code, message) = match check(dl) {
        Ok(()) => return Ok(()),
        Err(PdfError::Unsupported(u)) => ("unsupported", u.message()),
        Err(PdfError::Font(refusal)) => ("font_not_embeddable", refusal.message()),
        Err(e) => ("unsupported", e.to_string()),
    };
    Err(SessionError::Validation(vec![ValidationProblem {
        path: "/format".into(),
        code: code.into(),
        message,
    }]))
}

/// Refuse a page with a visible CMYK or spot-ink fill or stroke, before any
/// job or file: the display list and the PDF writer are sRGB only, so the
/// PDF would carry the naive display colour as DeviceRGB without a word
/// (#854). A disabled slot draws nothing, so its paint does not count
/// (#866). A validation problem at `/format`, code `unsupported`; PNG and
/// SVG draw the display colour.
pub(super) fn refuse_tagged(page: &Page) -> Result<(), SessionError> {
    // Visible nodes in visible groups too (#855).
    let tagged = carto_core::art::group::visible_nodes(&page.items)
        .into_iter()
        .find(|n| {
            n.appearance
                .slots()
                .iter()
                .any(|slot| slot.enabled && slot.paint.is_tagged())
        });
    match tagged {
        Some(node) => Err(SessionError::Validation(vec![ValidationProblem {
            path: "/format".into(),
            code: "unsupported".into(),
            message: format!(
                "artwork “{}” is painted in CMYK or a spot colour: CMYK and spot colours in PDF \
                 arrive with #868",
                node.name
            ),
        }])),
        None => Ok(()),
    }
}

/// The page's drawn map frames, in drawing order, those in groups of
/// artwork (#855) included: the frames whose layers the PDF writer makes
/// optional content groups of (#863). Hidden frames, and frames in hidden
/// groups, are not drawn and have none.
pub(super) fn page_layers(page: &Page) -> PdfPageLayers {
    PdfPageLayers {
        frames: (carto_core::art::group::visible_nodes(&page.items).into_iter())
            .filter(|n| matches!(n.kind, ArtKind::Frame { .. }))
            .map(|n| PdfFrame {
                id: n.id,
                name: n.name.clone(),
            })
            .collect(),
    }
}

/// The PDF page of an exported box of `size_pt`: the trim box inset by
/// `bleed_pt` when bleed is exported (the display list's origin is then
/// the media box's corner).
pub(super) fn pdf_page(size_pt: [f64; 2], bleed_pt: f64, include_bleed: bool) -> PdfPage {
    let [w, h] = size_pt;
    // `size_pt` is the media box with bleed exported, the trim box
    // without.
    let b = if include_bleed { bleed_pt } else { 0.0 };
    PdfPage {
        size_pt,
        trim_box: [b, b, w - b, h - b],
        bleed_box: [0.0, 0.0, w, h],
    }
}

/// `pages` written as one PDF into `file`: two steps, the document and the
/// file.
pub(super) fn write_pdf_file(
    file: &Path,
    pages: &[(&DisplayList, PdfPage, PdfPageLayers)],
    title: Option<String>,
    step: &mut dyn FnMut(ExportProgress) -> bool,
) -> Result<(), SessionError> {
    let options = PdfOptions {
        title,
        ..PdfOptions::default()
    };
    let bytes = write_pdf_document(pages, &options).map_err(carto_render::RenderError::from)?;
    let mut go_on = |done_rows| {
        if step(ExportProgress {
            done_rows,
            total_rows: 2,
        }) {
            Ok(())
        } else {
            Err(SessionError::Cancelled)
        }
    };
    go_on(1)?;
    std::fs::write(file, &bytes).map_err(|error| SessionError::Write {
        path: file.to_path_buf(),
        error,
    })?;
    go_on(2)
}

impl PageExportJob {
    /// The page through the PDF writer: two steps, the document and the
    /// file.
    pub(super) fn write_pdf(
        &self,
        file: &Path,
        step: &mut dyn FnMut(ExportProgress) -> bool,
    ) -> Result<(), SessionError> {
        let page = pdf_page(self.size_pt, self.bleed_pt, self.options.include_bleed);
        write_pdf_file(
            file,
            &[(&self.dl, page, self.pdf_layers.clone())],
            (!self.page_name.is_empty()).then(|| self.page_name.clone()),
            step,
        )
    }
}
