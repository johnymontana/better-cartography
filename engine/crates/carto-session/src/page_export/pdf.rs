//! A page export as PDF (#848): the compiled page through the render
//! crate's PDF writer (`carto_render::pdf`), its boxes from the page.

use std::path::Path;

use carto_core::display_list::DisplayList;
use carto_render::pdf::{PdfOptions, PdfPage, unsupported, write_pdf_page};

use super::PageExportJob;
use crate::{ExportProgress, SessionError, ValidationProblem};

/// Refuse a page the PDF writer cannot encode yet, before any job or file:
/// a validation problem at `/format`, code `unsupported`, whose message
/// names the slice that adds it ("text in PDF arrives with #857").
pub(super) fn refuse_unsupported(dl: &DisplayList) -> Result<(), SessionError> {
    match unsupported(dl) {
        Some(u) => Err(SessionError::Validation(vec![ValidationProblem {
            path: "/format".into(),
            code: "unsupported".into(),
            message: u.message(),
        }])),
        None => Ok(()),
    }
}

impl PageExportJob {
    /// The PDF's page: the exported box, with the trim box inset by the
    /// bleed when bleed is exported (the display list's origin is then
    /// the media box's corner).
    fn pdf_page(&self) -> PdfPage {
        let [w, h] = self.size_pt;
        // `size_pt` is the media box with bleed exported, the trim box
        // without.
        let b = if self.options.include_bleed {
            self.bleed_pt
        } else {
            0.0
        };
        PdfPage {
            size_pt: self.size_pt,
            trim_box: [b, b, w - b, h - b],
            bleed_box: [0.0, 0.0, w, h],
        }
    }

    /// The page through the PDF writer: two steps, the document and the
    /// file.
    pub(super) fn write_pdf(
        &self,
        file: &Path,
        step: &mut dyn FnMut(ExportProgress) -> bool,
    ) -> Result<(), SessionError> {
        let options = PdfOptions {
            title: (!self.page_name.is_empty()).then(|| self.page_name.clone()),
            ..PdfOptions::default()
        };
        let bytes = write_pdf_page(&self.dl, &self.pdf_page(), &options)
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
}
