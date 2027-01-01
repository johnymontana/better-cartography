//! `carto page add|list|set` (#837): the pages of a package, through
//! `Session::add_page`, `page_list` and `set_page`; `carto page export`
//! (#840, #848) writes one to PNG, SVG or PDF through `Session::export_page`,
//! and several into one PDF with `--pages` (#863) through
//! `Session::export_pages`; `--pdfx x4` writes the PDF as PDF/X-4 (#899)
//! through `Session::export_page_pdfx` and `export_pages_pdfx`.
//! Lengths are `<number>(mm|in|pt)`, a bare number meaning points; `--json`
//! prints the engine's JSON exactly (`PageSummary`, as `Engine.page_*` and
//! the `page.*` rows return it).

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use carto_core::art::{PT_PER_IN, PT_PER_MM, PageSize};
use carto_session::{
    FontPolicy, JobRequest, PageExportFormat, PageExportOptions, PagePatch, PageSpec, PageSummary,
    PagesExport, PagesExportOptions, PdfxReport, PdfxRequest, Session, Started, SvgUnit,
};
use clap::{Subcommand, ValueEnum};

use crate::{open_cli_session, save_cli_session};

#[derive(clap::Args, Debug)]
pub(crate) struct TerrainExportArgs {
    package: PathBuf,
    /// Page UUID or one-based page number.
    #[arg(long)]
    page: String,
    #[arg(long)]
    expected_revision: u64,
    /// Print the exact format-specific preflight as JSON without publishing an image.
    #[arg(long, conflicts_with_all = ["out", "replace", "transparent", "final_output", "review", "warnings"])]
    preflight: bool,
    #[arg(long, required_unless_present = "preflight")]
    out: Option<PathBuf>,
    /// Keep transparent pixels instead of compositing onto white.
    #[arg(long)]
    transparent: bool,
    /// Permit atomic replacement of an existing file.
    #[arg(long)]
    replace: bool,
    /// Require a current single-page Proof report and explicit warning receipts.
    #[arg(long = "final", requires = "review")]
    final_output: bool,
    /// JSON from this command's --preflight or a matching preset review.
    #[arg(long, requires = "final_output")]
    review: Option<PathBuf>,
    /// Acknowledge one warning by its 1-based row in that exact report. Repeat for more.
    #[arg(long = "accept-warning", requires = "review", value_delimiter = ',')]
    warnings: Vec<usize>,
}

#[derive(Clone, Copy)]
enum TerrainOutput {
    Png,
    Svg { outline_text: bool },
}

