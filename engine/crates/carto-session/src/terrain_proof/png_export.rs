//! Only an export capture can issue a file. A retained screen proof never
//! grants publication, even if its page dimensions happen to be identical.
use super::*;
use crate::{
    AgentDocumentControl, FindingCode, FindingSeverity, PreflightProfile, PreflightReport,
    PreflightRequest, PreflightScope, PreflightSnapshot, publication::PublicationStage,
};
use std::path::Path;

mod output;
#[cfg(test)]
mod tests;

const OPERATION: &str = "page.terrain_proof.export_png";

#[derive(Clone, Debug, Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TerrainPngOptions {
    pub draft: bool,
    pub transparent: bool,
    pub replace: bool,
    pub review: Option<PreflightReport>,
}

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

#[derive(Clone, Debug, Serialize)]
pub struct TerrainPngReport {
    pub job_id: String,
    pub usage: TerrainProofUsage,
    pub bytes: u64,
    pub sha256: String,
    pub draft: bool,
    pub transparent: bool,
    pub profile: String,
}

pub struct TerrainPngSnapshot {
    proof: TerrainProofSnapshot,
    preflight: PreflightSnapshot,
    owner: AgentDocumentControl,
    options: TerrainPngOptions,
}

pub struct PreparedTerrainPng {
    interrupted: fn() -> bool,
    prepared: PreparedTerrainProof,
    owner: AgentDocumentControl,
    stage: PublicationStage,
    report: TerrainPngReport,
    candidate: output::Identity,
}

impl PreparedTerrainPng {
    /// The CLI's preparation watcher has retired by the time we validate
    /// sources and the destination. Sample the live signal again at issue.
    pub fn with_stop_check(mut self, interrupted: fn() -> bool) -> Self {
        self.interrupted = interrupted;
        self
    }
}

pub struct IssuedTerrainPng {
    job: JobHandle,
    stage: PublicationStage,
    report: TerrainPngReport,
    candidate: output::Identity,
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
        // A report from an automated caller cannot stand in for a person's
        // decision to distribute a site or acknowledge a print warning.
        if self.active_agent_run().is_some() {
            return Err(fail(
                "Only the author can approve this export in Studio or the CLI.",
            ));
        }
        let spec = JobSpec::export(OPERATION, request).labelled("Export terrain PNG");
        let capture =
            self.capture_proof_job(page_id, expected_revision, 300, 1024, control.clone(), spec)?;
        Ok(capture.map(|mut proof| {
            let preflight = self.preflight_snapshot().with_terrain_control(control);
            proof.context.basis = preflight.basis();
            TerrainPngSnapshot {
                proof,
                preflight,
                options,
                owner: self.agent_document_control(),
            }
        }))
    }

    /// Check the exact owner and immutable inputs under the engine lock.
    /// The issued mark is serialized with document replacement. After this
    /// point Stop cannot turn an actual rename into a cancellation.
    pub fn finish_terrain_png(
        &self,
        pending: PreparedTerrainPng,
    ) -> Result<IssuedTerrainPng, SessionError> {
        let PreparedTerrainPng {
            interrupted,
            prepared,
            owner,
            stage,
            report,
            candidate,
        } = pending;
        let PreparedTerrainProof { job, mut proof } = prepared;
        let admit = (|| {
            if self.active_agent_run().is_some() || job.cancel_requested() {
                return Err(SessionError::Cancelled);
            }
            proof.context.control.check_cancelled()?;
            proof.context.basis.verify(self)?;
            proof.context.plates.finish(self)?;
            output::validate(stage.destination(), self.package_dir())?;
            candidate.verify(&stage)?;
            self.publish_captured_runtime_state(&owner, None, || {
                proof.context.control.check_cancelled()?;
                if interrupted() || job.cancel_requested() {
                    return Err(SessionError::Cancelled);
                }
                job.mark_external_issued();
                Ok(())
            })
        })();
        match admit {
            Ok(()) => Ok(IssuedTerrainPng {
                job,
                stage,
                report,
                candidate,
            }),
            Err(e) => job.finish(Err(e), vec![], None),
        }
    }
}

