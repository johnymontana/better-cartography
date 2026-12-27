//! Revision-bound CPU/Final label measurements and a bounded staged repair
//! of overlapping labels (#47). A preview is evidence about one revision; the
//! repair stages an ordinary proposal and never applies it.
//!
//! Eligibility: only a rendered label with a positioned override can collide
//! (the placer never overlaps automatic labels with each other or with fixed
//! ones), and only one the automated-edit policy of `label.override.set`
//! accepts is changed: its layer (and every ancestor group) is unlocked and
//! not protected from the Assistant, and no live `preserve_manual_labels` or
//! `restrict_region` constraint refuses it.
//! The engine does not record who pinned a label, so a lock, Assistant
//! protection or a constraint is what protects a hand-pinned label that
//! collides.
use crate::map_export::{MapExportControl, MapExportOptions, MapPreviewSource};
use crate::proposal::ProposalSession;
use crate::{
    AgentDocumentControl, AgentRunControl, Bbox, InvokeTransport, Outcome, PlacedLabel,
    ProposalError, ProposalRecord, Session, SessionError,
};
use carto_core::{LabelOverride, LayerKind};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};
mod measurement;
mod search;
#[cfg(test)]
mod tests;

const MAX_LABELS: usize = 2048;
const MAX_PAIRS: usize = 4096;
const MAX_ITERATIONS: u8 = 3;
const MAX_LAYERS: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LabelRef {
    pub layer_id: String,
    pub feature_id: i64,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LabelPreviewOptions {
    #[schemars(range(min = 1, max = 1024))]
    pub width: u32,
    #[schemars(range(min = 1, max = 1024))]
    pub height: u32,
    #[serde(default)]
    pub extent: Option<Bbox>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct LabelPreviewRecord {
    pub preview_id: String,
    pub document_id: String,
    pub revision: u64,
    pub width: u32,
    pub height: u32,
    pub extent: Bbox,
    pub crs: String,
    /// Affine pixel → map CRS: `[a, b, c, d, e, f]` with
    /// `x = a·px + c·py + e`, `y = b·px + d·py + f`.
    pub pixel_to_map: [f64; 6],
    pub png_sha256: String,
    pub placed_count: u32,
    pub collision_count: u32,
    /// Rendered labels the repair may not change.
    pub preserved_count: u32,
    pub warnings: Vec<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
pub struct LabelCollision {
    pub a: LabelRef,
    pub b: LabelRef,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct LabelPlacementDiagnostics {
    /// All resolved requests, including those with no drawn glyphs.
    pub placement: carto_core::display_list::LabelDiagnostics,
    pub preview: LabelPreviewRecord,
    pub labels: Vec<PlacedLabel>,
    pub collisions: Vec<LabelCollision>,
}
/// `label.preview.render`'s successful result.
pub struct LabelPreview {
    pub record: LabelPreviewRecord,
}
impl From<LabelPreview> for InvokeTransport {
    fn from(preview: LabelPreview) -> Self {
        Outcome::Success {
            revision: preview.record.revision,
            result: serde_json::json!({ "preview": preview.record }),
            summary: "CPU/Final label preview measured; document unchanged".into(),
        }
        .into()
    }
}
fn default_label_iterations() -> u8 {
    MAX_ITERATIONS
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LabelOverlapRequest {
    pub operation_id: String,
    pub preview_id: String,
    pub layer_ids: Vec<String>,
    #[serde(default = "default_label_iterations")]
    #[schemars(range(min = 1, max = 3))]
    pub max_iterations: u8,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LabelOverlapState {
    ProposalReady,
    NoChange,
    Unresolved,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LabelOverlapStop {
    Resolved,
    NoCollisions,
    NoEligibleLabel,
    NoImprovement,
    IterationBound,
    Oscillation,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct LabelOverlapIteration {
    pub iteration: u8,
    pub target: LabelRef,
    pub collisions_before: u32,
    pub collisions_after: u32,
    pub hidden: bool,
    pub state_sha256: String,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct LabelOverlapReport {
    pub state: LabelOverlapState,
    pub preview: LabelPreviewRecord,
    pub proposal: Option<ProposalRecord>,
    pub iterations: Vec<LabelOverlapIteration>,
    pub remaining_collisions: u32,
    pub preserved_count: u32,
    pub stop_reason: LabelOverlapStop,
}

const BEGIN: &str = "agent.proposal.begin_labels";

fn denied(operation: &str, reason: &str) -> ProposalError {
    ProposalError::Outcome(Outcome::Denied {
        diagnostic: None,
        reason_code: reason.into(),
        scope: operation.into(),
    })
}
fn invalid(path: &str, message: &str) -> ProposalError {
    ProposalError::Outcome(Outcome::problem(path, "range", message))
}
fn unavailable(operation: &str) -> ProposalError {
    denied(operation, "label.preview_unavailable")
}
fn bound(message: &str) -> ProposalError {
    SessionError::Other(format!("Label preview resource bound: {message}")).into()
}
fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn options_map(options: &LabelPreviewOptions) -> MapExportOptions {
    MapExportOptions {
        size: crate::ExportSize::Pixels {
            width: options.width,
            height: options.height,
            dpi: 72.,
        },
        extent: options.extent,
        ..crate::RasterExportOptions::default().into()
    }
}
fn reference(label: &PlacedLabel) -> LabelRef {
    LabelRef {
        layer_id: label.layer_id.clone(),
        feature_id: label.feature_id,
    }
}

impl Session {
    /// Whether the repair may change this label: it has a positioned
    /// override, its layer is not protected from the Assistant, and the
    /// automated-edit policy (locks, constraints) accepts hiding it.
    fn label_repair_eligible(&self, label: &LabelRef) -> bool {
        let Ok(overrides) = self.overrides_of(&label.layer_id) else {
            return false;
        };
        let Some(current) = overrides.get(&label.feature_id) else {
            return false;
        };
        if current.position.is_none() || current.hidden {
            return false;
        }
        // A layer protected from the Assistant (#508) is never repaired; the
        // proposal policy gate does not see begin_labels' hidden steps.
        let Ok(layer) = Self::parse_id(&label.layer_id) else {
            return false;
        };
        if self.assistant_protection_holder(layer).is_some() {
            return false;
        }
        let probe = LabelOverride {
            hidden: true,
            ..current.clone()
        };
        self.prepare_label_override(&label.layer_id, label.feature_id, probe)
            .is_ok()
    }
}

/// What a preview or repair is bound to: one document, revision, source set
/// and (when one is running) agent run.
struct Target {
    document: AgentDocumentControl,
    revision: u64,
    source: MapPreviewSource,
    control: MapExportControl,
    agent: Option<AgentRunControl>,
    // Worker-only: released when a preview is cached (`release_worker_leases`).
    cancel: Option<crate::agent_control::AgentReadCancellationLease>,
    read: Option<crate::terrain::TerrainReadLease>,
}
impl Target {
    fn capture(
        session: &Session,
        operation: &str,
        control: MapExportControl,
    ) -> Result<Self, ProposalError> {
        let agent = session.active_agent_run();
        if let Some(agent) = &agent {
            session
                .check_agent_control(agent, operation)
                .map_err(ProposalError::Outcome)?;
        }
        let cancel = agent
            .as_ref()
            .map(|a| a.track_read_cancellation(control.terrain().cancellation_token()))
            .transpose()?;
        let source = session.map_output_source(&control)?;
        let read = source.register(control.terrain())?;
        Ok(Self {
            document: session.agent_document_control(),
            revision: session.revision(),
            source,
            control,
            agent,
            cancel,
            read: Some(read),
        })
    }
    /// A cached preview is only checked, never rendered again: give back its
    /// read registration and Stop slot. `check` still refuses Stop, close,
    /// replacement, revision and source changes.
    fn release_worker_leases(&mut self) {
        drop((self.cancel.take(), self.read.take()));
    }
    fn check(&self, session: &Session, operation: &str) -> Result<(), ProposalError> {
        if self.document.is_closed()
            || !self
                .document
                .same_document(&session.agent_document_control())
        {
            return Err(denied(operation, "host.document_closed_or_replaced"));
        }
        if let Some(agent) = &self.agent {
            session
                .check_agent_control(agent, operation)
                .map_err(ProposalError::Outcome)?;
        }
        self.control.terrain().check_cancelled()?;
        if session.revision() != self.revision {
            return Err(ProposalError::Outcome(Outcome::StaleRevision {
                expected: self.revision,
                actual: session.revision(),
            }));
        }
        self.source.check(session)?;
        Ok(())
    }
}
/// Report closure and Stop as such, whatever error the worker hit.
fn worker_error(
    document: &AgentDocumentControl,
    agent: Option<&AgentRunControl>,
    control: &MapExportControl,
    operation: &str,
    error: ProposalError,
) -> ProposalError {
    if document.is_closed() {
        return denied(operation, "host.document_closed_or_replaced");
    }
    if agent.is_some_and(AgentRunControl::is_stopped)
        || control.terrain().check_cancelled().is_err()
    {
        return ProposalError::Outcome(Outcome::Cancelled { job_id: None });
    }
    error
}
/// One measured CPU/Final render. The PNG is hashed and dropped.
struct Rendered {
    placement: carto_core::display_list::LabelDiagnostics,
    record: LabelPreviewRecord,
    labels: Vec<PlacedLabel>,
    glyphs: Vec<Vec<[[f32; 2]; 4]>>,
    collisions: Vec<LabelCollision>,
}
struct CachedPreview {
    rendered: Rendered,
    target: Target,
}
impl CachedPreview {
    fn check(&self, s: &Session, operation: &str) -> Result<(), ProposalError> {
        self.target.check(s, operation)
    }
}
/// The Session's one current preview; reset with the agent epoch.
#[derive(Default)]
pub(crate) struct LabelVisualLedger {
    preview: Option<Arc<CachedPreview>>,
}

pub struct LabelPreviewWork {
    fork: ProposalSession,
    database: Option<carto_data::DatabaseReadCapture>,
    target: Target,
    options: LabelPreviewOptions,
    preview_id: String,
}
pub struct CompletedLabelPreview {
    fork: ProposalSession,
    target: Target,
    rendered: Rendered,
}
impl LabelPreviewWork {
    pub fn run(self) -> Result<CompletedLabelPreview, ProposalError> {
        let document = self.target.document.clone();
        let agent = self.target.agent.clone();
        let control = self.target.control.clone();
        let result = (|| {
            let fork = self.fork.freeze(self.database)?;
            let mut rendered = measurement::render(
                &fork.before,
                &self.options,
                &self.target.control,
                &self.preview_id,
                self.target.revision,
            )?;
            rendered.record.preserved_count = rendered
                .labels
                .iter()
                .filter(|label| !fork.before.label_repair_eligible(&reference(label)))
                .count() as u32;
            Ok(CompletedLabelPreview {
                fork,
                target: self.target,
                rendered,
            })
        })();
        result.map_err(|error| {
            worker_error(
                &document,
                agent.as_ref(),
                &control,
                "label.preview.render",
                error,
            )
        })
    }
}
impl Session {
    pub fn capture_label_preview(
        &mut self,
        options: LabelPreviewOptions,
    ) -> Result<LabelPreviewWork, ProposalError> {
        if !(1..=1024).contains(&options.width) {
            return Err(invalid("/width", "Preview width must be 1 to 1024"));
        }
        if !(1..=1024).contains(&options.height) {
            return Err(invalid("/height", "Preview height must be 1 to 1024"));
        }
        let (fork, database) = self.capture_proposal_fork(self.revision())?;
        let target = Target::capture(self, "label.preview.render", fork.control.clone())?;
        Ok(LabelPreviewWork {
            fork,
            database,
            target,
            options,
            preview_id: uuid::Uuid::new_v4().to_string(),
        })
    }
    pub fn finish_label_preview(
        &mut self,
        completed: CompletedLabelPreview,
    ) -> Result<LabelPreview, ProposalError> {
        let document = completed.target.document.clone();
        let agent = completed.target.agent.clone();
        let control = completed.target.control.clone();
        self.finish_label_preview_checked(completed)
            .map_err(|error| {
                worker_error(
                    &document,
                    agent.as_ref(),
                    &control,
                    "label.preview.render",
                    error,
                )
            })
    }
    fn finish_label_preview_checked(
        &mut self,
        completed: CompletedLabelPreview,
    ) -> Result<LabelPreview, ProposalError> {
        let CompletedLabelPreview {
            fork,
            mut target,
            rendered,
        } = completed;
        target.check(self, "label.preview.render")?;
        target.release_worker_leases();
        fork.check(self)?;
        let record = rendered.record.clone();
        let next = Arc::new(CachedPreview { rendered, target });
        let document = next.target.document.clone();
        let agent = next.target.agent.clone();
        let revision = next.target.revision;
        let mut slot = self.label_visual.preview.take();
        let result = self.publish_captured_runtime_state(
            &document,
            agent.as_ref().map(|a| (a, revision)),
            || Ok(slot.replace(next)),
        );
        self.label_visual.preview = slot;
        // Shadow databases and render owners release outside publication.
        drop((result?, fork));
        Ok(LabelPreview { record })
    }
    fn cached_label_preview(
        &self,
        preview_id: &str,
        operation: &str,
    ) -> Result<Arc<CachedPreview>, ProposalError> {
        let preview = self
            .label_visual
            .preview
            .as_ref()
            .filter(|p| p.rendered.record.preview_id == preview_id)
            .ok_or_else(|| unavailable(operation))?;
        preview.check(self, operation)?;
        Ok(preview.clone())
    }
    /// The measured labels and glyph collisions of the current preview.
    /// Refused when the preview is unknown or its revision/sources moved.
    pub fn label_placement_diagnostics(
        &self,
        preview_id: &str,
    ) -> Result<LabelPlacementDiagnostics, ProposalError> {
        let preview = self.cached_label_preview(preview_id, "label.placed.list")?;
        Ok(LabelPlacementDiagnostics {
            placement: preview.rendered.placement.clone(),
            preview: preview.rendered.record.clone(),
            labels: preview.rendered.labels.clone(),
            collisions: preview.rendered.collisions.clone(),
        })
    }
}

struct OverlapInput {
    request: LabelOverlapRequest,
    preview: Arc<CachedPreview>,
    fork: ProposalSession,
    database: Option<carto_data::DatabaseReadCapture>,
    target: Target,
    eligible: BTreeSet<LabelRef>,
}
pub struct LabelOverlapWork(Box<OverlapInput>);
pub struct CompletedLabelOverlap(Box<search::Finished>);
impl LabelOverlapWork {
    pub fn run(self) -> Result<CompletedLabelOverlap, ProposalError> {
        let input = *self.0;
        let document = input.target.document.clone();
        let agent = input.target.agent.clone();
        let control = input.target.control.clone();
        search::run(input)
            .map(|finished| CompletedLabelOverlap(Box::new(finished)))
            .map_err(|error| worker_error(&document, agent.as_ref(), &control, BEGIN, error))
    }
}
impl Session {
    pub fn capture_label_overlap(
        &self,
        request: LabelOverlapRequest,
    ) -> Result<LabelOverlapWork, ProposalError> {
        if request.operation_id.trim().is_empty() || request.operation_id.chars().count() > 128 {
            return Err(invalid(
                "/operation_id",
                "A fresh operation ID has 1 to 128 characters",
            ));
        }
        if self.proposal(&request.operation_id).is_some()
            || self.change_set(&request.operation_id).is_some()
        {
            return Err(invalid(
                "/operation_id",
                "The operation ID was already used",
            ));
        }
        if !(1..=MAX_ITERATIONS).contains(&request.max_iterations) {
            return Err(invalid("/max_iterations", "Iterations must be 1 to 3"));
        }
        if request.layer_ids.is_empty() || request.layer_ids.len() > MAX_LAYERS {
            return Err(invalid(
                "/layer_ids",
                "Select 1 to 16 distinct vector layers",
            ));
        }
        let ids: BTreeSet<_> = request.layer_ids.iter().collect();
        if ids.len() != request.layer_ids.len() {
            return Err(invalid("/layer_ids", "Layer IDs must be unique"));
        }
        for id in &request.layer_ids {
            if Self::parse_id(id)?.to_string() != *id {
                return Err(invalid("/layer_ids", "Use canonical layer IDs"));
            }
            self.vector_style(id)?;
        }
        if !self.proposal_slot_empty() {
            return Err(denied(BEGIN, "label.proposal_pending"));
        }
        let preview = self.cached_label_preview(&request.preview_id, BEGIN)?;
        if let Some(agent) = self.active_agent_run() {
            self.check_agent_control(&agent, BEGIN)
                .map_err(ProposalError::Outcome)?;
            // The staged steps are label.override.set; the run must be allowed them.
            self.check_agent_scope_for_control(&agent, "label.override.set")
                .map_err(ProposalError::Outcome)?;
        }
        // A feature drawn twice (e.g. a multipart label) has no single anchor to move.
        let mut instances = BTreeMap::new();
        for label in &preview.rendered.labels {
            *instances.entry(reference(label)).or_insert(0usize) += 1;
        }
        let mut eligible = BTreeSet::new();
        for (label, count) in instances {
            if count != 1 || !ids.contains(&label.layer_id) {
                continue;
            }
            let table = self
                .project
                .layer(Self::parse_id(&label.layer_id)?)
                .is_some_and(|layer| {
                    matches!(
                        &layer.kind,
                        LayerKind::Vector {
                            source: carto_core::VectorSource::Table { .. },
                            ..
                        }
                    )
                });
            if table && self.label_repair_eligible(&label) {
                eligible.insert(label);
            }
        }
        let (fork, database) = self.capture_proposal_fork(self.revision())?;
        let target = Target::capture(self, BEGIN, fork.control.clone())?;
        Ok(LabelOverlapWork(Box::new(OverlapInput {
            request,
            preview,
            fork,
            database,
            target,
            eligible,
        })))
    }
    pub fn finish_label_overlap(
        &mut self,
        completed: CompletedLabelOverlap,
    ) -> Result<LabelOverlapReport, ProposalError> {
        let document = completed.0.target.document.clone();
        let agent = completed.0.target.agent.clone();
        let control = completed.0.target.control.clone();
        self.finish_label_overlap_checked(*completed.0)
            .map_err(|error| worker_error(&document, agent.as_ref(), &control, BEGIN, error))
    }
    fn finish_label_overlap_checked(
        &mut self,
        work: search::Finished,
    ) -> Result<LabelOverlapReport, ProposalError> {
        let search::Finished {
            request,
            preview,
            target,
            eligible,
            mut report,
            proposal,
        } = work;
        target.check(self, BEGIN)?;
        preview.check(self, BEGIN)?;
        if self.proposal(&request.operation_id).is_some()
            || self.change_set(&request.operation_id).is_some()
        {
            return Err(invalid(
                "/operation_id",
                "The operation ID was already used",
            ));
        }
        if !self.proposal_slot_empty() {
            return Err(denied(BEGIN, "label.proposal_pending"));
        }
        if eligible
            .iter()
            .any(|label| !self.label_repair_eligible(label))
        {
            return Err(denied(BEGIN, "label.protection_changed"));
        }
        if let Some(agent) = &target.agent {
            self.check_agent_scope_for_control(agent, "label.override.set")
                .map_err(ProposalError::Outcome)?;
        }
        if let Some(proposal) = proposal {
            report.proposal = Some(self.finish_proposal_begin(proposal)?);
        }
        Ok(report)
    }
}
#[derive(JsonSchema)]
#[allow(dead_code)]
#[schemars(transparent)]
struct LabelPreviewSide(#[schemars(range(min = 1, max = 1024))] u32);
#[derive(JsonSchema)]
#[allow(dead_code)]
#[schemars(
    transparent,
    description = "Optional exact current CPU/Final label preview identity."
)]
struct LabelPreviewId(Option<String>);
#[derive(JsonSchema)]
#[allow(dead_code)]
#[schemars(
    transparent,
    description = "Optional fitted map extent of the CPU/Final label preview."
)]
struct LabelPreviewExtent(Option<Bbox>);
/// `label.preview.render`'s result: the record only, never image bytes.
#[derive(JsonSchema)]
#[allow(dead_code)]
struct LabelPreviewReply {
    preview: LabelPreviewRecord,
}
#[derive(JsonSchema)]
#[allow(dead_code)]
struct LabelVisualSchemas {
    side: LabelPreviewSide,
    preview_id: LabelPreviewId,
    extent: LabelPreviewExtent,
    preview_result: LabelPreviewReply,
    options: LabelPreviewOptions,
    preview: LabelPreviewRecord,
    diagnostics: LabelPlacementDiagnostics,
    request: LabelOverlapRequest,
    report: LabelOverlapReport,
    placed_result: PlacedResult,
}
#[derive(JsonSchema)]
#[serde(untagged)]
#[allow(dead_code)]
enum PlacedResult {
    Legacy(Vec<PlacedLabel>),
    Preview(Box<LabelPlacementDiagnostics>),
}
pub(crate) fn schema_file_contents() -> String {
    let schema = schemars::generate::SchemaSettings::draft2020_12()
        .into_generator()
        .into_root_schema_for::<LabelVisualSchemas>();
    let mut text = serde_json::to_string_pretty(&schema).expect("label schema");
    text.push('\n');
    text
}
