//! Several pages into one PDF (#863): all of a document's pages, or the
//! ones asked for in the order asked, each at its own size with its own
//! MediaBox, TrimBox and BleedBox.
//!
//! [`Session::prepare_pages_export`] compiles every page as
//! [`Session::prepare_page_export`] does (map frames, their terrain), and
//! refuses what the PDF writer cannot encode on any of them before any job
//! or file, naming the page; the [`PagesExportJob`] it returns holds
//! nothing of the session. Its map frames' layers are optional content
//! groups named `"<frame> / <layer>"` (`carto_render::pdf::ocg`). It runs
//! as an `export.pages.run` job and publishes through the staged export a
//! page export uses: Cancel or a failure leaves no file and an existing
//! one untouched. [`Session::prepare_pages_export_pdfx`] writes the PDF as
//! PDF/X-4 (#899), refusing what its output intent cannot carry on any
//! page before any job or file, naming the page.

use std::path::{Path, PathBuf};

use carto_core::art::{PT_PER_MM, PageId};
use carto_core::display_list::DisplayList;
use carto_render::page::output_size;
use carto_render::pdf::{PdfOptions, PdfPage, PdfPageLayers, optional_content_names};
use serde::Serialize;

use super::{PageExportFormat, pdf, refuse, run_export_job};
use crate::catalog_rights::HazardWindow;
use crate::export_presets::{self, PdfxReport, PdfxRequest, ResolvedPdfx};
use crate::{
    ExportProgress, JobRegistry, JobRequest, JobSpec, Session, SessionError, Started,
    ValidationProblem, publication,
};

/// How [`Session::prepare_pages_export`] writes its PDF.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PagesExportOptions {
    /// Export each page's media box (its trim box grown by its bleed on
    /// every side) instead of its trim box.
    pub include_bleed: bool,
    /// Embed the text's fonts, outline every glyph, or refuse text not set
    /// as asked (#862), on every page.
    pub fonts: carto_render::pdf::FontPolicy,
    pub effect_dpi: f64,
}

impl Default for PagesExportOptions {
    fn default() -> Self {
        Self {
            include_bleed: false,
            fonts: Default::default(),
            effect_dpi: carto_render::pdf::DEFAULT_EFFECT_DPI,
        }
    }
}

/// A page of a [`PagesExport`].
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct ExportedPage {
    pub page_id: PageId,
    pub name: String,
    /// `[width, height]` of what was exported (trim or media box), in
    /// points: the page's MediaBox.
    pub size_pt: [f64; 2],
    /// The same in millimetres.
    pub size_mm: [f64; 2],
    /// The page's optional content groups, `"<frame> / <layer>"`, in
    /// order: what a PDF reader's Layers panel lists for it.
    pub layers: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub rasterized_regions: Vec<carto_render::pdf::PdfEffectRegion>,
}

/// What an `export.pages.run` job wrote.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct PagesExport {
    pub job_id: String,
    /// Always `pdf`.
    pub format: PageExportFormat,
    pub file: PathBuf,
    pub include_bleed: bool,
    /// The pages, in the file's order.
    pub pages: Vec<ExportedPage>,
    /// What was drawn other than as asked, each naming its page.
    pub warnings: Vec<String>,
    /// A PDF/X export only (#899): the standard and output intent it was
    /// written to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pdfx: Option<PdfxReport>,
}

/// One compiled page of a [`PagesExportJob`].
#[derive(Debug, Clone)]
struct CompiledPage {
    dl: DisplayList,
    pdf: PdfPage,
    layers: PdfPageLayers,
    summary: ExportedPage,
}

/// Several pages ready to be written into one PDF, and nothing of the
/// session. See [`Session::prepare_pages_export`].
#[derive(Debug, Clone)]
pub struct PagesExportJob {
    pub(crate) review: Option<crate::PrintReview>,
    hazards: HazardWindow,
    agent: Option<publication::AgentExportBinding>,
    pages: Vec<CompiledPage>,
    /// The document's name: the PDF's title.
    title: Option<String>,
    include_bleed: bool,
    /// What the text's fonts become (#862).
    fonts: carto_render::pdf::FontPolicy,
    effect_dpi: f64,
    warnings: Vec<String>,
    /// The ICC profiles the pages' CMYK is read in (#868).
    profiles: carto_render::pdf::IccProfiles,
    /// PDF/X only (#899): the resolved output intent.
    pdfx: Option<ResolvedPdfx>,
}

/// `problem` about the `n`-th page (1-based), `name`: its message names
/// the page.
fn on_page(n: usize, name: &str, error: SessionError) -> SessionError {
    match error {
        SessionError::Validation(problems) => SessionError::Validation(
            problems
                .into_iter()
                .map(|p| ValidationProblem {
                    message: format!("page {n} “{name}”: {}", p.message),
                    ..p
                })
                .collect(),
        ),
        other => other,
    }
}