#[derive(Subcommand, Debug)]
pub(crate) enum PageAction {
    /// Stream one 300 ppi sRGB trim sheet to PNG. Draft is visibly marked.
    /// Prints the completed export receipt as JSON.
    TerrainPng(TerrainExportArgs),
    /// Write a physical-size SVG with embedded 300 ppi terrain images and vector artwork.
    /// Fonts are not embedded. Local effects may rasterize or vary by reader.
    TerrainSvg {
        #[command(flatten)]
        options: TerrainExportArgs,
        /// Convert glyphs to paths. Lettering loses text editing but retains searchable wording.
        #[arg(long, conflicts_with = "preflight")]
        outline_text: bool,
    },
    /// Prepare a private draft and inspect one crop. Reports usage and a PNG checksum.
    TerrainProof {
        package: PathBuf,
        #[arg(long)]
        page: String,
        #[arg(long)]
        expected_revision: u64,
        #[arg(long, default_value_t = 300)]
        dpi: u32,
        #[arg(long, default_value_t = 1024)]
        tile_side: u32,
        /// Native x,y,width,height. Default is a fit view of the entire sheet.
        #[arg(long, value_delimiter = ',')]
        crop: Option<Vec<u32>>,
    },
    /// Add a page at the end, as one undo step, and print
    /// `added page <n> <id> “<name>” <W>×<H> mm`.
    Add {
        package: PathBuf,
        /// A preset (A0–A5, Letter, Tabloid, Legal), portrait, or
        /// `<W>x<H>` with units (`200mmx100mm`, `8.5x11in`: a side without
        /// a unit takes the other's).
        #[arg(long)]
        size: String,
        /// The longer side across.
        #[arg(long)]
        landscape: bool,
        /// "Page <n>" when omitted.
        #[arg(long)]
        name: Option<String>,
        /// One length for every side, or `top,right,bottom,left`.
        #[arg(long)]
        margins: Option<String>,
        #[arg(long, value_parser = parse_length)]
        bleed: Option<f64>,
        /// Print the new page's `PageSummary` JSON instead.
        #[arg(long)]
        json: bool,
    },
    /// Duplicate a page, remapping its artwork and frame-scoped edits.
    Duplicate {
        package: PathBuf,
        page: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Move the page (number or UUID) to a 1-based final position.
    Move {
        package: PathBuf,
        page: String,
        #[arg(long)]
        to: usize,
    },
    /// Print the references to a page and its available retarget choices as JSON.
    Dependencies { package: PathBuf, page: String },
    /// Remove a page. External dependencies require an explicit JSON disposition
    /// ({"action":"remove"} or {"action":"retarget","targets":{"assignment_key":"new_uuid"}}).
    Remove {
        package: PathBuf,
        page: String,
        #[arg(long)]
        disposition: Option<String>,
    },
    /// The pages in page order, one line each:
    /// `<n> <id> <name> <W>×<H> mm margins <t>,<r>,<b>,<l> mm bleed <b> mm <k> items`.
    List {
        package: PathBuf,
        /// Print the `PageSummary` array as JSON instead.
        #[arg(long)]
        json: bool,
    },
    /// Change a page's name, size, margins or bleed, as one undo step; its
    /// artwork stays where it is.
    Set {
        package: PathBuf,
        /// A 1-based page number or a page id.
        page: String,
        #[arg(long)]
        name: Option<String>,
        /// A preset or `<W>x<H>`, as `page add` takes it.
        #[arg(long)]
        size: Option<String>,
        /// The longer side across: of `--size`, or of the page's size.
        #[arg(long)]
        landscape: bool,
        #[arg(long)]
        margins: Option<String>,
        #[arg(long, value_parser = parse_length)]
        bleed: Option<f64>,
    },
    /// Export a page's artwork to PNG, SVG or PDF (by `--out`'s extension)
    /// at its physical size, as an `export.page.run` job: a PNG of
    /// round(size × dpi / 72) pixels with the DPI in pHYs, an SVG whose
    /// viewBox is in points and whose width and height are in mm (or pt),
    /// or a one-page vector PDF in points with MediaBox, BleedBox and
    /// TrimBox whose text is in embedded subset fonts and can be copied,
    /// or with `--fonts outline` filled glyph outlines and no font (#862),
    /// images at their own pixel size, gradients as shadings, patterns as
    /// tiling patterns and one optional content layer per map frame layer
    /// (a font that forbids embedding is refused unless outlined, naming
    /// it).
    /// Prints `wrote <path> (<W>×<H> px at <dpi> dpi, <w>×<h> mm)`, or
    /// `(<w>×<h> mm)` for an SVG or a PDF, then `warning: <text>` on stderr for
    /// each thing drawn other than as asked (a font that is not installed,
    /// set in the fallback face; a map frame layer not drawn as asked).
    /// With `--pages`, several pages go into one PDF, an `export.pages.run`
    /// job, each page its own size: it prints `wrote <path> (<n> pages)`
    /// and a line `page <n> <name> <w>×<h> mm <k> layers` for each page.
    /// With `--pdfx x4` the PDF is PDF/X-4 (#899) for the output intent
    /// `--output-intent` names, or the document's working CMYK profile, and
    /// the line ends `as PDF/X-4 for “<condition>” (<profile>)`.
    /// Nothing is written when it fails.
    Export {
        package: PathBuf,
        /// A 1-based page number or a page id.
        #[arg(long, conflicts_with = "pages", required_unless_present_any = ["pages", "frame", "preset"])]
        page: Option<String>,
        /// Export this frame alone, in its box axes, excluding the page and its other artwork.
        #[arg(long, conflicts_with = "pages")]
        frame: Option<String>,
        /// Add the pixel-centre world file and .prj to a PNG or GeoTIFF. A complete page needs exactly one frame.
        #[arg(long, conflicts_with = "pages")]
        world_file: bool,
        /// Several pages into one PDF: `all`, or 1-based page numbers and
        /// ranges, or page ids, separated by commas (`1-2`, `3,1`), in the
        /// file's order. `--out` must be a `.pdf`.
        #[arg(long)]
        pages: Option<String>,
        /// Use the reviewed settings and pages in this named preset.
        #[arg(long, conflicts_with_all = ["pages", "page", "dpi", "bleed", "fonts", "pdfx", "output_intent", "svg_unit", "frame", "world_file"])]
        preset: Option<String>,
        /// A review returned by page preset review, with individually accepted warnings.
        #[arg(long, requires = "preset")]
        review: Option<PathBuf>,
        /// The file to write: `.png`, `.svg` or `.pdf`.
        #[arg(long, short)]
        out: PathBuf,
        /// Resolution in dots per inch for PNG, GeoTIFF or localized PDF effects.
        /// PNG defaults to 150 and PDF effects to 300. SVG uses its physical size.
        #[arg(long)]
        dpi: Option<f64>,
        /// Export the media box: the trim box grown by the page's bleed.
        #[arg(long)]
        bleed: bool,
        /// SVG: the unit of the file's width and height.
        #[arg(long, value_enum, default_value_t = SvgSizeUnit::Mm)]
        svg_unit: SvgSizeUnit,
        /// PDF: write PDF/X-4 (`x4`, ISO 15930-7:2010) with the output
        /// intent's ICC profile embedded; a plain PDF by default. Refused,
        /// writing nothing, without an output intent that is a press's
        /// ('prtr') CMYK or RGB profile, or when a spot ink or DeviceCMYK
        /// meets an RGB output intent.
        #[arg(long, value_enum)]
        pdfx: Option<PdfxLevel>,
        /// With `--pdfx x4`: the output intent's profile, `asset:<name>.icc`
        /// (add it with `carto asset add`); the document's working CMYK
        /// profile by default.
        #[arg(long, requires = "pdfx")]
        output_intent: Option<String>,
        /// PDF: what the text's fonts become (#862): `embed` subsets of
        /// them (the default), `outline` every glyph as a filled path (no
        /// font in the file; a font that forbids embedding exports), or
        /// `refuse` text whose family is not installed or with characters
        /// no font has.
        #[arg(long, value_enum)]
        fonts: Option<FontsPolicy>,
        /// The job's idempotency key (#497): a second export with the key
        /// writes nothing and prints the existing job.
        #[arg(long)]
        idempotency_key: Option<String>,
        /// Print the `PageExport` JSON instead.
        #[arg(long)]
        json: bool,
    },
    /// Inspect, review, and store document export presets.
    #[command(subcommand)]
    Preset(crate::print_delivery::PresetAction),
    /// Attribution blocks (#884): the credits of the sources on the page.
    #[command(subcommand)]
    Attribution(crate::page_attribution::AttributionAction),
}

/// The PDF/X standard of `page export --pdfx`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub(crate) enum PdfxLevel {
    /// A plain PDF.
    None,
    /// PDF/X-4 (ISO 15930-7:2010).
    X4,
}

