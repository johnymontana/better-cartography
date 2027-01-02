//! Page export (#840): a page's artwork to PNG, SVG or PDF (#848) at its
//! physical size.
//!
//! [`Session::prepare_page_export`] compiles the page into the display list
//! (`carto_render::page::compile_page`) and returns a [`PageExportJob`] that
//! holds nothing of the session, so the app can write it off the engine lock.
//! The job draws through the existing backends only: the tiled CPU raster
//! and [`PngWriter`] for PNG (pHYs carries the DPI), the SVG writer for SVG
//! (`viewBox` in points, `width`/`height` in mm or pt), the PDF writer for
//! PDF (`page_export::pdf`; what it cannot encode yet is refused before
//! the job starts). It is an
//! `export.page.run` job in the session's registry and publishes through
//! the shared staged export (`map_export::StagedExport`): the file is
//! written privately beside its destination and renamed into place only
//! when complete, so Cancel or a failure leaves no file behind and an
//! existing file untouched.
//!
//! Map frames (#844) build their scenes in
//! [`Session::prepare_page_export`], under the engine lock and before the
//! job is registered, with blocking tile fetches and raster reads. Nothing
//! commits late, but Stop cannot interrupt that compilation: a slow tile
//! source holds the export until its frames are built (a known gap; a map
//! export checks its admission around each fetch).
//!
//! Sizes follow ADR 0015: an image is `round(size_pt × dpi / 72)` pixels a
//! side (`ExportSize::Page` rounds the same way), and pixel = (page point +
//! bleed when bleed is exported) × dpi / 72.
//!
//! A map frame's terrain layers (#863) are rendered into the compiled page
//! once, for every format ([`terrain`]), so a page's PNG and its PDF draw
//! the same terrain image. Several pages go into one PDF through
//! [`Session::prepare_pages_export`] ([`pages`]), an `export.pages.run`
//! job.
//!
//! A PDF can be PDF/X-4 (#899, ADR 0016):
//! [`Session::prepare_page_export_pdfx`] and
//! [`Session::prepare_pages_export_pdfx`] resolve a [`PdfxRequest`]
//! (`crate::export_presets`) before compiling, refuse what its output
//! intent cannot carry once the pages are compiled, and write through
//! `carto_render::pdf::write_pdfx_document`; all before any job or file.

use std::path::{Path, PathBuf};

use carto_core::art::{PT_PER_MM, PageId};
use carto_core::display_list::DisplayList;
use carto_core::style::Color;
use carto_render::page::{PageCompileError, PageCompileOptions, compile_page_with, output_size};
use carto_render::svg::write_svg_page;
use carto_render::{PngWriter, SvgOptions, SvgUnit, render_tiled};
use serde::Serialize;

use crate::catalog_rights::HazardWindow;
use crate::export_presets::{self, PdfxReport, PdfxRequest, ResolvedPdfx};
use crate::{
    ExportProgress, JobHandle, JobRegistry, JobRequest, JobSpec, JobTicket, Session, SessionError,
    Started, ValidationProblem, map_export, publication,
};

/// The highest resolution of a PNG page export or a PDF effect, in dots per inch.
pub use carto_core::print_preset::MAX_PAGE_EXPORT_DPI;
/// The longest side of a PNG page export, in pixels: an A0 sheet at 1200
/// dpi fits, and so does a 200-inch side at 300 dpi.
pub const MAX_PAGE_EXPORT_SIDE_PX: u32 = 65_535;
/// Decimal places of an exported page's SVG coordinates: 0.0001 pt, far
/// below the 0.01 pt position tolerance of M5 (#839).
const SVG_PRECISION: usize = 4;
/// Bytes a strip of rows may hold before the tile side shrinks below
/// [`carto_render::DEFAULT_TILE`].
const STRIP_BYTES: u64 = 32 << 20;

pub use carto_core::print_preset::PageExportFormat;