impl Session {
    /// Compile pages `page_ids`, in that order (every page of the document,
    /// in page order, when `None`), for one PDF (see the module
    /// documentation), and return the job that writes it. An id that does
    /// not exist is [`SessionError::PageNotFound`]; no pages, an empty
    /// list or a page listed twice is a [`SessionError::Validation`] at
    /// `/page_ids`; what the PDF cannot encode, on any page, is one at
    /// `/format` (or, under [`FontPolicy::Refuse`], text not set as asked
    /// at `/fonts`, #862) naming the page, as
    /// [`Session::prepare_page_export`] refuses it.
    ///
    /// [`FontPolicy::Refuse`]: carto_render::pdf::FontPolicy::Refuse
    pub fn prepare_pages_export(
        &self,
        page_ids: Option<&[String]>,
        options: &PagesExportOptions,
    ) -> Result<PagesExportJob, SessionError> {
        self.prepare_pages_export_with(page_ids, options, None)
    }

    /// [`prepare_pages_export`](Self::prepare_pages_export) as a PDF/X
    /// file (#899): `pdfx` resolved before the pages are compiled, then
    /// what its output intent cannot carry refused on each page, naming it
    /// (codes `pdfx_output_intent` and `pdfx_incompatible` at `/pdfx`, as
    /// [`Session::prepare_page_export_pdfx`] refuses them).
    pub fn prepare_pages_export_pdfx(
        &self,
        page_ids: Option<&[String]>,
        options: &PagesExportOptions,
        pdfx: &PdfxRequest,
    ) -> Result<PagesExportJob, SessionError> {
        self.prepare_pages_export_with(page_ids, options, Some(pdfx))
    }

    fn prepare_pages_export_with(
        &self,
        page_ids: Option<&[String]>,
        options: &PagesExportOptions,
        pdfx: Option<&PdfxRequest>,
    ) -> Result<PagesExportJob, SessionError> {
        let ids: Vec<PageId> = match page_ids {
            None => self.project.pages.iter().map(|p| p.id).collect(),
            Some(ids) => ids
                .iter()
                .map(|id| self.existing_page(id))
                .collect::<Result<_, _>>()?,
        };
        if ids.is_empty() {
            return Err(refuse(
                "/page_ids",
                match page_ids {
                    None => "the document has no pages to export",
                    Some(_) => "name at least one page to export",
                },
            ));
        }
        for (i, id) in ids.iter().enumerate() {
            if ids[..i].contains(id) {
                return Err(refuse(
                    "/page_ids",
                    format!("page {id} is listed twice; each page is exported once"),
                ));
            }
        }
        let pdfx = pdfx.map(|r| self.resolve_pdfx(r)).transpose()?;
        let mut hazards = HazardWindow::default();
        let mut pages = Vec::with_capacity(ids.len());
        let mut warnings = Vec::new();
        for (i, id) in ids.iter().enumerate() {
            let page = self.project.page(*id).expect("checked above");
            let n = i + 1;
            let (dl, window) = self
                .compile_page_for_export(*id, options.include_bleed)
                .map_err(|e| on_page(n, &page.name, e))?;
            hazards.include(window);
            pdf::refuse_unsupported(&dl, options.fonts).map_err(|e| on_page(n, &page.name, e))?;
            let layers = pdf::page_layers(page);
            let size_pt = output_size(page, options.include_bleed);
            // A knocked-out overprint is never silent (#868).
            let overprints = carto_render::pdf::overprint_warnings(&dl);
            warnings.extend(
                (dl.warnings.iter().chain(&overprints))
                    .map(|w| format!("page {n} “{}”: {w}", page.name)),
            );
            pages.push(CompiledPage {
                pdf: pdf::pdf_page(size_pt, page.bleed_pt, options.include_bleed),
                summary: ExportedPage {
                    page_id: *id,
                    name: page.name.clone(),
                    size_pt,
                    size_mm: size_pt.map(|v| v / PT_PER_MM),
                    layers: optional_content_names(&dl, &layers),
                    rasterized_regions: pdf::regions(&dl, size_pt, options.effect_dpi)
                        .map_err(|e| on_page(n, &page.name, e))?,
                },
                layers,
                dl,
            });
        }
        // Nor is a spot ink shown with two alternates, on any pages (#868).
        warnings.extend(carto_render::pdf::spot_alternate_warnings(
            pages.iter().map(|p| &p.dl),
        ));
        self.last_warnings.replace(warnings.clone());
        let profiles =
            carto_render::pdf::IccProfiles::of_lists(pages.iter().map(|p| &p.dl), &self.assets);
        if let Some(pdfx) = &pdfx {
            for (i, page) in pages.iter().enumerate() {
                export_presets::refuse_incompatible(&page.dl, &profiles, pdfx)
                    .map_err(|e| on_page(i + 1, &page.summary.name, e))?;
            }
        }
        Ok(PagesExportJob {
            review: None,
            hazards,
            agent: self.agent_export_binding(),
            pages,
            profiles,
            title: (!self.project.name.is_empty()).then(|| self.project.name.clone()),
            include_bleed: options.include_bleed,
            fonts: options.fonts,
            effect_dpi: options.effect_dpi,
            warnings,
            pdfx,
        })
    }

