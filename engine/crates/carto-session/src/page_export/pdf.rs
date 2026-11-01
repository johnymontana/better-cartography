//! A page export as PDF (#848): the compiled page through the render
//! crate's PDF writer (`carto_render::pdf`), its boxes from the page and
//! an optional content group per layer of each of its map frames (#863).

use std::path::Path;

use carto_core::art::{ArtKind, Page};
use carto_core::display_list::DisplayList;
use carto_render::pdf::{
    FontPolicy, IccProfiles, PdfError, PdfFrame, PdfOptions, PdfPage, PdfPageLayers, PdfxProfile,
    check_with, write_pdf_document_with, write_pdfx_document,
};

use super::PageExportJob;
use crate::{ExportProgress, SessionError, ValidationProblem};

/// Refuse a page the PDF writer cannot write under the font policy
/// `fonts`, before any job or file: a validation problem at `/format`,
/// code `unsupported` for good naming the artwork for a spot ink under a
/// gradient, a pattern or a blend mode other than normal, or named as a
/// colorant PDF reserves (#868), or for a drop shadow or blur (#885; the
/// PDF mapping is #900); code `font_not_embeddable` naming a font whose
/// licence forbids embedding (unless the text is outlined, #862) or whose
/// glyphs are colour images, such as emoji (#857); or under
/// [`FontPolicy::Refuse`] a problem at `/fonts`, code `font_substituted` or
/// `missing_glyphs`, naming the text not set as asked (#862). Gradients and
/// patterns are written since #875, CMYK and spot inks as process colour
/// and Separations (#868). Shapes the page's text to find its fonts.
pub(super) fn refuse_unsupported(dl: &DisplayList, fonts: FontPolicy) -> Result<(), SessionError> {
    let (path, code, message) = match check_with(dl, fonts) {
        Ok(()) => return Ok(()),
        Err(PdfError::Spot(refusal)) => ("/format", "unsupported", refusal.message()),
        Err(PdfError::Font(refusal)) => ("/format", "font_not_embeddable", refusal.message()),
        Err(PdfError::FontPolicy(issue)) => ("/fonts", issue.code(), issue.message()),
        Err(e) => ("/format", "unsupported", e.to_string()),
    };
    Err(SessionError::Validation(vec![ValidationProblem {
        path: path.into(),
        code: code.into(),
        message,
    }]))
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

/// `pages` written as one PDF into `file`, their text's fonts as `fonts`
/// says (#862) and their tagged CMYK in the ICC `profiles` it was read in
/// (#868), as PDF/X-4 for `pdfx` (#899): two steps, the document and the
/// file.
pub(super) fn write_pdf_file(
    file: &Path,
    pages: &[(&DisplayList, PdfPage, PdfPageLayers)],
    title: Option<String>,
    fonts: FontPolicy,
    profiles: &IccProfiles,
    pdfx: Option<&PdfxProfile>,
    step: &mut dyn FnMut(ExportProgress) -> bool,
) -> Result<(), SessionError> {
    let options = PdfOptions {
        title,
        fonts,
        ..PdfOptions::default()
    };
    let bytes = match pdfx {
        Some(pdfx) => write_pdfx_document(pages, &options, profiles, pdfx),
        None => write_pdf_document_with(pages, &options, profiles),
    }
    .map_err(carto_render::RenderError::from)?;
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
            self.options.fonts,
            &self.pdf_profiles,
            self.pdfx.as_ref().map(|p| &p.profile),
            step,
        )
    }
}