/// How [`Session::prepare_page_export`] writes a page.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PageExportOptions {
    pub format: PageExportFormat,
    /// PNG output or localized PDF effect pixels per inch, more than 0 and at
    /// most [`MAX_PAGE_EXPORT_DPI`]. PNG records this in its pHYs chunk. SVG
    /// uses physical units and ignores it.
    pub dpi: f64,
    /// Export the media box (trim plus bleed on every side) instead of the
    /// trim box.
    pub include_bleed: bool,
    /// The unit of the SVG's `width` and `height` attributes, `Mm` or `Pt`
    /// (`Px` is refused: a CSS pixel is not a physical size). The
    /// `viewBox` is in points either way.
    pub svg_unit: SvgUnit,
    /// PDF: embed the text's fonts, outline every glyph, or refuse text
    /// not set as asked (#862). A PNG or an SVG ignores it.
    pub fonts: carto_render::pdf::FontPolicy,
}

impl Default for PageExportOptions {
    fn default() -> Self {
        PageExportOptions {
            format: PageExportFormat::Png,
            dpi: 150.0,
            include_bleed: false,
            svg_unit: SvgUnit::Mm,
            fonts: carto_render::pdf::FontPolicy::Embed,
        }
    }
}

/// What a page export wrote.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct PageExport {
    pub job_id: String,
    pub page_id: PageId,
    pub format: PageExportFormat,
    pub file: PathBuf,
    /// `[width, height]` of what was exported (trim or media box), in points.
    pub size_pt: [f64; 2],
    /// The same in millimetres.
    pub size_mm: [f64; 2],
    pub include_bleed: bool,
    /// PNG only: the image's resolution and size in pixels.
    pub dpi: Option<f64>,
    pub width_px: Option<u32>,
    pub height_px: Option<u32>,
    /// What was drawn other than as asked, from the compiled page: a text
    /// whose font is not installed, set in the fallback face (#845). Empty
    /// when everything was drawn as asked.
    pub warnings: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub rasterized_regions: Vec<carto_render::pdf::PdfEffectRegion>,
    /// A PDF/X export only (#899): the standard and output intent it was
    /// written to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pdfx: Option<PdfxReport>,
}

/// A page export ready to run: the page compiled into a display list, and
/// nothing of the session. See [`Session::prepare_page_export`].
#[derive(Debug, Clone)]
pub struct PageExportJob {
    pub(crate) review: Option<crate::PrintReview>,
    hazards: HazardWindow,
    agent: Option<publication::AgentExportBinding>,
    dl: DisplayList,
    page_id: PageId,
    /// The page's name: a PDF's title.
    page_name: String,
    /// The page's bleed on each side, in points: a PDF's trim box is inset
    /// by it when bleed is exported.
    bleed_pt: f64,
    size_pt: [f64; 2],
    options: PageExportOptions,
    /// PNG only: the image in pixels.
    pixels: Option<(u32, u32)>,
    /// PDF only: the page's map frames, whose layers become optional
    /// content (#863).
    pdf_layers: carto_render::pdf::PdfPageLayers,
    rasterized_regions: Vec<carto_render::pdf::PdfEffectRegion>,
    /// PDF only: the ICC profiles the page's CMYK is read in (#868).
    pdf_profiles: carto_render::pdf::IccProfiles,
    /// PDF/X only (#899): the resolved output intent.
    pdfx: Option<ResolvedPdfx>,
}

fn refuse(path: &str, message: impl Into<String>) -> SessionError {
    SessionError::Validation(vec![ValidationProblem {
        path: path.into(),
        code: "range".into(),
        message: message.into(),
    }])
}

