//! The PNG writer is the flattened, 300 ppi trim-only terrain proof.
use super::export::{self, Format, Writer};
use super::*;
use crate::PreflightReport;
#[cfg(test)]
pub(super) mod tests;
pub use export::{PageOptions as TerrainPngOptions, PageReport as TerrainPngReport};
pub type TerrainPngSnapshot = export::Snapshot<TerrainPngReport>;
pub type PreparedTerrainPng = export::Prepared<TerrainPngReport>;
pub type IssuedTerrainPng = export::Issued<TerrainPngReport>;

/// Reuse the same page review in the print inspector and CLI. Shape alone
/// grants no approval. A fresh engine preflight verifies every receipt.
pub fn parse_terrain_png_review(raw: &str) -> Result<PreflightReport, SessionError> {
    if let Ok(report) = serde_json::from_str::<PreflightReport>(raw) {
        return Ok(report);
    }
    let review = serde_json::from_str::<crate::PrintReview>(raw)
        .map_err(|e| fail(format!("Expected a page Proof report or print review. {e}")))?;
    let preset = &review.settings.preset;
    if preset.format != carto_core::print_preset::PageExportFormat::Png
        || preset.dpi != Some(300.)
        || preset.bleed
    {
        return Err(fail("Review the 300 ppi PNG preset with bleed turned off."));
    }
    Ok(review.preflight)
}

impl Session {
    pub fn snapshot_terrain_png(
        &self,
        page_id: &str,
        expected_revision: u64,
        options: TerrainPngOptions,
        control: TerrainReadControl,
    ) -> Result<TerrainPngSnapshot, SessionError> {
        self.capture_terrain_png(
            page_id,
            expected_revision,
            options,
            control,
            JobRequest::default(),
        )?
        .into_new()
    }

    pub(crate) fn capture_terrain_png(
        &self,
        page_id: &str,
        expected_revision: u64,
        options: TerrainPngOptions,
        control: TerrainReadControl,
        request: JobRequest,
    ) -> Result<Started<TerrainPngSnapshot>, SessionError> {
        self.capture_plate_export(
            page_id,
            expected_revision,
            options,
            control,
            JobSpec::export("page.terrain_proof.export_png", request)
                .labelled("Export terrain PNG"),
            Writer {
                format: Format::Png,
                receipt: |report, _| report,
            },
        )
    }
    pub fn finish_terrain_png(
        &self,
        pending: PreparedTerrainPng,
    ) -> Result<IssuedTerrainPng, SessionError> {
        self.finish_plate_export(pending)
    }
}

/// PNG is a trim-only sRGB proof. Match the one-page print preset inspector
/// exactly, including its lack of PDF plate and press-bleed checks.
pub fn terrain_png_preflight(
    session: &Session,
    page_id: &str,
) -> Result<PreflightReport, SessionError> {
    session
        .preflight_snapshot()
        .run_delivery(&export::request(session.existing_page(page_id)?), None)
}
