//! Embedded native terrain and editable page artwork in physical points.
use super::export::{self, Format, PageOptions, Writer};
use super::*;
use crate::{FindingCode, FindingSeverity, FindingTarget, PreflightReport, PreflightScope};
use carto_core::print_preset::{PageExportFormat, PresetSvgUnit};
use carto_render::{
    RenderError,
    svg::{SvgOptions, SvgPlateSource, SvgUnit, write_svg_plates},
};
use std::io::{BufWriter, Write};

#[cfg(test)]
mod tests;

pub(super) const MAX_BYTES: u64 = 512 << 20;
const DISCLOSURE: &str = "SVG embeds one 300 ppi raster per terrain frame. Local effects may be rasterized or vary by editor. Fonts are not embedded. Editable text may substitute fonts and outlines cannot be edited as text.";

pub type TerrainSvgSnapshot = export::Snapshot<TerrainSvgReport>;
pub type PreparedTerrainSvg = export::Prepared<TerrainSvgReport>;
pub type IssuedTerrainSvg = export::Issued<TerrainSvgReport>;

#[derive(Clone, Debug, Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TerrainSvgOptions {
    pub draft: bool,
    pub transparent: bool,
    pub replace: bool,
    pub review: Option<PreflightReport>,
    #[serde(default)]
    pub outline_text: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct TerrainSvgReport {
    pub job_id: String,
    pub usage: TerrainProofUsage,
    pub bytes: u64,
    pub sha256: String,
    pub draft: bool,
    pub transparent: bool,
    pub profile: String,
    pub outline_text: bool,
}

// Attach a format-specific informational row, never an acceptance. A
// different format's bare report cannot satisfy the exact findings check.
pub(super) fn note(mut report: PreflightReport) -> Result<PreflightReport, SessionError> {
    let PreflightScope::Page { page_id } = report.request.scope else {
        return Err(fail("Review one page for SVG export."));
    };
    report.push(
        FindingCode::Image,
        FindingSeverity::Note,
        FindingTarget::Page { page_id },
        serde_json::json!({
            "reason": "terrain_embedded_svg",
            "unit": "pt",
            "plate_ppi": 300,
            "message": DISCLOSURE
        }),
        None,
    );
    Ok(report)
}

pub fn terrain_svg_preflight(
    session: &Session,
    page_id: &str,
) -> Result<PreflightReport, SessionError> {
    let page = session.existing_page(page_id)?;
    note(
        session
            .preflight_snapshot()
            .run_delivery(&export::request(page), None)?,
    )
}

pub fn parse_terrain_svg_review(raw: &str) -> Result<PreflightReport, SessionError> {
    if let Ok(report) = serde_json::from_str::<PreflightReport>(raw) {
        if !report
            .findings
            .iter()
            .any(|f| f.evidence["reason"] == "terrain_embedded_svg")
        {
            return Err(fail(
                "Review this page for SVG export before publishing it.",
            ));
        }
        return Ok(report);
    }
    let review = serde_json::from_str::<crate::PrintReview>(raw)
        .map_err(|e| fail(format!("Expected a page SVG report or print review. {e}")))?;
    let preset = &review.settings.preset;
    if preset.format != PageExportFormat::Svg
        || preset.svg_unit != Some(PresetSvgUnit::Pt)
        || preset.dpi.is_some()
        || preset.bleed
        || !matches!(review.preflight.request.scope,PreflightScope::Page{page_id} if review.page_ids==[page_id])
    {
        return Err(fail(
            "Review a single SVG page in points with bleed turned off.",
        ));
    }
    note(review.preflight)
}

pub(super) fn disclose(warnings: &mut Vec<String>, outline_text: bool) {
    warnings.push("Terrain is embedded as one 300 ppi image per frame. Local effects may be rasterized or vary by editor.".into());
    let text = if outline_text {
        "Text outlines are paths. The original wording remains searchable but cannot be edited as text."
    } else {
        "Editable text uses local fonts. Fonts are not embedded and may be substituted."
    };
    warnings.push(text.into());
}

impl Session {
    pub fn snapshot_terrain_svg(
        &self,
        page_id: &str,
        expected_revision: u64,
        options: TerrainSvgOptions,
        control: TerrainReadControl,
    ) -> Result<TerrainSvgSnapshot, SessionError> {
        self.capture_terrain_svg(
            page_id,
            expected_revision,
            options,
            control,
            JobRequest::default(),
        )?
        .into_new()
    }

    pub(crate) fn capture_terrain_svg(
        &self,
        page_id: &str,
        expected_revision: u64,
        options: TerrainSvgOptions,
        control: TerrainReadControl,
        request: JobRequest,
    ) -> Result<Started<TerrainSvgSnapshot>, SessionError> {
        let TerrainSvgOptions {
            draft,
            transparent,
            replace,
            review,
            outline_text,
        } = options;
        self.capture_plate_export(
            page_id,
            expected_revision,
            PageOptions {
                draft,
                transparent,
                replace,
                review,
            },
            control,
            JobSpec::export("page.terrain_proof.export_svg", request)
                .labelled("Export terrain SVG"),
            Writer {
                format: Format::Svg { outline_text },
                receipt: |r, format| TerrainSvgReport {
                    job_id: r.job_id,
                    usage: r.usage,
                    bytes: r.bytes,
                    sha256: r.sha256,
                    draft: r.draft,
                    transparent: r.transparent,
                    profile: r.profile,
                    outline_text: matches!(format, Format::Svg { outline_text: true }),
                },
            },
        )
    }

    pub fn finish_terrain_svg(
        &self,
        pending: PreparedTerrainSvg,
    ) -> Result<IssuedTerrainSvg, SessionError> {
        self.finish_plate_export(pending)
    }
}

pub(super) fn encode(
    context: &PlateContext,
    list: &DisplayList,
    background: Option<Color>,
    outline_text: bool,
    dest: &mut dyn Write,
    mut progress: impl FnMut(u32, u32),
) -> Result<u64, SessionError> {
    let _index = context
        .control
        .reserve_bytes(u64::from(context.usage.frames) * 256)?;
    let plates = context.plates.plate_images()?;
    let total = plates
        .films
        .values()
        .try_fold(0_u32, |sum, film| sum.checked_add(film[1]))
        .ok_or_else(|| fail("Too many SVG image rows. Reduce frame sizes."))?;
    let control = &context.control;
    let mut done = 0_u32;
    const BUFFER: usize = 64 << 10;
    let _buffer = control.reserve_bytes(BUFFER as u64)?;
    let mut out = BufWriter::with_capacity(BUFFER, dest);
    let options = SvgOptions {
        unit: SvgUnit::Pt,
        outline_text,
        ..Default::default()
    };
    let result = write_svg_plates(
        list,
        context.plates.size_pt,
        background,
        &options,
        &mut out,
        SvgPlateSource {
            films: &plates.films,
            control: control.clone(),
            max_bytes: MAX_BYTES,
            read: &mut |id, first, count| {
                let pixels = plates
                    .rows(id, first, count, control)
                    .map_err(|e| RenderError::Build(e.to_string()))?;
                done += count;
                progress(done, total);
                Ok(pixels)
            },
        },
    );
    control.check_cancelled()?;
    let bytes = result?;
    if done != total {
        return Err(fail(
            "The SVG did not embed every terrain row. Check the frame visibility and prepare a fresh proof.",
        ));
    }
    Ok(bytes)
}