/// The image of `size_pt` at `dpi`: `round(pt × dpi / 72)` pixels a side.
pub(crate) fn pixels(size_pt: [f64; 2], dpi: f64) -> Result<(u32, u32), SessionError> {
    if !(dpi.is_finite() && dpi > 0.0 && dpi <= MAX_PAGE_EXPORT_DPI) {
        return Err(refuse(
            "/dpi",
            format!(
                "the resolution must be more than 0 and at most {MAX_PAGE_EXPORT_DPI} dpi, not {dpi}"
            ),
        ));
    }
    let side = |pt: f64| (pt * dpi / 72.0).round();
    let (w, h) = (side(size_pt[0]), side(size_pt[1]));
    let max = f64::from(MAX_PAGE_EXPORT_SIDE_PX);
    if !(w >= 1.0 && h >= 1.0 && w <= max && h <= max) {
        return Err(refuse(
            "/dpi",
            format!(
                "a page of {:.2} × {:.2} mm at {dpi} dpi is {w} × {h} px; each side must be 1 to \
                 {MAX_PAGE_EXPORT_SIDE_PX} px",
                size_pt[0] / PT_PER_MM,
                size_pt[1] / PT_PER_MM
            ),
        ));
    }
    Ok((w as u32, h as u32))
}

impl Session {
    /// Compile page `page_id` for export (see the module documentation) and
    /// return the job that writes it, which needs nothing more from the
    /// session. A page id that does not exist is
    /// [`SessionError::PageNotFound`]; a resolution or image size out of
    /// range, an SVG unit of `px`, or a visible node that cannot be drawn
    /// (named, with its field) is a [`SessionError::Validation`].
    pub fn prepare_page_export(
        &self,
        page_id: &str,
        options: &PageExportOptions,
    ) -> Result<PageExportJob, SessionError> {
        self.prepare_page_export_with(page_id, options, None)
    }

    /// [`prepare_page_export`](Self::prepare_page_export) as a PDF/X file
    /// (#899): `pdfx` resolved before the page is compiled, and refused at
    /// `/pdfx` (see `export_presets`) for a format other than PDF, an
    /// output intent that does not resolve to a 'prtr' CMYK or RGB profile
    /// (code `pdfx_output_intent`), or a page whose paint the output intent
    /// cannot carry (code `pdfx_incompatible`).
    pub fn prepare_page_export_pdfx(
        &self,
        page_id: &str,
        options: &PageExportOptions,
        pdfx: &PdfxRequest,
    ) -> Result<PageExportJob, SessionError> {
        self.prepare_page_export_with(page_id, options, Some(pdfx))
    }

    fn prepare_page_export_with(
        &self,
        page_id: &str,
        options: &PageExportOptions,
        pdfx: Option<&PdfxRequest>,
    ) -> Result<PageExportJob, SessionError> {
        let id = self.existing_page(page_id)?;
        let page = self.project.page(id).expect("checked above");
        let size_pt = output_size(page, options.include_bleed);
        let pixels = match options.format {
            PageExportFormat::Png => Some(pixels(size_pt, options.dpi)?),
            PageExportFormat::Svg if options.svg_unit == SvgUnit::Px => {
                return Err(refuse(
                    "/size_attribute_unit",
                    "a page's SVG has its physical size in mm or pt, not CSS px",
                ));
            }
            PageExportFormat::Svg => None,
            PageExportFormat::Pdf => None,
        };
        let pdfx = match pdfx {
            Some(_) if options.format != PageExportFormat::Pdf => {
                return Err(export_presets::not_pdf(options.format.name()));
            }
            Some(request) => Some(self.resolve_pdfx(request)?),
            None => None,
        };
        let (dl, hazards) = self.compile_page_for_export(id, options.include_bleed)?;
        let mut pdf_layers = carto_render::pdf::PdfPageLayers::default();
        let mut pdf_profiles = carto_render::pdf::IccProfiles::default();
        let mut warnings = dl.warnings.clone();
        let mut rasterized_regions = Vec::new();
        if options.format == PageExportFormat::Pdf {
            pdf::refuse_unsupported(&dl, options.fonts)?;
            rasterized_regions = pdf::regions(&dl, size_pt, options.dpi)?;
            pdf_layers = pdf::page_layers(page);
            pdf_profiles = carto_render::pdf::IccProfiles::of_lists([&dl], &self.assets);
            if let Some(pdfx) = &pdfx {
                export_presets::refuse_incompatible(&dl, &pdf_profiles, pdfx)?;
            }
            // A knocked-out overprint, and a spot ink shown with two
            // alternates, are never silent (#868).
            warnings.extend(carto_render::pdf::overprint_warnings(&dl));
            warnings.extend(carto_render::pdf::spot_alternate_warnings([&dl]));
        }
        self.last_warnings.replace(warnings);
        Ok(PageExportJob {
            review: None,
            hazards,
            agent: self.agent_export_binding(),
            dl,
            page_id: id,
            page_name: page.name.clone(),
            bleed_pt: page.bleed_pt,
            size_pt,
            options: *options,
            pixels,
            pdf_layers,
            rasterized_regions,
            pdf_profiles,
            pdfx,
        })
    }

