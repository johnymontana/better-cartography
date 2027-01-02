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
mod required_names;
mod terrain;

/// Shared by preflight and the publication check. Hidden or transparent
/// artwork is filtered by the callers before measuring the actual text ink.
pub(crate) fn credit_ink_on_page(
    project: &Project,
    page: &Page,
    id: ArtId,
    bounds: [f64; 4],
) -> bool {
    let [w, h] = page.size_pt;
    bounds[0] >= 0.0
        && bounds[1] >= 0.0
        && bounds[2] <= w
        && bounds[3] <= h
        && bounds[2] > bounds[0]
        && bounds[3] > bounds[1]
        && carto_render::page::ink_box_unclipped(project, id, bounds)
}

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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PreflightRequest {
    pub profile: PreflightProfile,
    #[serde(default)]
    pub scope: PreflightScope,
    /// A PDF/X profile reference. When absent PDF/X uses the document press profile.
    pub output_intent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effect_dpi: Option<f64>,
    /// Analyze PDF effect regions in the media box including bleed.
    #[serde(default)]
    pub include_bleed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub enum FindingCode {
    #[serde(rename = "BLEED-01")]
    Bleed,
    #[serde(rename = "FONT-01")]
    Font,
    #[serde(rename = "TXT-01")]
    Text,
    #[serde(rename = "FX-01")]
    RasterEffect,
    #[serde(rename = "IMG-02")]
    Image,
    #[serde(rename = "CLR-01")]
    Color,
    #[serde(rename = "ASSET-01")]
    Asset,
    #[serde(rename = "ATTR-01")]
    Attribution,
    #[serde(rename = "LABEL-01")]
    Label,
    #[serde(rename = "TERRAIN-01")]
    TerrainSource,
    #[serde(rename = "TERRAIN-02")]
    TerrainVisibility,
    #[serde(rename = "TERRAIN-03")]
    TerrainLabel,
    #[serde(rename = "TERRAIN-04")]
    TerrainRoute,
    #[serde(rename = "TERRAIN-05")]
    TerrainPpi,
    #[serde(rename = "TERRAIN-06")]
    TerrainRights,
    #[serde(rename = "TERRAIN-07")]
    TerrainEffect,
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
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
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

    pub(crate) fn note_effect_regions(
        &mut self,
        page_id: PageId,
        dpi: f64,
        include_bleed: bool,
        regions: &[carto_render::pdf::PdfEffectRegion],
    ) {
        if !regions.is_empty() {
            self.push(
                FindingCode::RasterEffect,
                FindingSeverity::Note,
                FindingTarget::Page { page_id },
                json!({"dpi":dpi,"include_bleed":include_bleed,"rasterized_regions":regions}),
                None,
            );
        }
    }

    /// Identify the exact warning row when multiple findings share one target.
    pub fn warning_receipt(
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
    terrain: Option<terrain::Dependencies>,
    database: Result<Option<carto_data::DatabaseReadCapture>, String>,
    project: Project,
    assets: Assets,
    instance: u64,
}

/// A cheap identity check for publishing the result of detached inspection.
/// Source observations can change while the saved project revision stays fixed.
pub struct PreflightBasis {
    terrain: Option<terrain::Dependencies>,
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
        if let Some(terrain) = &self.terrain {
            terrain.verify(session)?;
        }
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
        let terrain = terrain::Dependencies::capture(self);
        PreflightSnapshot {
            // Frame-backed effects and placement need the database. Clone its
            // connection under the lock and prepare the read on the worker.
            database: if terrain.is_some()
                || self.project.pages.iter().any(|page| {
                    let nodes = carto_core::art::group::visible_nodes(&page.items);
                    nodes
                        .iter()
                        .any(|n| matches!(n.kind, ArtKind::Frame { .. }))
                        && (self
                            .project
                            .layers
                            .iter()
                            .any(carto_core::art::frame_overrides::layer_has_labels)
                            || self.project.layers.iter().any(layer_has_effect)
                            || nodes
                                .iter()
                                .any(|n| n.appearance.effects().iter().any(|e| e.enabled())))
                }) {
                self.db
                    .as_ref()
                    .map(carto_data::Database::capture_read_snapshot)
                    .transpose()
                    .map_err(|e| e.to_string())
            } else {
                Ok(None)
            },
            project: self.project.clone(),
            assets: self.assets.clone(),
            instance: self.terrain_instance(),
            terrain,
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
        self.preflight_with_database(request, self.db.as_ref(), Some(true), true, None)
    }

    /// None is a screen proof with no press-bleed requirement. A false
    /// delivery flag means the exporter uses the trim box even if the
    /// document itself has a correctly configured bleed margin.
    pub(crate) fn preflight_delivery(
        &self,
        request: &PreflightRequest,
        bleed: Option<bool>,
    ) -> Result<PreflightReport, SessionError> {
        self.preflight_with_database(
            request,
            self.db.as_ref(),
            bleed,
            request.effect_dpi.is_some(),
            None,
        )
    }

    fn preflight_with_database(
        &self,
        request: &PreflightRequest,
        database: Option<&carto_data::Database>,
        bleed: Option<bool>,
        pdf_effects: bool,
        terrain: Option<&terrain::Dependencies>,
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
            self.inspect_frame_regions(database, page, request, &mut report, pdf_effects)?;
            terrain::inspect(self, page, terrain, &mut report)?;
        }
        Ok(report)
    }
}

fn layer_has_effect(layer: &carto_core::project::Layer) -> bool {
    layer.visible
        && (layer.effects.iter().any(|effect| effect.enabled())
            || layer
                .children()
                .is_some_and(|layers| layers.iter().any(layer_has_effect)))
}

fn artwork_has_effect(node: &ArtNode) -> bool {
    node.appearance
        .effects()
        .iter()
        .any(|effect| effect.enabled())
        || match &node.kind {
            ArtKind::Group {
                children,
                clip,
                mask,
            } => children.iter().any(|child| {
                (mask.as_ref().is_some_and(|m| m.by == child.id)
                    || (child.visible && Some(child.id) != *clip))
                    && artwork_has_effect(child)
            }),
            _ => false,
        }
}

impl Session {
    fn inspect_frame_regions(
        &self,
        database: Option<&carto_data::Database>,
        page: &Page,
        request: &PreflightRequest,
        report: &mut PreflightReport,
        pdf_effects: bool,
    ) -> Result<(), SessionError> {
        let framed = carto_core::art::group::visible_nodes(&page.items)
            .iter()
            .any(|node| matches!(node.kind, ArtKind::Frame { .. }));
        let labels = framed
            && self
                .project
                .layers
                .iter()
                .any(carto_core::art::frame_overrides::layer_has_labels);
        let effects = pdf_effects
            && (page
                .items
                .iter()
                .any(|node| node.visible && artwork_has_effect(node))
                || (framed && self.project.layers.iter().any(layer_has_effect)));
        if !effects && !labels {
            return Ok(());
        }
        let mut scene = self.export_scene_options();
        scene.offline = true;
        let include_bleed = request.include_bleed;
        let compile = carto_render::page::PageCompileOptions { include_bleed };
        let dl = carto_render::page::compile_page_for_preflight(
            &self.project,
            database,
            page.id,
            &compile,
            &scene,
        )
        .map_err(|e| SessionError::Other(e.to_string()))?;
        if labels {
            if database.is_some() {
                inspect_map_labels(&dl.root, page.id, None, report);
            } else {
                report.push(
                    FindingCode::Label,
                    FindingSeverity::Note,
                    FindingTarget::Page { page_id: page.id },
                    json!({"reason":"map_data_unavailable"}),
                    None,
                );
            }
        }
        if !effects {
            return Ok(());
        }
        let dpi = request
            .effect_dpi
            .unwrap_or(carto_render::pdf::DEFAULT_EFFECT_DPI);
        let target = FindingTarget::Page { page_id: page.id };
        match carto_render::pdf::effect_regions(
            &dl,
            carto_render::page::output_size(page, include_bleed),
            dpi,
        ) {
            Ok(regions) => report.note_effect_regions(page.id, dpi, include_bleed, &regions),
            Err(e) => report.push(
                FindingCode::RasterEffect,
                FindingSeverity::Error,
                target,
                json!({"dpi":dpi,"include_bleed":include_bleed,"reason":"effect_refused","detail":e.to_string()}),
                None,
            ),
        }
        Ok(())
    }
}

/// Inspect exactly the map roots in the offline page scene. In particular
/// this uses the frame overrides, clipping box and rotation, never canvas positions.
fn inspect_map_labels(
    group: &carto_core::display_list::Group,
    page_id: PageId,
    frame: Option<ArtId>,
    report: &mut PreflightReport,
) {
    use carto_core::display_list::{Item, LabelState};
    let frame = group
        .id
        .as_deref()
        .and_then(|id| id.strip_prefix("frame-"))
        .and_then(|id| id.parse::<ArtId>().ok())
        .or(frame);
    if let Some(d) = &group.label_diagnostics
        && d.unplaced + d.clipped > 0
    {
        let target = frame.map_or(FindingTarget::Page { page_id }, |art_id| {
            FindingTarget::Artwork { page_id, art_id }
        });
        let examples:Vec<_>=d.decisions.iter()
            .filter(|r|matches!(r.state, LabelState::Unplaced|LabelState::Clipped))
            .take(8).map(|r|json!({"id":r.id,"reason":r.reason,"other_label":r.other_label,"obstacle":r.obstacle})).collect();
        report.push(FindingCode::Label,FindingSeverity::Warning,target,
            json!({"reason":"placement","unplaced":d.unplaced,"clipped":d.clipped,"examples":examples}),None);
    }
    for item in &group.items {
        if let Item::Group(child) = item {
            inspect_map_labels(child, page_id, frame, report);
        }
    }
}

impl PreflightSnapshot {
    /// A publication worker owns one Stop token and one aggregate memory
    /// ledger across input verification, native plates, IR and encoding.
    pub(crate) fn with_terrain_control(
        mut self,
        control: carto_terrain::TerrainReadControl,
    ) -> Self {
        if let Some(d) = &mut self.terrain {
            d.control = Some(control);
        }
        self
    }

    pub fn basis(&self) -> PreflightBasis {
        PreflightBasis {
            terrain: self.terrain.clone(),
            document_id: self.project.document_id,
            revision: self.project.revision,
            instance: self.instance,
            assets: self.assets.clone(),
        }
    }

    pub fn run(self, request: &PreflightRequest) -> Result<PreflightReport, SessionError> {
        self.run_with_database(request, Some(true), true)
    }

    pub(crate) fn run_delivery(
        self,
        request: &PreflightRequest,
        bleed: Option<bool>,
    ) -> Result<PreflightReport, SessionError> {
        self.run_with_database(request, bleed, request.effect_dpi.is_some())
    }

    fn run_with_database(
        self,
        request: &PreflightRequest,
        bleed: Option<bool>,
        pdf_effects: bool,
    ) -> Result<PreflightReport, SessionError> {
        // The detached session shares the domain readers without holding a live lock.
        let mut reader = Session::new("Preflight snapshot");
        let database = if self.terrain.is_some()
            || pdf_effects
            || self
                .project
                .layers
                .iter()
                .any(carto_core::art::frame_overrides::layer_has_labels)
        {
            self.database
                .map_err(SessionError::Other)?
                .map(carto_data::DatabaseReadCapture::prepare)
                .transpose()?
        } else {
            None
        };
        reader.project = self.project;
        reader.assets = self.assets;
        if let Some(terrain) = &self.terrain {
            terrain.attach(&mut reader, database.as_ref().map(|db| db.database()))?;
        }
        let report = reader.preflight_with_database(
            request,
            database.as_ref().map(|db| db.database()),
            bleed,
            pdf_effects,
            self.terrain.as_ref(),
        )?;
        if let Some(snapshot) = database {
            snapshot.validate()?;
        }
        Ok(report)
    }
}
