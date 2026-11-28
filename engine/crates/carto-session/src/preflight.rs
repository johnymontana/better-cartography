//! Print diagnostics captured at one document revision (#893). The captured model
//! and managed bytes are independent of later edits and package replacements.
use carto_core::art::{ArtId, ArtKind, ArtNode, AttributionScope, PT_PER_MM, Page, PageId};
use carto_core::{Assets, DocumentId, Project};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{InvokeRequest, PdfxRequest, Session, SessionError};

mod artwork;
#[cfg(test)]
mod tests;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum PreflightProfile {
    Pdfx4,
    Proof,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum PreflightScope {
    #[default]
    Document,
    Page {
        page_id: PageId,
    },
    Pages {
        page_ids: Vec<PageId>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PreflightRequest {
    pub profile: PreflightProfile,
    #[serde(default)]
    pub scope: PreflightScope,
    /// A PDF/X profile reference. When absent PDF/X uses the document press profile.
    pub output_intent: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub enum FindingCode {
    #[serde(rename = "BLEED-01")]
    Bleed,
    #[serde(rename = "FONT-01")]
    Font,
    #[serde(rename = "TXT-01")]
    Text,
    #[serde(rename = "IMG-02")]
    Image,
    #[serde(rename = "CLR-01")]
    Color,
    #[serde(rename = "ASSET-01")]
    Asset,
    #[serde(rename = "ATTR-01")]
    Attribution,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FindingSeverity {
    Error,
    Warning,
    Note,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum FindingTarget {
    Document { document_id: DocumentId },
    Page { page_id: PageId },
    Artwork { page_id: PageId, art_id: ArtId },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PreflightFinding {
    pub code: FindingCode,
    pub severity: FindingSeverity,
    pub target: FindingTarget,
    pub evidence: Value,
    /// Operations for a user to review and run separately at this revision.
    pub remedies: Vec<InvokeRequest>,
}

/// Receipt returned to the caller when a person accepts a report warning.
/// A later report checks all fields before treating that warning as accepted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WarningAcceptance {
    pub document_id: DocumentId,
    pub revision: u64,
    pub request: PreflightRequest,
    pub code: FindingCode,
    pub target: FindingTarget,
    pub evidence_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PreflightReport {
    pub document_id: DocumentId,
    pub revision: u64,
    pub request: PreflightRequest,
    pub findings: Vec<PreflightFinding>,
    pub accepted_warnings: Vec<WarningAcceptance>,
}

impl PreflightReport {
    pub fn is_current(&self, document_id: DocumentId, revision: u64) -> bool {
        self.document_id == document_id && self.revision == revision
    }

    /// Only a warning on this live document revision can be accepted.
    pub fn accept_warning(
        &mut self,
        document_id: DocumentId,
        revision: u64,
        code: FindingCode,
        target: FindingTarget,
    ) -> Result<(), SessionError> {
        if self.document_id != document_id {
            return Err(SessionError::Other(
                "Preflight belongs to another document".into(),
            ));
        }
        if self.revision != revision {
            return Err(SessionError::StaleRevision {
                expected: self.revision,
                actual: revision,
            });
        }
        let finding = self
            .findings
            .iter()
            .find(|f| {
                f.target == target && f.code == code && f.severity == FindingSeverity::Warning
            })
            .ok_or_else(|| SessionError::Other("No matching warning on this report".into()))?;
        let receipt = self.warning_receipt(finding)?;
        if !self.accepted_warnings.contains(&receipt) {
            self.accepted_warnings.push(receipt);
        }
        Ok(())
    }

    pub(crate) fn warning_receipt(
        &self,
        finding: &PreflightFinding,
    ) -> Result<WarningAcceptance, SessionError> {
        if finding.severity != FindingSeverity::Warning {
            return Err(SessionError::Other(
                "Only a warning can be acknowledged.".into(),
            ));
        }
        Ok(WarningAcceptance {
            document_id: self.document_id,
            revision: self.revision,
            request: self.request.clone(),
            code: finding.code,
            target: finding.target,
            evidence_sha256: format!(
                "{:x}",
                Sha256::digest(serde_json::to_vec(&finding.evidence)?)
            ),
        })
    }

    /// Carry reviewed decisions onto a freshly computed report only when their
    /// complete identity and evidence still match. Older revisions remain stale
    /// even if Undo returns the artwork to its previous content.
    pub fn retain_acceptances(
        &mut self,
        previous: &[WarningAcceptance],
    ) -> Result<(), SessionError> {
        let matching: std::collections::HashSet<_> = previous
            .iter()
            .filter(|old| {
                old.document_id == self.document_id
                    && old.revision == self.revision
                    && old.request == self.request
            })
            .map(|r| (r.code, r.target, r.evidence_sha256.as_str()))
            .collect();
        for finding in &self.findings {
            if finding.severity != FindingSeverity::Warning {
                continue;
            }
            let receipt = self.warning_receipt(finding)?;
            if matching.contains(&(
                receipt.code,
                receipt.target,
                receipt.evidence_sha256.as_str(),
            )) && !self.accepted_warnings.contains(&receipt)
            {
                self.accepted_warnings.push(receipt);
            }
        }
        Ok(())
    }

    /// Resolve a button against newly inspected evidence. Callers cannot substitute
    /// a different operation, target, or arguments in the report they present.
    pub fn reviewed_remedy(
        &self,
        reviewed: &Self,
        row: u32,
        choice: u32,
    ) -> Result<InvokeRequest, SessionError> {
        let stale =
            || SessionError::Other("The preflight finding changed. Run preflight again.".into());
        if !reviewed.is_current(self.document_id, self.revision) || self.request != reviewed.request
        {
            return Err(stale());
        }
        let old = reviewed.findings.get(row as usize).ok_or_else(stale)?;
        self.findings
            .iter()
            .find(|finding| *finding == old)
            .and_then(|finding| finding.remedies.get(choice as usize))
            .cloned()
            .ok_or_else(stale)
    }

    pub(crate) fn push(
        &mut self,
        code: FindingCode,
        severity: FindingSeverity,
        target: FindingTarget,
        evidence: Value,
        remedy: Option<(&str, Value)>,
    ) {
        let remedies = remedy
            .into_iter()
            .map(|(id, args)| {
                let mut call = InvokeRequest::new(id, args);
                call.expected_revision = Some(self.revision);
                call
            })
            .collect();
        self.findings.push(PreflightFinding {
            code,
            severity,
            target,
            evidence,
            remedies,
        });
    }
}

pub struct PreflightSnapshot {
    project: Project,
    assets: Assets,
    instance: u64,
}

/// A cheap identity check for publishing the result of detached inspection.
/// Source observations can change while the saved project revision stays fixed.
pub struct PreflightBasis {
    document_id: DocumentId,
    revision: u64,
    instance: u64,
    assets: Assets,
}

impl PreflightBasis {
    pub fn verify(&self, session: &Session) -> Result<(), SessionError> {
        if self.instance != session.terrain_instance()
            || self.document_id != session.document_id()
            || session.agent_epoch.is_invalidated()
        {
            return Err(SessionError::Other(
                "The preflight document was closed or replaced.".into(),
            ));
        }
        session.check_revision(Some(self.revision))?;
        if !self.assets.same(&session.assets) {
            return Err(SessionError::Other(
                "Image evidence changed during preflight. Run preflight again.".into(),
            ));
        }
        Ok(())
    }
}

impl Session {
    pub fn preflight_snapshot(&self) -> PreflightSnapshot {
        PreflightSnapshot {
            project: self.project.clone(),
            assets: self.assets.clone(),
            instance: self.terrain_instance(),
        }
    }

    /// Commit a correction using its normal command and history registration.
    /// The adapter supplies only a request previously resolved by reviewed_remedy.
    pub fn apply_preflight_remedy(
        &mut self,
        reviewed: &crate::AgentDocumentControl,
        request: InvokeRequest,
    ) -> Result<bool, SessionError> {
        if reviewed.is_closed() || !reviewed.same_document(&self.agent_document_control()) {
            return Err(SessionError::Other(
                "This preflight belongs to a replaced document.".into(),
            ));
        }
        self.terrain_writable()?;
        let revision = self.revision();
        match self.invoke(request) {
            crate::Outcome::Success {
                revision: after, ..
            } => Ok(after != revision),
            crate::Outcome::Unchanged { .. } => Ok(false),
            crate::Outcome::StaleRevision { expected, actual } => {
                Err(SessionError::StaleRevision { expected, actual })
            }
            crate::Outcome::Denied {
                diagnostic,
                reason_code,
                ..
            } => Err(SessionError::Other(diagnostic.unwrap_or(reason_code))),
            crate::Outcome::Failed { message, .. } => Err(SessionError::Other(message)),
            refused => Err(SessionError::Other(refused.to_json())),
        }
    }

    pub fn preflight_run(
        &self,
        request: &PreflightRequest,
    ) -> Result<PreflightReport, SessionError> {
        self.preflight_delivery(request, Some(true))
    }

    /// None is a screen proof with no press-bleed requirement. A false
    /// delivery flag means the exporter uses the trim box even if the
    /// document itself has a correctly configured bleed margin.
    pub(crate) fn preflight_delivery(
        &self,
        request: &PreflightRequest,
        bleed: Option<bool>,
    ) -> Result<PreflightReport, SessionError> {
        let scoped = match &request.scope {
            PreflightScope::Document => None,
            PreflightScope::Page { page_id } => Some(std::slice::from_ref(page_id)),
            PreflightScope::Pages { page_ids } => Some(page_ids.as_slice()),
        };
        if let Some(ids) = scoped {
            if ids.is_empty()
                || ids.len() > 4096
                || ids.iter().collect::<std::collections::BTreeSet<_>>().len() != ids.len()
            {
                return Err(SessionError::Other(
                    "Choose 1 to 4096 distinct pages for preflight.".into(),
                ));
            }
            for id in ids {
                if self.project.page(*id).is_none() {
                    return Err(SessionError::PageNotFound(id.to_string()));
                }
            }
        }
        let mut report = PreflightReport {
            document_id: self.document_id(),
            revision: self.revision(),
            request: request.clone(),
            findings: vec![],
            accepted_warnings: vec![],
        };
        let intent = match request.profile {
            PreflightProfile::Pdfx4 => match self.resolve_pdfx(&PdfxRequest {
                output_intent: request.output_intent.clone(),
                ..PdfxRequest::x4()
            }) {
                Ok(resolved) => Some(resolved.report),
                Err(e) => {
                    report.push(FindingCode::Color,FindingSeverity::Error,FindingTarget::Document {document_id:self.document_id()},json!({"reason":"output_intent","detail":e.to_string(),"requested":request.output_intent}),None);
                    None
                }
            },
            PreflightProfile::Proof if request.output_intent.is_some() => {
                return Err(SessionError::Other(
                    "An output intent requires the pdfx4 profile".into(),
                ));
            }
            PreflightProfile::Proof => None,
        };
        let mut seen_assets = std::collections::HashMap::new();
        for page in &self.project.pages {
            if scoped.is_some_and(|ids| !ids.contains(&page.id)) {
                continue;
            }
            artwork::inspect_page(
                self,
                page,
                bleed,
                intent.as_ref(),
                &mut seen_assets,
                &mut report,
            )?;
        }
        Ok(report)
    }
}

impl PreflightSnapshot {
    pub fn basis(&self) -> PreflightBasis {
        PreflightBasis {
            document_id: self.project.document_id,
            revision: self.project.revision,
            instance: self.instance,
            assets: self.assets.clone(),
        }
    }

    pub fn run(self, request: &PreflightRequest) -> Result<PreflightReport, SessionError> {
        self.run_delivery(request, Some(true))
    }

    pub(crate) fn run_delivery(
        self,
        request: &PreflightRequest,
        bleed: Option<bool>,
    ) -> Result<PreflightReport, SessionError> {
        // Artwork reads use only project state and managed source bytes. This
        // detached session shares the domain readers without holding a live lock.
        let mut reader = Session::new("Preflight snapshot");
        reader.project = self.project;
        reader.assets = self.assets;
        reader.preflight_delivery(request, bleed)
    }
}