    /// Page `id` compiled for export: the display list every format draws,
    /// its map frames' terrain rendered in (#863).
    fn compile_page_for_export(
        &self,
        id: PageId,
        include_bleed: bool,
    ) -> Result<(DisplayList, HazardWindow), SessionError> {
        let page = self
            .project
            .page(id)
            .ok_or_else(|| SessionError::PageNotFound(id.to_string()))?;
        self.compile_export_composition(&self.project, page, include_bleed)
    }

    fn compile_export_composition(
        &self,
        project: &carto_core::Project,
        page: &carto_core::art::Page,
        include_bleed: bool,
    ) -> Result<(DisplayList, HazardWindow), SessionError> {
        crate::page_terrain::require_printable(page)?;
        let hazards = self.require_print_rights(project, page)?;
        let compile = PageCompileOptions { include_bleed };
        // Map frames (#844) build their scenes as a map export does: every
        // feature, labels, the package's assets.
        let mut scene = self.export_scene_options();
        // A controlled page export receives only file-write permission.
        scene.offline |= self.active_agent_run().is_some();
        let mut dl = compile_page_with(project, self.db.as_ref(), page.id, &compile, &scene)
            .map_err(|e| match e {
                PageCompileError::PageNotFound(id) => SessionError::PageNotFound(id.to_string()),
                PageCompileError::Art {
                    id: art,
                    name,
                    field,
                    message,
                } => refuse(
                    "/page_id",
                    format!(
                        "artwork “{name}” ({art}) on the page cannot be drawn: its {field} is out \
                         of range: {message}"
                    ),
                ),
                e @ PageCompileError::Map { .. } => SessionError::Other(e.to_string()),
            })?;
        self.hydrate_page_terrain(page, &mut dl)?;
        Ok((dl, hazards))
    }

    /// [`prepare_page_export`](Self::prepare_page_export) and
    /// [`PageExportJob::run_registered`] in one call, for the CLI and the
    /// `export.page.run` row: an `export.page.run` job in the session's
    /// registry. A retried idempotency key returns the existing job and
    /// writes nothing.
    pub fn export_page(
        &self,
        page_id: &str,
        path: &Path,
        options: &PageExportOptions,
        request: JobRequest,
        progress: &mut dyn FnMut(ExportProgress) -> bool,
    ) -> Result<Started<PageExport>, SessionError> {
        if let Some(record) = self.existing_job(&request) {
            return Ok(Started::Existing(record));
        }
        self.prepare_page_export(page_id, options)?
            .run_registered(&self.jobs, request, path, progress)
    }