/// ` as PDF/X-4 for “<condition>” (<profile>)` after a PDF/X export.
fn pdfx_note(pdfx: Option<&PdfxReport>) -> String {
    pdfx.map(|p| {
        format!(
            " as {} for “{}” ({})",
            p.version, p.output_condition, p.output_intent
        )
    })
    .unwrap_or_default()
}

/// `page export --fonts`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub(crate) enum FontsPolicy {
    Embed,
    Outline,
    Refuse,
}

/// The engine's policy for `--fonts` (embed when absent).
fn font_policy(fonts: Option<FontsPolicy>) -> FontPolicy {
    match fonts {
        None | Some(FontsPolicy::Embed) => FontPolicy::Embed,
        Some(FontsPolicy::Outline) => FontPolicy::OutlineAll,
        Some(FontsPolicy::Refuse) => FontPolicy::Refuse,
    }
}

/// The unit of a page SVG's `width` and `height`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub(crate) enum SvgSizeUnit {
    Mm,
    Pt,
}

/// A length in points: `20mm`, `1.5in`, `12pt` or a bare number of points.
/// The unit is case-insensitive (`50MM`, `1IN`).
pub(crate) fn parse_length(text: &str) -> Result<f64, String> {
    let text = text.trim();
    let lower = text.to_ascii_lowercase();
    let (number, scale) = if let Some(n) = lower.strip_suffix("mm") {
        (n, PT_PER_MM)
    } else if let Some(n) = lower.strip_suffix("in") {
        (n, PT_PER_IN)
    } else if let Some(n) = lower.strip_suffix("pt") {
        (n, 1.0)
    } else {
        (lower.as_str(), 1.0)
    };
    let value: f64 = number
        .trim()
        .parse()
        .map_err(|_| format!("{text:?} is not a length: a number with mm, in or pt"))?;
    if !value.is_finite() {
        return Err(format!("{text:?} is not a finite length"));
    }
    Ok(value * scale)
}

/// Two lengths, `x,y` or `w,h`, in points.
pub(crate) fn parse_length_pair(text: &str) -> Result<[f64; 2], String> {
    match text.split(',').collect::<Vec<_>>().as_slice() {
        [a, b] => Ok([parse_length(a)?, parse_length(b)?]),
        _ => Err(format!("{text:?} is not two lengths separated by a comma")),
    }
}

/// One length for every side, or four: `top,right,bottom,left`.
fn parse_margins(text: &str) -> Result<[f64; 4]> {
    let parts = text
        .split(',')
        .map(parse_length)
        .collect::<Result<Vec<_>, _>>()
        .map_err(anyhow::Error::msg)?;
    match parts.as_slice() {
        [all] => Ok([*all; 4]),
        [top, right, bottom, left] => Ok([*top, *right, *bottom, *left]),
        _ => bail!("--margins takes one length or four (top,right,bottom,left)"),
    }
}

/// A preset name or `<W>x<H>`, in points; a side without a unit takes the
/// other side's.
fn parse_size(text: &str) -> Result<[f64; 2]> {
    if let Some(preset) = PageSize::from_name(text) {
        return Ok(preset.size_pt(false));
    }
    let lower = text.trim().to_ascii_lowercase();
    let Some((w, h)) = lower.split_once(['x', '×']) else {
        bail!(
            "--size {text:?} is not a preset ({}) or <W>x<H>",
            PageSize::ALL.map(PageSize::name).join(", ")
        );
    };
    let unit = |s: &str| {
        ["mm", "in", "pt"]
            .into_iter()
            .find(|u| s.trim().ends_with(u))
    };
    let (w, h) = match (unit(w), unit(h)) {
        (None, Some(u)) => (format!("{w}{u}"), h.to_string()),
        (Some(u), None) => (w.to_string(), format!("{h}{u}")),
        _ => (w.to_string(), h.to_string()),
    };
    Ok([
        parse_length(&w).map_err(anyhow::Error::msg)?,
        parse_length(&h).map_err(anyhow::Error::msg)?,
    ])
}

/// `[w, h]` with the longer side across.
fn landscape([w, h]: [f64; 2]) -> [f64; 2] {
    if h > w { [h, w] } else { [w, h] }
}

/// A 1-based page number or a page id, as the page's id
/// ([`Session::resolve_page`]).
pub(crate) fn resolve_page(s: &Session, page: &str) -> Result<String> {
    s.resolve_page(page).map_err(anyhow::Error::from)
}

/// `--pages`: `None` for `all`, otherwise the ids of the pages named by
/// 1-based numbers, ranges (`1-3`, `1–3`, either way round) and ids,
/// separated by commas, in that order ([`Session::resolve_page_range`]).
pub(crate) fn resolve_pages(s: &Session, pages: &str) -> Result<Option<Vec<String>>> {
    s.resolve_page_range(pages).map_err(anyhow::Error::from)
}