fn request(page_id: PageId) -> PreflightRequest {
    PreflightRequest {
        profile: PreflightProfile::Proof,
        scope: PreflightScope::Page { page_id },
        output_intent: None,
        effect_dpi: None,
        include_bleed: false,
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
        .run_delivery(&request(session.existing_page(page_id)?), None)
}

/// The legacy screen-only blocker is discharged only by a successfully
/// completed native plate. No other image or print blocker can be waived.
fn review(
    mut current: PreflightReport,
    options: &TerrainPngOptions,
) -> Result<Vec<String>, SessionError> {
    use FindingCode::*;
    if let Some(row) = current.findings.iter().find(|row| {
        row.severity == FindingSeverity::Error
            && matches!(row.code, TerrainRights | Attribution | TerrainSource)
    }) {
        let reason = row.evidence["message"]
            .as_str()
            .unwrap_or("Source rights or credits could not be verified.");
        return Err(fail(format!(
            "{reason} Draft and Final both need verified sources. Restore a verified source with approved public attribution or remove the affected layer. You can still inspect the private proof."
        )));
    }
    if !options.draft {
        let reviewed = options.review.as_ref().ok_or_else(|| {
            fail("Review this page in Proof preflight and acknowledge each warning before exporting Final.")
        })?;
        if !reviewed.is_current(current.document_id, current.revision)
            || reviewed.request != current.request
            || reviewed.findings != current.findings
        {
            return Err(fail(
                "This page, its sources or the reviewed settings have changed. Run Proof preflight on this page again.",
            ));
        }
        current.retain_acceptances(&reviewed.accepted_warnings)?;
    }
    let mut warnings = Vec::new();
    for row in &current.findings {
        if row.severity == FindingSeverity::Note
            || (row.code == Image && row.evidence["reason"] == "terrain_frame_preview_only")
        {
            continue;
        }
        let code = serde_json::to_value(row.code)?;
        let detail = format!(
            "{} · {}",
            code.as_str().unwrap_or("Preflight"),
            row.evidence["message"]
                .as_str()
                .unwrap_or("Review the page in Preflight.")
        );
        if !options.draft {
            if row.severity == FindingSeverity::Error {
                return Err(fail(format!("Final is blocked. {detail}")));
            }
            if !current
                .accepted_warnings
                .contains(&current.warning_receipt(row)?)
            {
                return Err(fail(format!(
                    "Acknowledge this warning before exporting Final. {detail}"
                )));
            }
        }
        warnings.push(detail);
    }
    Ok(warnings)
}

impl TerrainPngSnapshot {
    pub fn job_id(&self) -> &JobId {
        self.proof.job_id()
    }

    /// Show the rounded trim dimensions before starting any writer.
    pub fn dimensions(&self) -> [u32; 2] {
        let u = &self.proof.context.usage;
        [u.width, u.height]
    }

    /// Expensive reads, solving, CPU compositing, hashing and file sync run
    /// off-lock. The destination is only observed, never written, here.
    pub fn prepare(self, destination: &Path) -> Result<PreparedTerrainPng, SessionError> {
        self.prepare_with(destination, |proof, job, file, options| {
            let control = proof.context.control.clone();
            output::encode(
                proof,
                |lines, total| {
                    if !job.progress("encode", u64::from(lines), Some(u64::from(total))) {
                        control.cancel();
                    }
                },
                file,
                options,
            )
        })
    }

    fn prepare_with(
        self,
        destination: &Path,
        encode: impl FnOnce(
            &mut TerrainPageProof,
            &JobHandle,
            &std::fs::File,
            &TerrainPngOptions,
        ) -> Result<(u64, String), SessionError>,
    ) -> Result<PreparedTerrainPng, SessionError> {
        let Self {
            proof,
            preflight,
            owner,
            options,
        } = self;
        let page = proof.source.page;
        let package = proof.source.shadow.package_dir().map(Path::to_owned);
        let (mut prepared, (stage, warnings)) = proof.prepare_with(|job, control| {
            output::validate(destination, package.as_deref())?;
            let stage = if options.replace {
                PublicationStage::new(destination)?
            } else {
                PublicationStage::new_absent(destination)?
            };
            control.check_cancelled()?;
            job.progress("preflight", 0, Some(1));
            let warnings = review(preflight.run_delivery(&request(page), None)?, &options)?;
            Ok((stage, warnings))
        })?;
        let write = (|| {
            let proof = &mut prepared.proof;
            let job = &prepared.job;
            proof.context.control.check_cancelled()?;
            let file = output::create(&stage, &proof.context.usage)?;
            let (bytes, sha256) = encode(proof, job, &file, &options)?;
            let candidate = output::Identity::seal(&stage, &file, bytes)?;
            proof.context.control.check_cancelled()?;
            let mut usage = proof.usage();
            usage.warnings.extend(warnings);
            let report = TerrainPngReport {
                job_id: job.id().as_str().to_owned(),
                usage,
                bytes,
                sha256,
                draft: options.draft,
                transparent: options.transparent,
                profile: "sRGB".into(),
            };
            Ok((candidate, report))
        })();
        match write {
            Ok((candidate, report)) => Ok(PreparedTerrainPng {
                interrupted: || false,
                prepared,
                owner,
                stage,
                report,
                candidate,
            }),
            Err(error) => prepared.job.finish(Err(error), vec![], None),
        }
    }
}

impl IssuedTerrainPng {
    /// Complete the previously admitted external effect outside the document
    /// lock. The stage checks parent identity and the old destination again.
    pub fn publish(self) -> Result<TerrainPngReport, SessionError> {
        let Self {
            job,
            mut stage,
            report,
            candidate,
        } = self;
        if let Err(error) = candidate
            .verify(&stage)
            .and_then(|_| crate::page_export::ensure_plain_png_destination(stage.destination()))
        {
            return job.finish(Err(error), vec![], None);
        }
        // The owner and job were claimed together at admission. Retain the
        // recovery directory only once an external rename could be attempted.
        stage.mark_issued();
        job.record_external_issued(stage.outputs(), Some(stage.recovery_directory()));
        match stage.publish() {
            Ok(()) => {
                let summary = serde_json::json!({
                    "writer":"terrain-page-png/1","draft":report.draft,
                    "revision":report.usage.revision,"width":report.usage.width,"height":report.usage.height,
                    "bytes":report.bytes,"sha256":report.sha256,
                });
                job.finish(Ok(report), stage.outputs(), Some(summary))
            }
            Err(failure) if failure.published => {
                let message = format!(
                    "PNG publication may have completed. Inspect the destination and retained recovery before retrying. {}",
                    failure.error
                );
                job.finish_unknown(message.clone(), stage.outputs(), failure.recovery_directory);
                Err(fail(message))
            }
            Err(failure) => job.finish(Err(failure.error), stage.outputs(), None),
        }
    }
}