    /// [`export_page`](Self::export_page) as a PDF/X file (#899): what
    /// [`prepare_page_export_pdfx`](Self::prepare_page_export_pdfx) refuses
    /// is refused before any job or file.
    pub fn export_page_pdfx(
        &self,
        page_id: &str,
        path: &Path,
        options: &PageExportOptions,
        pdfx: &PdfxRequest,
        request: JobRequest,
        progress: &mut dyn FnMut(ExportProgress) -> bool,
    ) -> Result<Started<PageExport>, SessionError> {
        if let Some(record) = self.existing_job(&request) {
            return Ok(Started::Existing(record));
        }
        self.prepare_page_export_pdfx(page_id, options, pdfx)?
            .run_registered(&self.jobs, request, path, progress)
    }
}

impl PageExportJob {
    /// The image size in pixels; `None` for an SVG or a PDF.
    pub fn pixel_size(&self) -> Option<(u32, u32)> {
        self.pixels
    }

    /// `[width, height]` of the exported box, in points.
    pub fn size_pt(&self) -> [f64; 2] {
        self.size_pt
    }

    /// The compiled page, as every backend draws it.
    pub fn display_list(&self) -> &DisplayList {
        &self.dl
    }

    pub(crate) fn print_scene(&self) -> (&DisplayList, serde_json::Value) {
        (
            &self.dl,
            serde_json::json!({"media_pt":self.size_pt,"pixels":self.pixels}),
        )
    }

    /// Register this export in `jobs` (`export.page.run`, labelled after
    /// the file) and run it as that job; a retried idempotency key returns
    /// the existing job and writes nothing.
    pub fn run_registered(
        &self,
        jobs: &JobRegistry,
        request: JobRequest,
        path: &Path,
        listener: &mut dyn FnMut(ExportProgress) -> bool,
    ) -> Result<Started<PageExport>, SessionError> {
        self.run_registered_unless_cancelled(jobs, request, path, listener, &|| false)
    }