/// What `page export --pages` prints: the `PagesExport` JSON, or
/// `wrote <path> (<n> pages)` and a line a page.
fn print_pages_export(done: &PagesExport, json: bool) -> Result<()> {
    for warning in &done.warnings {
        eprintln!("warning: {warning}");
    }
    if json {
        println!("{}", serde_json::to_string(done)?);
        return Ok(());
    }
    println!(
        "wrote {} ({} page{}){}",
        done.file.display(),
        done.pages.len(),
        if done.pages.len() == 1 { "" } else { "s" },
        pdfx_note(done.pdfx.as_ref()),
    );
    for (i, page) in done.pages.iter().enumerate() {
        println!(
            "page {} {} {}×{} mm {} layers",
            i + 1,
            page.name,
            mm(page.size_pt[0]),
            mm(page.size_pt[1]),
            page.layers.len()
        );
    }
    Ok(())
}

/// Millimetres from points, to 0.01 mm, without trailing zeros.
pub(crate) fn mm(pt: f64) -> String {
    let text = format!("{:.2}", pt / PT_PER_MM);
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" {
        "0".into()
    } else {
        text.into()
    }
}

fn page_line(p: &PageSummary) -> String {
    let [t, r, b, l] = p.margins_pt.map(mm);
    format!(
        "{} {} {} {}×{} mm margins {t},{r},{b},{l} mm bleed {} mm {} items",
        p.index + 1,
        p.id,
        p.name,
        mm(p.size_pt[0]),
        mm(p.size_pt[1]),
        mm(p.bleed_pt),
        p.item_count
    )
}

impl TerrainExportArgs {
    fn run(self, output: TerrainOutput) -> Result<()> {
        use carto_session::terrain_proof as proof;
        let s = open_cli_session(&self.package)?;
        let id = resolve_page(&s, &self.page)?;
        if self.preflight {
            let report = match output {
                TerrainOutput::Png => proof::terrain_png_preflight(&s, &id)?,
                TerrainOutput::Svg { .. } => proof::terrain_svg_preflight(&s, &id)?,
            };
            if report.revision != self.expected_revision {
                bail!("The document changed. Review the current revision before exporting.");
            }
            println!("{}", serde_json::to_string_pretty(&report)?);
            return Ok(());
        }
        let out = self.out.context("Choose a destination with --out.")?;
        let _signals = crate::interrupt::SignalGuard::install()?;
        let review = self
            .review
            .as_deref()
            .map(|path| {
                let bytes = crate::print_delivery::read_bytes(path)?;
                terrain_review(&s, output, std::str::from_utf8(&bytes)?, &self.warnings)
            })
            .transpose()?;
        let control = |token| {
            carto_session::terrain::TerrainReadControl::with_cancellation(
                proof::PROOF_MEMORY_BYTES,
                token,
            )
        };
        // Only cancel preparation. Once publication has been issued, report
        // the real outcome even if an interrupt arrives during the rename.
        let json = match output {
            TerrainOutput::Png => {
                let options = proof::TerrainPngOptions {
                    draft: !self.final_output,
                    transparent: self.transparent,
                    replace: self.replace,
                    review,
                };
                let prepared = crate::derived::cancellable(|token| {
                    let snapshot = s.snapshot_terrain_png(
                        &id,
                        self.expected_revision,
                        options,
                        control(token)?,
                    )?;
                    let [width, height] = snapshot.dimensions();
                    eprintln!("{width} × {height} px · 300 ppi · sRGB");
                    Ok(snapshot.prepare(&out)?)
                })?;
                let result = s
                    .finish_terrain_png(prepared.with_stop_check(crate::interrupt::interrupted))?
                    .publish()?;
                serde_json::to_string_pretty(&result)?
            }
            TerrainOutput::Svg { outline_text } => {
                let options = proof::TerrainSvgOptions {
                    draft: !self.final_output,
                    transparent: self.transparent,
                    replace: self.replace,
                    review,
                    outline_text,
                };
                let prepared = crate::derived::cancellable(|token| {
                    let snapshot = s.snapshot_terrain_svg(
                        &id,
                        self.expected_revision,
                        options,
                        control(token)?,
                    )?;
                    let [width, height] = snapshot.dimensions();
                    let text = if outline_text {
                        "outlined lettering"
                    } else {
                        "editable text with local fonts"
                    };
                    eprintln!("SVG · {width} × {height} px at 300 ppi · embedded terrain · {text}");
                    Ok(snapshot.prepare(&out)?)
                })?;
                let result = s
                    .finish_terrain_svg(prepared.with_stop_check(crate::interrupt::interrupted))?
                    .publish()?;
                serde_json::to_string_pretty(&result)?
            }
        };
        println!("{json}");
        Ok(())
    }
}

fn terrain_review(
    s: &Session,
    output: TerrainOutput,
    raw: &str,
    rows: &[usize],
) -> Result<carto_session::PreflightReport> {
    let mut report = match output {
        TerrainOutput::Png => carto_session::terrain_proof::parse_terrain_png_review(raw)?,
        TerrainOutput::Svg { .. } => carto_session::terrain_proof::parse_terrain_svg_review(raw)?,
    };
    if !report.is_current(s.document_id(), s.revision()) {
        bail!("This review is out of date. Run preflight again.");
    }
    for &row in rows {
        let finding = row
            .checked_sub(1)
            .and_then(|i| report.findings.get(i))
            .context("Use a 1-based finding row from this review.")?;
        let receipt = report.warning_receipt(finding)?;
        if !report.accepted_warnings.contains(&receipt) {
            report.accepted_warnings.push(receipt);
        }
    }
    Ok(report)
}

