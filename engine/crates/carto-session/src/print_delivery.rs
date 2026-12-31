//! Document-owned delivery settings and a preflight review bound to the exact
//! pages and resources a prepared export will publish (#903).
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use carto_core::art::{ArtId, ArtKind, AttributionScope, PageId};
use carto_core::print_preset::{
    ExportPreset, PresetPages, PresetProfile, PresetSvgUnit, SetExportPreset,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::{
    AttributionDiagnostic, AttributionSource, ExportProgress, FindingCode, FindingSeverity,
    FindingTarget, InvokeRequest, JobRegistry, JobRequest, PageExportFormat, PageExportJob,
    PageExportOptions, PagesExportJob, PagesExportOptions, PdfxRequest, PreflightProfile,
    PreflightReport, PreflightRequest, PreflightScope, PreflightSnapshot, Session, SessionError,
    Started, ValidationProblem,
};

mod resources;
use resources::compiled_resources;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct NamedExportPreset {
    pub name: String,
    pub preset: ExportPreset,
    pub stored: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
pub struct PrintResource {
    pub role: String,
    pub name: String,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DeclaredCreditBlock {
    pub art_id: ArtId,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PageCredits {
    pub page_id: PageId,
    /// Stored visible block content, including authored prefix and suffix.
    /// Preflight separately checks whether the printed block is clipped.
    pub declared_blocks: Vec<DeclaredCreditBlock>,
    pub sources: Vec<AttributionSource>,
    pub diagnostics: Vec<AttributionDiagnostic>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PrintReview {
    pub settings: NamedExportPreset,
    pub page_ids: Vec<PageId>,
    pub preflight: PreflightReport,
    /// Exact finding identity for native row acknowledgements, in display order.
    pub warning_evidence_sha256: Vec<Option<String>>,
    pub resources: Vec<PrintResource>,
    pub attribution: Vec<PageCredits>,
}

impl PrintReview {
    /// Recreate an acknowledgement from the identified finding's current evidence.
    pub fn accept(&mut self, row: u32) -> Result<(), SessionError> {
        let report = &mut self.preflight;
        let f = report
            .findings
            .get(row as usize)
            .ok_or_else(|| invalid("finding", "The finding is no longer in this review."))?;
        let receipt = report.warning_receipt(f)?;
        if !report.accepted_warnings.contains(&receipt) {
            report.accepted_warnings.push(receipt);
        }
        Ok(())
    }

    fn check_findings(&self) -> Result<(), SessionError> {
        let report = &self.preflight;
        if let Some(error) = report
            .findings
            .iter()
            .find(|f| f.severity == FindingSeverity::Error)
        {
            return Err(finding_error(
                error.code,
                "Correct the preflight error before exporting.",
            ));
        }
        let accepted: std::collections::HashSet<_> = report
            .accepted_warnings
            .iter()
            .map(|r| (r.code, r.target, r.evidence_sha256.as_str()))
            .collect();
        for f in report
            .findings
            .iter()
            .filter(|f| f.severity == FindingSeverity::Warning)
        {
            let receipt = report.warning_receipt(f)?;
            if !accepted.contains(&(
                receipt.code,
                receipt.target,
                receipt.evidence_sha256.as_str(),
            )) {
                return Err(finding_error(
                    f.code,
                    "Review and accept this warning before exporting.",
                ));
            }
        }
        Ok(())
    }
}

impl PreflightSnapshot {
    /// Recheck the displayed finding with the preset's delivery settings.
    pub fn print_remedy(
        self,
        review: &PrintReview,
        row: u32,
        choice: u32,
    ) -> Result<InvokeRequest, SessionError> {
        let preset = &review.settings.preset;
        self.run_delivery(&review.preflight.request, preset.pdfx.map(|_| preset.bleed))?
            .reviewed_remedy(&review.preflight, row, choice)
    }
}

fn finding_error(code: FindingCode, why: &str) -> SessionError {
    let name = serde_json::to_value(code).expect("enum has a string representation");
    let code = name.as_str().expect("serialized finding code");
    invalid(code, format!("{code}: {why}"))
}

fn invalid(code: &str, message: impl Into<String>) -> SessionError {
    SessionError::Validation(vec![ValidationProblem {
        path: "/preset".into(),
        code: code.into(),
        message: message.into(),
    }])
}

/// Inspect page sources and terrain on the worker. A result can only be
/// joined back to the exact session whose artwork was captured.
pub struct PrintInspection {
    settings: NamedExportPreset,
    snapshot: PreflightSnapshot,
    ids: Vec<PageId>,
    request: PreflightRequest,
}

pub struct CheckedPrintInspection {
    settings: NamedExportPreset,
    basis: crate::PreflightBasis,
    ids: Vec<PageId>,
    preflight: PreflightReport,
}

impl PrintInspection {
    pub fn inspect(self) -> Result<CheckedPrintInspection, SessionError> {
        let basis = self.snapshot.basis();
        let bleed = self
            .settings
            .preset
            .pdfx
            .map(|_| self.settings.preset.bleed);
        let preflight = self.snapshot.run_delivery(&self.request, bleed)?;
        Ok(CheckedPrintInspection {
            settings: self.settings,
            basis,
            ids: self.ids,
            preflight,
        })
    }
}

impl Session {
    pub fn export_preset_list(&self) -> Vec<NamedExportPreset> {
        let mut values: BTreeMap<_, _> = ExportPreset::templates();
        values.extend(self.project.export_presets.clone());
        values
            .into_iter()
            .map(|(name, preset)| NamedExportPreset {
                stored: self.project.export_presets.contains_key(&name),
                name,
                preset,
            })
            .collect()
    }

    pub fn set_export_preset(
        &mut self,
        expected_revision: u64,
        name: String,
        after: Option<ExportPreset>,
    ) -> Result<bool, SessionError> {
        self.terrain_writable()?;
        if self.revision() != expected_revision {
            return Err(SessionError::StaleRevision {
                expected: expected_revision,
                actual: self.revision(),
            });
        }
        if let Some(preset) = &after {
            preset.validate().map_err(|e| invalid("preset", e))?;
            if let PresetPages::Selected { page_ids } = &preset.pages {
                for id in page_ids {
                    self.existing_page(&id.to_string())?;
                }
            }
        }
        let before = self.project.export_presets.get(&name).cloned();
        if after == before {
            return Ok(false);
        }
        self.history.execute(
            &mut self.project,
            Box::new(SetExportPreset {
                name,
                before,
                after,
            }),
        )?;
        Ok(true)
    }

    pub fn review_export_preset(&self, name: &str) -> Result<PrintReview, SessionError> {
        self.inspect_print_delivery(self.named_print_preset(name)?)
            .map(|(review, _)| review)
    }
    pub fn review_draft_export(&self, preset: ExportPreset) -> Result<PrintReview, SessionError> {
        self.inspect_print_delivery(Self::draft_print_preset(preset)?)
            .map(|(review, _)| review)
    }
    fn draft_print_preset(preset: ExportPreset) -> Result<NamedExportPreset, SessionError> {
        preset.validate().map_err(|e| invalid("preset", e))?;
        Ok(NamedExportPreset {
            name: "Custom settings".into(),
            preset,
            stored: false,
        })
    }
    fn named_print_preset(&self, name: &str) -> Result<NamedExportPreset, SessionError> {
        self.export_preset_list()
            .into_iter()
            .find(|p| p.name == name)
            .ok_or_else(|| {
                invalid(
                    "unknown_preset",
                    format!("No export preset named “{name}”."),
                )
            })
    }

    pub fn capture_print_inspection(
        &self,
        name: &str,
        draft: Option<ExportPreset>,
    ) -> Result<PrintInspection, SessionError> {
        let settings = match draft {
            Some(preset) => Self::draft_print_preset(preset)?,
            None => self.named_print_preset(name)?,
        };
        let (ids, request) = self.print_request(&settings)?;
        Ok(PrintInspection {
            settings,
            snapshot: self.preflight_snapshot(),
            ids,
            request,
        })
    }

    pub fn finish_print_inspection(
        &self,
        inspected: CheckedPrintInspection,
    ) -> Result<PrintReview, SessionError> {
        inspected.basis.verify(self)?;
        Ok(self
            .finish_print_review(inspected.settings, inspected.ids, inspected.preflight)?
            .0)
    }

    fn print_request(
        &self,
        settings: &NamedExportPreset,
    ) -> Result<(Vec<PageId>, PreflightRequest), SessionError> {
        let preset = &settings.preset;
        let ids: Vec<PageId> = match &preset.pages {
            PresetPages::All => self.project.pages.iter().map(|p| p.id).collect(),
            PresetPages::First => self
                .project
                .pages
                .first()
                .map(|p| p.id)
                .into_iter()
                .collect(),
            PresetPages::Selected { page_ids } => page_ids.clone(),
        };
        if ids.is_empty() {
            return Err(invalid(
                "empty_pages",
                "Add a page before reviewing this preset.",
            ));
        }
        let scope = match (&preset.pages, ids.as_slice()) {
            (PresetPages::All, _) => PreflightScope::Document,
            (_, [page_id]) => PreflightScope::Page { page_id: *page_id },
            _ => PreflightScope::Pages {
                page_ids: ids.clone(),
            },
        };
        let output_intent = match &preset.profile {
            Some(PresetProfile::Named { reference }) => Some(reference.to_string()),
            _ => None,
        };
        let effect_dpi = (preset.format == PageExportFormat::Pdf)
            .then(|| preset.dpi.unwrap_or(carto_render::pdf::DEFAULT_EFFECT_DPI));
        let request = PreflightRequest {
            profile: if preset.pdfx.is_some() {
                PreflightProfile::Pdfx4
            } else {
                PreflightProfile::Proof
            },
            scope,
            output_intent: output_intent.clone(),
            effect_dpi,
            include_bleed: preset.bleed,
        };
        Ok((ids, request))
    }

    fn inspect_print_delivery(
        &self,
        settings: NamedExportPreset,
    ) -> Result<(PrintReview, Option<PreparedPrintExport>), SessionError> {
        let (ids, request) = self.print_request(&settings)?;
        let preset = &settings.preset;
        let preflight = self.preflight_delivery(&request, preset.pdfx.map(|_| preset.bleed))?;
        self.finish_print_review(settings, ids, preflight)
    }

    fn finish_print_review(
        &self,
        settings: NamedExportPreset,
        ids: Vec<PageId>,
        mut preflight: PreflightReport,
    ) -> Result<(PrintReview, Option<PreparedPrintExport>), SessionError> {
        let preset = &settings.preset;
        let output_intent = preflight.request.output_intent.clone();
        let effect_dpi = preflight.request.effect_dpi;
        let pdfx = preset.pdfx.map(|standard| PdfxRequest {
            standard,
            output_intent,
        });
        let mut resources = Vec::new();
        if let Some(resolved) = pdfx.as_ref().and_then(|p| self.resolve_pdfx(p).ok()) {
            if preset.profile == Some(PresetProfile::Fogra39) {
                let bytes = carto_render::pdf::read_output_profile(&resolved.profile.icc)
                    .map_err(|e| invalid("output_intent", e.message()))?;
                let normalized = bytes
                    .description
                    .unwrap_or_default()
                    .to_ascii_uppercase()
                    .replace([' ', '-'], "");
                let profile_matches = ["FOGRA39", "COATEDFOGRA39"].iter().any(|prefix| {
                    normalized
                        .strip_prefix(prefix)
                        .is_some_and(|suffix| suffix.is_empty() || suffix.starts_with('('))
                });
                if bytes.components != 4 || !profile_matches {
                    preflight.push(FindingCode::Color,FindingSeverity::Error,FindingTarget::Document{document_id:self.document_id()},
                        json!({"reason":"press_condition","required":"FOGRA39","actual":resolved.report.output_condition,"components":bytes.components}),None);
                }
            }
            resources.push(PrintResource {
                role: "output_intent_icc".into(),
                name: resolved.report.output_intent,
                sha256: format!("{:x}", Sha256::digest(&resolved.profile.icc)),
            });
        }
        for (name, asset) in self.assets.iter() {
            resources.push(PrintResource {
                role: "package_asset".into(),
                name: name.into(),
                sha256: format!("{:x}", Sha256::digest(&asset.bytes)),
            });
        }
        let mut attribution = Vec::new();
        for id in &ids {
            let page = self
                .project
                .page(*id)
                .ok_or_else(|| SessionError::PageNotFound(id.to_string()))?;
            let credits = self.collect_credits(page, AttributionScope::Page);
            for source in &credits.sources {
                if let Some(record) = self.layer_source(&source.layer_id)? {
                    for asset in record.snapshot.resolved_assets {
                        if let Some(sha256) = asset.sha256 {
                            resources.push(PrintResource {
                                role: "recorded_source_sha256".into(),
                                name: format!(
                                    "{} / {} / {}",
                                    source.layer_id, record.snapshot.dataset_id, asset.location
                                ),
                                sha256,
                            });
                        }
                    }
                }
            }
            attribution.push(PageCredits {
                page_id: *id,
                declared_blocks: carto_core::art::group::visible_nodes(&page.items)
                    .into_iter()
                    .filter_map(|node| {
                        let ArtKind::Attribution {
                            prefix,
                            credits,
                            separator,
                            suffix,
                            ..
                        } = &node.kind
                        else {
                            return None;
                        };
                        Some(DeclaredCreditBlock {
                            art_id: node.id,
                            text: carto_core::art::attribution::compose(
                                prefix, credits, separator, suffix,
                            ),
                        })
                    })
                    .collect(),
                sources: credits.sources,
                diagnostics: credits.diagnostics,
            });
        }
        let mut job = None;
        if !preflight
            .findings
            .iter()
            .any(|f| f.severity == FindingSeverity::Error)
        {
            let names: Vec<_> = ids.iter().map(ToString::to_string).collect();
            let prepared = if let Some(effect_dpi) = effect_dpi {
                let opts = PagesExportOptions {
                    include_bleed: preset.bleed,
                    fonts: preset.fonts.unwrap_or_default(),
                    effect_dpi,
                };
                let pdf = match &pdfx {
                    Some(p) => self.prepare_pages_export_pdfx(Some(&names), &opts, p)?,
                    None => self.prepare_pages_export(Some(&names), &opts)?,
                };
                // Keep the clear report's effects in step with the compiled pages
                // being approved for this export.
                preflight
                    .findings
                    .retain(|f| f.code != FindingCode::RasterEffect);
                for page in pdf.summaries() {
                    preflight.note_effect_regions(
                        page.page_id,
                        effect_dpi,
                        preset.bleed,
                        &page.rasterized_regions,
                    );
                }
                PreparedPrintExport::Pdf(Box::new(pdf))
            } else {
                let opts = PageExportOptions {
                    format: preset.format,
                    dpi: preset.dpi.unwrap_or(150.),
                    include_bleed: preset.bleed,
                    svg_unit: match preset.svg_unit.unwrap_or(PresetSvgUnit::Mm) {
                        PresetSvgUnit::Mm => crate::SvgUnit::Mm,
                        PresetSvgUnit::Pt => crate::SvgUnit::Pt,
                    },
                    ..Default::default()
                };
                PreparedPrintExport::Proof(Box::new(self.prepare_page_export(&names[0], &opts)?))
            };
            resources.extend(prepared.resources()?);
            job = Some(prepared);
        }
        resources.sort();
        resources.dedup();
        Ok((
            PrintReview {
                settings,
                page_ids: ids,
                warning_evidence_sha256: preflight
                    .findings
                    .iter()
                    .map(|finding| {
                        (finding.severity == FindingSeverity::Warning)
                            .then(|| {
                                preflight
                                    .warning_receipt(finding)
                                    .map(|r| r.evidence_sha256)
                            })
                            .transpose()
                    })
                    .collect::<Result<Vec<_>, _>>()?,
                preflight,
                resources,
                attribution,
            },
            job,
        ))
    }

    /// Recompile under the same document read lease as preflight. Only the
    /// accepted immutable snapshot and its exact compiled pages reach the writer.
    pub fn prepare_reviewed_export(
        &self,
        name: &str,
        previous: Option<&PrintReview>,
    ) -> Result<PreparedPrintExport, SessionError> {
        self.prepare_print_delivery(self.named_print_preset(name)?, previous)
    }

    pub fn prepare_reviewed_draft(
        &self,
        preset: ExportPreset,
        previous: Option<&PrintReview>,
    ) -> Result<PreparedPrintExport, SessionError> {
        self.prepare_print_delivery(Self::draft_print_preset(preset)?, previous)
    }

    fn prepare_print_delivery(
        &self,
        settings: NamedExportPreset,
        previous: Option<&PrintReview>,
    ) -> Result<PreparedPrintExport, SessionError> {
        let (mut current, job) = self.inspect_print_delivery(settings)?;
        if let Some(previous) = previous {
            let mut check = previous.clone();
            check.preflight.accepted_warnings.clear();
            if check != current {
                return Err(invalid(
                    "stale_preflight",
                    "The document, preset, findings or resources changed. Review the export again.",
                ));
            }
            current
                .preflight
                .retain_acceptances(&previous.preflight.accepted_warnings)?;
        }
        current.check_findings()?;
        let mut job = job.ok_or_else(|| invalid("preflight", "The export was refused."))?;
        match &mut job {
            PreparedPrintExport::Pdf(j) => j.review = Some(current),
            PreparedPrintExport::Proof(j) => j.review = Some(current),
        }
        Ok(job)
    }
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum PrintArtifact {
    Pdf(crate::PagesExport),
    Proof(crate::PageExport),
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct ReviewedPrintResult {
    pub export: PrintArtifact,
    pub manifest: PathBuf,
}

#[derive(Debug)]
pub enum PreparedPrintExport {
    Pdf(Box<PagesExportJob>),
    Proof(Box<PageExportJob>),
}

impl PreparedPrintExport {
    fn resources(&self) -> Result<Vec<PrintResource>, SessionError> {
        match self {
            Self::Pdf(j) => compiled_resources(j.print_scenes()),
            Self::Proof(j) => compiled_resources(std::iter::once(j.print_scene())),
        }
    }
    pub fn run(
        &self,
        jobs: &JobRegistry,
        request: JobRequest,
        path: &Path,
        listener: &mut dyn FnMut(ExportProgress) -> bool,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Started<ReviewedPrintResult>, SessionError> {
        let review = match self {
            Self::Pdf(j) => j.review.as_ref(),
            Self::Proof(j) => j.review.as_ref(),
        }
        .ok_or_else(|| invalid("preflight", "Review this preset before exporting."))?;
        if PageExportFormat::from_path(path) != Some(review.settings.preset.format) {
            return Err(invalid(
                "format",
                "Choose a destination with the preset's filename extension.",
            ));
        }
        if path.to_str().is_none() {
            return Err(invalid(
                "file",
                "Choose a Unicode file name for the export manifest.",
            ));
        }
        let manifest = manifest_path(path)?;
        match self {
            Self::Pdf(j) => Ok(j
                .run_registered_unless_cancelled(jobs, request, path, listener, cancelled)?
                .map(|result| ReviewedPrintResult {
                    export: PrintArtifact::Pdf(result),
                    manifest,
                })),
            Self::Proof(j) => Ok(j
                .run_registered_unless_cancelled(jobs, request, path, listener, cancelled)?
                .map(|result| ReviewedPrintResult {
                    export: PrintArtifact::Proof(result),
                    manifest,
                })),
        }
    }
}

pub fn manifest_path(path: &Path) -> Result<PathBuf, SessionError> {
    let mut name = path
        .file_name()
        .ok_or_else(|| invalid("file", "Choose a file for the export."))?
        .to_os_string();
    name.push(".manifest.json");
    Ok(path.with_file_name(name))
}

pub(crate) fn write_manifest(
    review: &PrintReview,
    artifact: &Path,
    main: &Path,
    manifest: &Path,
    stopped: &dyn Fn() -> bool,
) -> Result<(), SessionError> {
    use std::io::{BufWriter, Read, Write};
    let io = |error| SessionError::Write {
        path: artifact.to_path_buf(),
        error,
    };
    let mut input = std::fs::File::open(main).map_err(io)?;
    let mut digest = Sha256::new();
    let mut count = 0u64;
    let mut buf = [0; 65536];
    loop {
        if stopped() {
            return Err(SessionError::Cancelled);
        }
        let read = input.read(&mut buf).map_err(io)?;
        if read == 0 {
            break;
        }
        digest.update(&buf[..read]);
        count += read as u64;
    }
    let mut out = BufWriter::new(std::fs::File::create(manifest).map_err(io)?);
    serde_json::to_writer_pretty(
        &mut out,
        &json!({"version":1,"document_id":review.preflight.document_id,"revision":review.preflight.revision,
        "preset":review.settings,"page_ids":review.page_ids,"findings":review.preflight.findings,"accepted_warnings":review.preflight.accepted_warnings,
        "resources":review.resources,"attribution":review.attribution,"artifact":{"filename":artifact.file_name().and_then(|name|name.to_str()),"bytes":count,"sha256":format!("{:x}",digest.finalize())}}),
    )?;
    out.flush().map_err(io)
}

#[cfg(test)]
mod tests;