    /// [`prepare_pages_export`](Self::prepare_pages_export) and
    /// [`PagesExportJob::run_registered`] in one call, for the CLI and the
    /// `export.pages.run` row. A retried idempotency key returns the
    /// existing job and writes nothing.
    pub fn export_pages(
        &self,
        page_ids: Option<&[String]>,
        path: &Path,
        options: &PagesExportOptions,
        request: JobRequest,
        progress: &mut dyn FnMut(ExportProgress) -> bool,
    ) -> Result<Started<PagesExport>, SessionError> {
        if let Some(record) = self.existing_job(&request) {
            return Ok(Started::Existing(record));
        }
        self.prepare_pages_export(page_ids, options)?
            .run_registered(&self.jobs, request, path, progress)
    }

    /// [`export_pages`](Self::export_pages) as a PDF/X file (#899): what
    /// [`prepare_pages_export_pdfx`](Self::prepare_pages_export_pdfx)
    /// refuses is refused before any job or file.
    pub fn export_pages_pdfx(
        &self,
        page_ids: Option<&[String]>,
        path: &Path,
        options: &PagesExportOptions,
        pdfx: &PdfxRequest,
        request: JobRequest,
        progress: &mut dyn FnMut(ExportProgress) -> bool,
    ) -> Result<Started<PagesExport>, SessionError> {
        if let Some(record) = self.existing_job(&request) {
            return Ok(Started::Existing(record));
        }
        self.prepare_pages_export_pdfx(page_ids, options, pdfx)?
            .run_registered(&self.jobs, request, path, progress)
    }
}

impl PagesExportJob {
    /// The pages' compiled display lists, in order.
    pub fn display_lists(&self) -> impl Iterator<Item = &DisplayList> {
        self.pages.iter().map(|p| &p.dl)
    }

    pub(crate) fn summaries(&self) -> impl Iterator<Item = &ExportedPage> {
        self.pages.iter().map(|page| &page.summary)
    }

    pub(crate) fn print_scenes(&self) -> impl Iterator<Item = (&DisplayList, serde_json::Value)> {
        self.pages.iter().map(|p|(&p.dl,serde_json::json!({
            "page":p.summary.page_id,"name":p.summary.name,"title":self.title,
            "media_pt":p.pdf.size_pt,"trim_pt":p.pdf.trim_box,"bleed_pt":p.pdf.bleed_box,
            "frames":p.layers.frames.iter().map(|f|(f.id,&f.name)).collect::<Vec<_>>(),"layers":p.summary.layers
        })))
    }
    /// Register this export in `jobs` (`export.pages.run`, labelled after
    /// the file) and run it as that job; a retried idempotency key returns
    /// the existing job and writes nothing.
    pub fn run_registered(
        &self,
        jobs: &JobRegistry,
        request: JobRequest,
        path: &Path,
        listener: &mut dyn FnMut(ExportProgress) -> bool,
    ) -> Result<Started<PagesExport>, SessionError> {
        self.run_registered_unless_cancelled(jobs, request, path, listener, &|| false)
    }

    /// [`run_registered`](Self::run_registered) whose caller's own cancel
    /// (`cancelled`, polled while #325's admission holds the job) cancels
    /// the held job through the registry. Once the job runs, `listener`
    /// returning `false` cancels it between rasterized effect tiles, after
    /// document assembly or before the staged file is published.
    pub fn run_registered_unless_cancelled(
        &self,
        jobs: &JobRegistry,
        request: JobRequest,
        path: &Path,
        listener: &mut dyn FnMut(ExportProgress) -> bool,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Started<PagesExport>, SessionError> {
        run_export_job(
            self.hazards,
            self.review.as_ref(),
            self.agent.as_ref(),
            jobs,
            JobSpec::export_to(
                if self.review.is_some() {
                    "export.preset.run"
                } else {
                    "export.pages.run"
                },
                path,
                request,
            ),
            path,
            listener,
            cancelled,
            &mut |file, step| {
                let pages: Vec<_> = (self.pages.iter())
                    .map(|p| (&p.dl, p.pdf, p.layers.clone()))
                    .collect();
                pdf::write_pdf_file(
                    file,
                    &pages,
                    &PdfOptions {
                        title: self.title.clone(),
                        fonts: self.fonts,
                        effect_dpi: self.effect_dpi,
                        ..PdfOptions::default()
                    },
                    &self.profiles,
                    self.pdfx.as_ref().map(|p| &p.profile),
                    step,
                )
            },
            &|handle| PagesExport {
                job_id: handle.id().as_str().to_owned(),
                format: PageExportFormat::Pdf,
                file: path.to_path_buf(),
                include_bleed: self.include_bleed,
                pages: self.summaries().cloned().collect(),
                warnings: self.warnings.clone(),
                pdfx: self.pdfx.as_ref().map(|p| p.report.clone()),
            },
        )
    }
}