    /// [`run_registered`](Self::run_registered) whose caller's own cancel
    /// (`cancelled`, polled while #325's admission holds the job) cancels
    /// the held job through the registry.
    pub fn run_registered_unless_cancelled(
        &self,
        jobs: &JobRegistry,
        request: JobRequest,
        path: &Path,
        listener: &mut dyn FnMut(ExportProgress) -> bool,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Started<PageExport>, SessionError> {
        run_export_job(
            self.hazards,
            self.review.as_ref(),
            self.agent.as_ref(),
            jobs,
            JobSpec::export_to(
                if self.review.is_some() {
                    "export.preset.run"
                } else {
                    "export.page.run"
                },
                path,
                request,
            ),
            path,
            listener,
            cancelled,
            &mut |file, step| match (self.options.format, self.pixels) {
                (PageExportFormat::Png, Some(size)) => {
                    ensure_plain_png_destination(path)?;
                    self.write_png(file, size, step)?;
                    ensure_plain_png_destination(path)
                }
                (PageExportFormat::Png, None) => unreachable!("every PNG job has its pixel size"),
                (PageExportFormat::Svg, _) => self.write_svg(file, step),
                (PageExportFormat::Pdf, _) => self.write_pdf(file, step),
            },
            &|handle| self.export(handle, path),
        )
    }

    fn export(&self, handle: &JobHandle, path: &Path) -> PageExport {
        let png = self.options.format == PageExportFormat::Png;
        PageExport {
            job_id: handle.id().as_str().to_owned(),
            page_id: self.page_id,
            format: self.options.format,
            file: path.to_path_buf(),
            size_pt: self.size_pt,
            size_mm: self.size_pt.map(|v| v / PT_PER_MM),
            include_bleed: self.options.include_bleed,
            dpi: png.then_some(self.options.dpi),
            width_px: self.pixels.map(|p| p.0),
            height_px: self.pixels.map(|p| p.1),
            warnings: self.dl.warnings.clone(),
            rasterized_regions: self.rasterized_regions.clone(),
            pdfx: self.pdfx.as_ref().map(|p| p.report.clone()),
        }
    }

    /// The page through the tiled CPU raster into a PNG with the DPI in
    /// pHYs, strip by strip; each strip is a progress step.
    fn write_png(
        &self,
        file: &Path,
        (width, height): (u32, u32),
        step: &mut dyn FnMut(ExportProgress) -> bool,
    ) -> Result<(), SessionError> {
        let write_error = |error| SessionError::Write {
            path: file.to_path_buf(),
            error,
        };
        // A strip is the image's width by a tile's height; narrow the tile
        // for a wide image so a strip stays near STRIP_BYTES.
        let tile = (STRIP_BYTES / (u64::from(width) * 4))
            .clamp(256, u64::from(carto_render::DEFAULT_TILE)) as u32;
        let total_rows = height.div_ceil(tile.min(height));
        let out = std::io::BufWriter::new(std::fs::File::create(file).map_err(write_error)?);
        let mut png =
            PngWriter::new(out, width, height, false, self.options.dpi).map_err(write_error)?;
        let mut failure = None;
        let mut done_rows = 0;
        let finished = render_tiled(
            &self.dl,
            self.options.dpi / 72.0,
            (width, height),
            Some(Color::WHITE),
            tile,
            &mut |strip| {
                if let Err(e) = png.write_strip(strip) {
                    failure = Some(write_error(e));
                    return Ok(false);
                }
                done_rows += 1;
                Ok(step(ExportProgress {
                    done_rows,
                    total_rows,
                }))
            },
        )?;
        if let Some(e) = failure {
            return Err(e);
        }
        if !finished {
            return Err(SessionError::Cancelled);
        }
        png.finish().map_err(write_error)?;
        Ok(())
    }

    /// The page through the SVG writer: two steps, the document and the
    /// file.
    fn write_svg(
        &self,
        file: &Path,
        step: &mut dyn FnMut(ExportProgress) -> bool,
    ) -> Result<(), SessionError> {
        let options = SvgOptions {
            precision: SVG_PRECISION,
            unit: self.options.svg_unit,
            ..SvgOptions::default()
        };
        let doc = write_svg_page(&self.dl, self.size_pt, Some(Color::WHITE), &options)?;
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
        std::fs::write(file, doc.svg.as_bytes()).map_err(|error| SessionError::Write {
            path: file.to_path_buf(),
            error,
        })?;
        go_on(2)
    }
}

/// Writes an export's file privately at the path given, reporting each
/// step to the progress callback, which says whether to go on.
type WriteFile<'a> =
    dyn FnMut(&Path, &mut dyn FnMut(ExportProgress) -> bool) -> Result<(), SessionError> + 'a;

/// Register `spec` in `jobs` (through the agent run's binding, when there
/// is one) and run it: `write` writes the file privately beside `path`,
/// which is then published as the job's output and `done` says what was
/// written. `false` from `listener`, a cancel of the job or a stopped agent
/// run before publication discards the private file:
/// [`SessionError::Cancelled`], nothing at `path`. A retried idempotency
/// key returns the existing job and writes nothing.
#[allow(clippy::too_many_arguments)]
fn run_export_job<T>(
    hazards: HazardWindow,
    review: Option<&crate::PrintReview>,
    agent: Option<&publication::AgentExportBinding>,
    jobs: &JobRegistry,
    spec: JobSpec,
    path: &Path,
    listener: &mut dyn FnMut(ExportProgress) -> bool,
    cancelled: &dyn Fn() -> bool,
    write: &mut WriteFile<'_>,
    done: &dyn Fn(&JobHandle) -> T,
) -> Result<Started<T>, SessionError> {
    if let Some(agent) = agent {
        agent.validate_registry(jobs)?;
    }
    let ticket = match agent {
        Some(agent) => agent.register(jobs, spec)?,
        None => jobs.register(spec)?,
    };
    let handle = match ticket {
        JobTicket::New(handle) => handle,
        JobTicket::Existing(record) => return Ok(Started::Existing(record)),
    };
    handle.start_unless_cancelled(cancelled)?;
    let stopped = || {
        handle.cancel_requested()
            || agent.is_some_and(publication::AgentExportBinding::stopped)
            || cancelled()
    };
    let mut published = None;
    let result = (|| {
        if stopped() {
            return Err(SessionError::Cancelled);
        }
        let control = carto_terrain::TerrainReadControl::new(128 << 20)?;
        let mut staging =
            map_export::StagedExport::new(path, &control).map_err(|error| SessionError::Write {
                path: path.to_path_buf(),
                error,
            })?;
        // Observe both destinations before doing any work. A concurrent
        // create or replacement must be refused at publication.
        let manifest = review
            .map(|review| -> Result<_, SessionError> {
                let companion =
                    staging
                        .companion(crate::manifest_path(path)?)
                        .map_err(|error| SessionError::Write {
                            path: path.to_path_buf(),
                            error,
                        })?;
                Ok((review, companion))
            })
            .transpose()?;
        let mut step = |p: ExportProgress| {
            handle.progress(
                "page",
                u64::from(p.done_rows),
                Some(u64::from(p.total_rows)),
            );
            listener(p) && !stopped()
        };
        write(staging.main(), &mut step)?;
        if let Some((review, companion)) = manifest {
            crate::print_delivery::write_manifest(
                review,
                path,
                staging.main(),
                &companion,
                &stopped,
            )?;
        }
        let publication = staging.publish_issued(stopped, |outputs, recovery, issued| {
            hazards.before_issue()?;
            publication::issue_export(agent, Some(&handle), outputs, recovery, issued)
        });
        let result = publication::export_publication_result(&publication, agent, Some(&handle))
            .map(|()| done(&handle));
        published = Some(publication);
        result
    })();
    publication::finish_legacy_export(handle, result, published).map(Started::New)
}

/// GDAL can prioritize an existing PAM over georeferencing embedded in the
/// new TIFF or infer a transform and CRS for a plain PNG. Keep that metadata
/// untouched unless the export explicitly includes its replacement.
pub(super) fn ensure_no_pam_destination(path: &Path) -> Result<(), SessionError> {
    let sidecar = path.with_added_extension("aux.xml");
    if sidecar.try_exists().map_err(|error| SessionError::Write {
        path: sidecar.clone(),
        error,
    })? {
        return Err(refuse(
            "/path",
            format!(
                "An existing GDAL auxiliary metadata file could change how GIS reads this image: {}. Choose another filename or move that metadata file first.",
                sidecar.display()
            ),
        ));
    }
    Ok(())
}

/// Replacing just the pixels of a previously georeferenced PNG could silently
/// assign a different page the old affine. Keep the files intact. A same-stem
/// PRJ, which may be another dataset's SRS, is insufficient evidence of this.
pub(super) fn ensure_plain_png_destination(path: &Path) -> Result<(), SessionError> {
    ensure_no_pam_destination(path)?;
    for extension in ["pgw", "pngw", "wld", "PGW", "PNGW", "WLD"] {
        let sidecar = path.with_extension(extension);
        if sidecar.try_exists().map_err(|error| SessionError::Write {
            path: sidecar.clone(),
            error,
        })? {
            return Err(refuse(
                "/path",
                format!(
                    "Plain PNG would retain the existing world file {}. Choose another filename or move that world file first.",
                    sidecar.display()
                ),
            ));
        }
    }
    Ok(())
}

pub mod frame_raster;
mod pages;
#[cfg(test)]
mod pages_tests;
mod pdf;
#[cfg(test)]
mod pdfx_tests;
mod terrain;
#[cfg(test)]
mod tests;

pub use pages::{ExportedPage, PagesExport, PagesExportJob, PagesExportOptions};
pub use terrain::PAGE_TERRAIN_DPI;
pub(crate) use terrain::{ComparisonTerrain, MAX_FRAME_TERRAIN_PIXELS};

mod page_range;