pub(crate) fn run(action: PageAction, events: bool) -> Result<()> {
    match action {
        PageAction::TerrainPng(options) => return options.run(TerrainOutput::Png),
        PageAction::TerrainSvg {
            options,
            outline_text,
        } => return options.run(TerrainOutput::Svg { outline_text }),
        PageAction::TerrainProof {
            package,
            page,
            expected_revision,
            dpi,
            tile_side,
            crop,
        } => {
            let s = open_cli_session(&package)?;
            let id = resolve_page(&s, &page)?;
            let control = carto_session::terrain::TerrainReadControl::new(
                carto_session::terrain_proof::PROOF_MEMORY_BYTES,
            )?;
            let snapshot =
                s.snapshot_terrain_proof(&id, expected_revision, dpi, tile_side, control)?;
            let proof = s.finish_terrain_proof(snapshot.prepare()?)?;
            let region = crop
                .map(|v| {
                    <[u32; 4]>::try_from(v)
                        .map_err(|_| anyhow::anyhow!("Supply --crop x,y,width,height."))
                })
                .transpose()?;
            let receipt = proof.check_crop(&s, region)?;
            println!("{}", serde_json::to_string_pretty(&receipt)?);
        }
        PageAction::Preset(action) => return crate::print_delivery::run(action, events),
        PageAction::Attribution(action) => return crate::page_attribution::run(action, events),
        PageAction::Add {
            package,
            size,
            landscape: turn,
            name,
            margins,
            bleed,
            json,
        } => {
            let mut size_pt = parse_size(&size)?;
            if turn {
                size_pt = landscape(size_pt);
            }
            let mut s = open_cli_session(&package)?;
            let page = s
                .add_page(PageSpec {
                    name,
                    size_pt,
                    margins_pt: margins.as_deref().map(parse_margins).transpose()?,
                    bleed_pt: bleed,
                    index: None,
                })
                .context("adding the page")?;
            save_cli_session(&mut s, &package, events)?;
            if json {
                println!("{}", serde_json::to_string(&page)?);
            } else {
                println!(
                    "added page {} {} “{}” {}×{} mm",
                    page.index + 1,
                    page.id,
                    page.name,
                    mm(page.size_pt[0]),
                    mm(page.size_pt[1])
                );
            }
        }
        PageAction::Duplicate {
            package,
            page,
            name,
            json,
        } => {
            let mut s = open_cli_session(&package)?;
            let id = resolve_page(&s, &page)?;
            let copy = s.duplicate_page(&id, name)?;
            save_cli_session(&mut s, &package, events)?;
            if json {
                println!("{}", serde_json::to_string(&copy)?);
            } else {
                println!("{}", page_line(&copy));
            }
        }
        PageAction::Move { package, page, to } => {
            let mut s = open_cli_session(&package)?;
            let id = resolve_page(&s, &page)?;
            let index = to
                .checked_sub(1)
                .context("the destination page position starts at 1")?;
            if s.move_page(&id, index)? {
                save_cli_session(&mut s, &package, events)?;
            }
            println!("page {id} is at position {to}");
        }
        PageAction::Dependencies { package, page } => {
            let s = open_cli_session(&package)?;
            let id = resolve_page(&s, &page)?;
            println!("{}", serde_json::to_string(&s.page_dependencies(&id)?)?);
        }
        PageAction::Remove {
            package,
            page,
            disposition,
        } => {
            let mut s = open_cli_session(&package)?;
            let id = resolve_page(&s, &page)?;
            let disposition = disposition
                .as_deref()
                .map(serde_json::from_str)
                .transpose()
                .context("invalid page disposition")?;
            s.remove_page_with(&id, disposition)?;
            save_cli_session(&mut s, &package, events)?;
            println!("removed page {id}");
        }
        PageAction::List { package, json } => {
            let s = open_cli_session(&package)?;
            let pages = s.page_list();
            if json {
                println!("{}", serde_json::to_string(&pages)?);
            } else {
                for page in &pages {
                    println!("{}", page_line(page));
                }
            }
        }
        PageAction::Set {
            package,
            page,
            name,
            size,
            landscape: turn,
            margins,
            bleed,
        } => {
            let mut s = open_cli_session(&package)?;
            let id = resolve_page(&s, &page)?;
            let mut size_pt = size.as_deref().map(parse_size).transpose()?;
            if turn {
                let current = s
                    .page_list()
                    .into_iter()
                    .find(|p| p.id.to_string() == id)
                    .map(|p| p.size_pt)
                    .context("the page")?;
                size_pt = Some(landscape(size_pt.unwrap_or(current)));
            }
            let patch = PagePatch {
                name,
                size_pt,
                margins_pt: margins.as_deref().map(parse_margins).transpose()?,
                bleed_pt: bleed,
                guides: None,
            };
            if patch == PagePatch::default() {
                bail!("nothing to change: give --name, --size, --landscape, --margins or --bleed");
            }
            if s.set_page(&id, patch).context("setting up the page")? {
                save_cli_session(&mut s, &package, events)?;
                let page = s.page_list().into_iter().find(|p| p.id.to_string() == id);
                println!("{}", page_line(&page.context("the page")?));
            } else {
                println!("page {page} is unchanged");
            }
        }
        PageAction::Export {
            package,
            page,
            pages,
            frame,
            world_file,
            preset,
            review,
            out,
            dpi,
            bleed,
            svg_unit,
            pdfx,
            output_intent,
            fonts,
            idempotency_key,
            json,
        } => {
            if let Some(name) = preset {
                return crate::print_delivery::export(
                    &package,
                    &name,
                    review.as_deref(),
                    &out,
                    idempotency_key,
                    json,
                );
            }
            let extension = out
                .extension()
                .and_then(|ext| ext.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if world_file || frame.is_some() || matches!(extension.as_str(), "tif" | "tiff") {
                if pages.is_some()
                    || fonts.is_some()
                    || pdfx.is_some()
                    || output_intent.is_some()
                    || svg_unit != SvgSizeUnit::Mm
                {
                    bail!("Georeferenced export accepts one page or frame with raster options.");
                }
                let format = match extension.as_str() {
                    "png" => carto_session::FrameRasterFormat::Png,
                    "tif" | "tiff" => carto_session::FrameRasterFormat::Tiff,
                    _ => bail!(
                        "Choose a .tif, .tiff or .png destination for a georeferenced raster."
                    ),
                };
                let s = open_cli_session(&package)?;
                crate::jobs::print_events(&s, events);
                let page_id = page
                    .as_deref()
                    .map(|id| resolve_page(&s, id))
                    .transpose()?
                    .map(|id| id.parse())
                    .transpose()
                    .context("invalid page ID")?;
                let options = carto_session::FrameRasterOptions {
                    basis: None,
                    page_id,
                    frame_id: frame
                        .as_deref()
                        .map(str::parse)
                        .transpose()
                        .context("invalid frame ID")?,
                    format,
                    dpi: dpi.unwrap_or(PageExportOptions::default().dpi),
                    world_file,
                    include_bleed: bleed,
                };
                let job = s.prepare_frame_raster(&options)?;
                let started = job.run(
                    &s.jobs(),
                    JobRequest {
                        idempotency_key,
                        label: None,
                    },
                    &out,
                    &mut |_| true,
                    &|| false,
                )?;
                let result = match started {
                    Started::New(done) => done,
                    Started::Existing(record) => return crate::jobs::existing_export(&record),
                };
                if json {
                    println!("{}", serde_json::to_string(&result)?);
                } else {
                    let subject = if result.frame_only {
                        "frame only"
                    } else {
                        "page with one frame"
                    };
                    println!(
                        "Wrote {subject} {} × {} pixels in {} to {}",
                        result.width,
                        result.height,
                        result.crs.to_auth_string(),
                        out.display()
                    );
                    println!(
                        "Outer pixel corners (clockwise from top left): {:?}",
                        result.footprint
                    );
                    for warning in result.warnings {
                        eprintln!("warning: {warning}");
                    }
                }
                return Ok(());
            }
            let Some(format) = PageExportFormat::from_path(&out) else {
                bail!("--out {} must end in .png, .svg or .pdf", out.display());
            };
            let pdfx = match pdfx {
                Some(PdfxLevel::X4) => Some(PdfxRequest {
                    output_intent,
                    ..PdfxRequest::x4()
                }),
                Some(PdfxLevel::None) | None if output_intent.is_some() => {
                    bail!("--output-intent is the output intent of a PDF/X export: give --pdfx x4")
                }
                Some(PdfxLevel::None) | None => None,
            };
            if format == PageExportFormat::Svg && dpi.is_some() {
                bail!(
                    "--dpi sets PNG resolution or PDF effect resolution; SVG uses its physical size"
                );
            }
            if format != PageExportFormat::Pdf && fonts.is_some() {
                bail!("--fonts applies to a PDF; a PNG or an SVG draws the glyphs");
            }
            if let Some(pages) = pages {
                if format != PageExportFormat::Pdf {
                    bail!(
                        "--pages exports several pages into one PDF: --out {} must end in .pdf; \
                         export a PNG or an SVG one page at a time with --page",
                        out.display()
                    );
                }
                let s = open_cli_session(&package)?;
                crate::jobs::print_events(&s, events);
                let ids = resolve_pages(&s, &pages)?;
                let request = JobRequest {
                    idempotency_key,
                    label: None,
                };
                let options = PagesExportOptions {
                    effect_dpi: dpi.unwrap_or(PagesExportOptions::default().effect_dpi),
                    include_bleed: bleed,
                    fonts: font_policy(fonts),
                };
                let started = match &pdfx {
                    Some(pdfx) => s.export_pages_pdfx(
                        ids.as_deref(),
                        &out,
                        &options,
                        pdfx,
                        request,
                        &mut |_| true,
                    ),
                    None => s.export_pages(ids.as_deref(), &out, &options, request, &mut |_| true),
                };
                let done = match started.context("exporting the pages")? {
                    Started::New(done) => done,
                    Started::Existing(record) => return crate::jobs::existing_export(&record),
                };
                print_pages_export(&done, json)?;
                return Ok(());
            }
            let page = page.context("give --page or --pages")?;
            let s = open_cli_session(&package)?;
            crate::jobs::print_events(&s, events);
            let id = resolve_page(&s, &page)?;
            let options = PageExportOptions {
                format,
                dpi: dpi.unwrap_or(if format == PageExportFormat::Pdf {
                    PagesExportOptions::default().effect_dpi
                } else {
                    PageExportOptions::default().dpi
                }),
                include_bleed: bleed,
                svg_unit: match svg_unit {
                    SvgSizeUnit::Mm => SvgUnit::Mm,
                    SvgSizeUnit::Pt => SvgUnit::Pt,
                },
                fonts: font_policy(fonts),
            };
            let request = JobRequest {
                idempotency_key,
                label: None,
            };
            let started = match &pdfx {
                Some(pdfx) => s.export_page_pdfx(&id, &out, &options, pdfx, request, &mut |_| true),
                None => s.export_page(&id, &out, &options, request, &mut |_| true),
            };
            let done = match started.context("exporting the page")? {
                Started::New(done) => done,
                Started::Existing(record) => return crate::jobs::existing_export(&record),
            };
            // Fonts set in the fallback face (#845) and map frame layers
            // not drawn as asked (#844).
            for warning in &done.warnings {
                eprintln!("warning: {warning}");
            }
            if json {
                println!("{}", serde_json::to_string(&done)?);
            } else {
                let size = format!("{}×{} mm", mm(done.size_pt[0]), mm(done.size_pt[1]));
                match (done.width_px, done.height_px) {
                    (Some(w), Some(h)) => println!(
                        "wrote {} ({w}×{h} px at {} dpi, {size})",
                        out.display(),
                        options.dpi
                    ),
                    _ => println!(
                        "wrote {} ({size}){}",
                        out.display(),
                        pdfx_note(done.pdfx.as_ref())
                    ),
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terrain_png_requires_a_destination_or_preflight_and_final_requires_review() {
        use clap::Parser;
        let parse = |tail: &[&str]| {
            crate::Cli::try_parse_from(
                [
                    "carto",
                    "page",
                    "terrain-png",
                    "map.bcarto",
                    "--page",
                    "2",
                    "--expected-revision",
                    "7",
                ]
                .into_iter()
                .chain(tail.iter().copied()),
            )
        };
        assert!(parse(&[]).is_err());
        assert!(parse(&["--preflight"]).is_ok());
        assert!(parse(&["--preflight", "--out", "a.png"]).is_err());
        assert!(parse(&["--out", "a.png", "--final"]).is_err());
        assert!(parse(&["--out", "a.png", "--review", "p.json"]).is_err());
        assert!(parse(&["--out", "a.png", "--accept-warning", "2"]).is_err());
        let draft = parse(&["--out", "a.png"]).unwrap();
        assert!(matches!(
            draft.command,
            crate::Command::Page {
                action: PageAction::TerrainPng(TerrainExportArgs {
                    transparent: false,
                    replace: false,
                    final_output: false,
                    review: None,
                    ..
                })
            }
        ));
        let reviewed = parse(&[
            "--out",
            "a.png",
            "--final",
            "--review",
            "p.json",
            "--transparent",
            "--replace",
            "--accept-warning",
            "1,3",
            "--accept-warning",
            "4",
        ])
        .unwrap();
        let crate::Command::Page {
            action:
                PageAction::TerrainPng(TerrainExportArgs {
                    transparent: true,
                    replace: true,
                    final_output: true,
                    warnings,
                    ..
                }),
        } = reviewed.command
        else {
            panic!("expected transparent Final with replacement");
        };
        assert_eq!(warnings, [1, 3, 4]);
    }

    #[test]
    fn terrain_svg_keeps_editable_text_by_default_and_takes_an_explicit_outline_choice() {
        use clap::Parser;
        let parse = |tail: &[&str]| {
            crate::Cli::try_parse_from(
                [
                    "carto",
                    "page",
                    "terrain-svg",
                    "map.bcarto",
                    "--page",
                    "2",
                    "--expected-revision",
                    "7",
                ]
                .into_iter()
                .chain(tail.iter().copied()),
            )
        };
        assert!(parse(&["--preflight"]).is_ok());
        assert!(parse(&["--preflight", "--outline-text"]).is_err());
        assert!(parse(&["--out", "a.svg", "--final"]).is_err());
        for (args, expected) in [
            (&["--out", "a.svg"][..], false),
            (&["--out", "a.svg", "--outline-text"][..], true),
        ] {
            let crate::Command::Page {
                action:
                    PageAction::TerrainSvg {
                        options,
                        outline_text,
                    },
            } = parse(args).unwrap().command
            else {
                panic!("expected terrain-svg")
            };
            assert_eq!(outline_text, expected);
            assert!(!options.final_output && !options.replace && !options.transparent);
        }
    }

    #[test]
    fn terrain_svg_preflight_accepts_the_matching_native_wrapper() {
        use carto_core::print_preset::{ExportPreset, PresetPages, PresetSvgUnit};
        let mut s = Session::new("SVG review");
        let page = s
            .add_page(PageSpec {
                name: None,
                size_pt: [144., 144.],
                margins_pt: None,
                bleed_pt: None,
                index: None,
            })
            .unwrap();
        let preset = ExportPreset {
            format: carto_core::print_preset::PageExportFormat::Svg,
            pages: PresetPages::Selected {
                page_ids: vec![page.id],
            },
            profile: None,
            pdfx: None,
            bleed: false,
            dpi: None,
            fonts: None,
            svg_unit: Some(PresetSvgUnit::Pt),
        };
        let inspected = s
            .capture_print_inspection("", Some(preset))
            .unwrap()
            .inspect()
            .unwrap();
        let wrapped =
            serde_json::to_string(&s.finish_print_inspection(inspected).unwrap()).unwrap();
        let bare =
            carto_session::terrain_proof::terrain_svg_preflight(&s, &page.id.to_string()).unwrap();
        let output = TerrainOutput::Svg {
            outline_text: false,
        };
        assert_eq!(terrain_review(&s, output, &wrapped, &[]).unwrap(), bare);
        assert_eq!(
            terrain_review(&s, output, &serde_json::to_string(&bare).unwrap(), &[]).unwrap(),
            bare
        );
    }

    #[test]
    fn terrain_png_acknowledges_only_the_selected_warning_in_a_current_report() {
        use carto_session::{FindingCode, FindingSeverity, FindingTarget, PreflightFinding};
        let mut s = Session::new("Review");
        let page = s
            .add_page(PageSpec {
                name: None,
                size_pt: [144., 144.],
                margins_pt: None,
                bleed_pt: None,
                index: None,
            })
            .unwrap();
        let mut preset = carto_core::print_preset::ExportPreset::templates()
            .remove("PNG proof")
            .unwrap();
        preset.dpi = Some(300.);
        let inspected = s
            .capture_print_inspection("", Some(preset))
            .unwrap()
            .inspect()
            .unwrap();
        let mut review = s.finish_print_inspection(inspected).unwrap();
        let direct =
            carto_session::terrain_proof::terrain_png_preflight(&s, &page.id.to_string()).unwrap();
        assert_eq!(review.preflight, direct);
        let finding = |severity, value| PreflightFinding {
            code: FindingCode::TerrainPpi,
            severity,
            target: FindingTarget::Page { page_id: page.id },
            evidence: serde_json::json!({"source_ppi": value}),
            remedies: vec![],
        };
        review.preflight.findings = vec![
            finding(FindingSeverity::Warning, 95),
            finding(FindingSeverity::Warning, 140),
            finding(FindingSeverity::Error, 0),
        ];
        let raw = serde_json::to_string(&review.preflight).unwrap();
        let wrapper = serde_json::to_string(&review).unwrap();
        let svg = TerrainOutput::Svg {
            outline_text: false,
        };
        assert!(terrain_review(&s, svg, &wrapper, &[]).is_err());
        let receipt = review
            .preflight
            .warning_receipt(&review.preflight.findings[1])
            .unwrap();
        for text in [&raw, &wrapper] {
            assert!(
                terrain_review(&s, TerrainOutput::Png, text, &[])
                    .unwrap()
                    .accepted_warnings
                    .is_empty()
            );
            let chosen = terrain_review(&s, TerrainOutput::Png, text, &[2, 2]).unwrap();
            assert_eq!(chosen.accepted_warnings, std::slice::from_ref(&receipt));
            for row in [0, 3, 4] {
                assert!(terrain_review(&s, TerrainOutput::Png, text, &[row]).is_err());
            }
        }
        review.preflight.revision += 1;
        assert!(
            terrain_review(
                &s,
                TerrainOutput::Png,
                &serde_json::to_string(&review).unwrap(),
                &[1]
            )
            .is_err()
        );
    }

    #[test]
    fn lengths_read_mm_inches_points_and_bare_numbers() {
        assert!((parse_length("20mm").unwrap() - 56.692_913_385_826_77).abs() < 1e-12);
        assert_eq!(parse_length("1.5in"), Ok(108.0));
        assert_eq!(parse_length("12pt"), Ok(12.0));
        assert_eq!(parse_length("1IN"), Ok(72.0));
        assert_eq!(parse_length("12Pt"), Ok(12.0));
        assert_eq!(parse_length("10MM"), parse_length("10mm"));
        assert_eq!(parse_length_pair("50MM,1IN"), Ok([50.0 * PT_PER_MM, 72.0]));
        assert_eq!(parse_length(" 7 "), Ok(7.0));
        assert_eq!(parse_length("-3mm").map(|v| v < 0.0), Ok(true));
        for bad in ["", "mm", "2cm", "NaN", "inf", "1e999pt"] {
            assert!(parse_length(bad).is_err(), "{bad}");
        }
        assert_eq!(parse_length_pair("1in,2pt"), Ok([72.0, 2.0]));
        assert!(parse_length_pair("1,2,3").is_err());
        assert_eq!(parse_margins("1in").unwrap(), [72.0; 4]);
        assert_eq!(parse_margins("1,2,3,4").unwrap(), [1.0, 2.0, 3.0, 4.0]);
        assert!(parse_margins("1,2").is_err());
    }

    #[test]
    fn sizes_are_presets_or_width_by_height() {
        assert_eq!(parse_size("a4").unwrap(), PageSize::A4.size_pt(false));
        assert_eq!(parse_size("Letter").unwrap(), [612.0, 792.0]);
        assert_eq!(parse_size("8.5x11in").unwrap(), [612.0, 792.0]);
        assert_eq!(parse_size("8.5in×11").unwrap(), [612.0, 792.0]);
        assert_eq!(parse_size("100x200").unwrap(), [100.0, 200.0]);
        assert_eq!(parse_size("1inx72pt").unwrap(), [72.0, 72.0]);
        assert!(parse_size("A9").is_err());
        assert_eq!(landscape([1.0, 2.0]), [2.0, 1.0]);
        assert_eq!(landscape([2.0, 1.0]), [2.0, 1.0]);
        assert_eq!(mm(PageSize::A4.size_pt(false)[0]), "210");
        assert_eq!(mm(PT_PER_MM * 20.5), "20.5");
        assert_eq!(mm(0.0), "0");
    }

    #[test]
    fn pages_resolve_by_number_or_id() {
        let mut s = Session::new("Pages");
        let first = s
            .add_page(PageSpec {
                name: None,
                size_pt: [100.0, 100.0],
                margins_pt: None,
                bleed_pt: None,
                index: None,
            })
            .unwrap();
        let id = first.id.to_string();
        assert_eq!(resolve_page(&s, "1").unwrap(), id);
        assert_eq!(resolve_page(&s, &id).unwrap(), id);
        assert!(resolve_page(&s, "0").is_err());
        assert!(
            resolve_page(&s, "2")
                .unwrap_err()
                .to_string()
                .contains("1 page(s)")
        );
        assert!(resolve_page(&s, "Page 1").is_err());
        assert_eq!(
            page_line(&first),
            format!("1 {id} Page 1 35.28×35.28 mm margins 0,0,0,0 mm bleed 0 mm 0 items")
        );
    }
}
