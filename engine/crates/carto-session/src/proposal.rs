//! One unapplied, revision-bound proposal. Shadows never own live mutation authority.
use crate::map_export::{MapExportCapture, MapExportControl, MapExportOptions, MapPreviewSource};
use crate::{
    AgentDocumentControl, AgentRunControl, Bbox, ChangeSetError, ChangeSetOutcome, ChangeSetSpec,
    ChangeStep, DataVersion, InvokeTransport, Outcome, ReadScope, Session, SessionError,
    StepRecord,
};
use base64::Engine as _;
use carto_core::command::History;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::sync::{Arc, Mutex};

mod layout;
pub use layout::PageDetail;
pub(crate) use layout::ProofPage;
pub(crate) use layout::shadow as layout_shadow;
#[cfg(test)]
mod layout_tests;
mod retry;
mod source_proof;
use retry::RetryReceipt;
pub use retry::{CompletedProposalRetry, ProposalRetryInvocation};
mod collaboration;
use collaboration::{AppliedProposalProof, CompensationReceipt, ProposalDependencies};
pub use collaboration::{
    ProposalChangeRow, ProposalRetrySpec, ProposalRowRevertSpec, ProposalRowRevertState,
    ProposalStatus, ProposalValidity,
};

/// Proposal staging accepts project-only commands. Data edits remain direct tools.
macro_rules! proposal_steps {
    ($($variant:ident => $id:literal),* $(,)?) => {
        pub const PROPOSAL_STEP_ROWS:&[&str]=&[$($id),*];
        #[derive(JsonSchema)]
        #[allow(dead_code)]
        enum ProposalOperation {$(#[schemars(rename=$id)] $variant),*}
    }
}
proposal_steps! {
    LayerOpacitySet => "layer.opacity.set",
    LayerBlendSet => "layer.blend.set",
    LayerVisibilitySet => "layer.visibility.set",
    LayerNameSet => "layer.name.set",
    LayerScaleRangeSet => "layer.scale_range.set",
    LayerStyleSet => "layer.style.set",
    LabelOverrideSet => "label.override.set",
    LabelOverrideRemove => "label.override.remove",
    TerrainScaleSet => "terrain.scale.set",
    TerrainPipelineSet => "terrain.pipeline.set",
    TerrainNodeSet => "terrain.node.set",
    TerrainNodeSetParameter => "terrain.node.set_parameter",
    TerrainNodeSetPort => "terrain.node.set_port",
    TerrainNodeAdd => "terrain.node.add",
    TerrainNodeRemove => "terrain.node.remove",
    TerrainNodeMove => "terrain.node.move",
    TerrainNodeSetEnabled => "terrain.node.set_enabled",
    TerrainOutputSet => "terrain.output.set",
    TerrainPresetApply => "terrain.preset.apply",
    TerrainBuiltinPresetApply => "terrain.builtin_preset.apply",
    StyleSimpleSet => "style.simple.set",
    StyleRasterSet => "style.raster.set",
    StylePresetApply => "style.preset.apply",
    LabelLayerOverridesRemove => "label.layer_overrides.remove",
    LayerStyleSetPatch => "layer.style.set_patch",
    LabelSimpleSet => "label.simple.set",
    PageSetupSet => "page.setup.set",
    ArtworkSet => "art.node.set",
    TextSet => "art.text.set",
}
/// Step rows whose arguments `proposal.schema.json` spells out (#731), so a model
/// sees `{layer_id, fill, ...}` for a `style.simple.set` step rather than any
/// JSON. Small scalar rows only: every other step row stays in the catch-all
/// branch, whose arguments the engine validates against the row as before.
pub const SPELLED_STEP_ROWS: &[&str] = &[
    "style.simple.set",
    "layer.opacity.set",
    "layer.visibility.set",
    "layer.name.set",
    "layer.blend.set",
    "style.preset.apply",
    "label.override.remove",
    "label.layer_overrides.remove",
    "layer.style.set_patch",
    "label.simple.set",
];
/// One proposal step: an `operation`-tagged union with one branch per
/// [`SPELLED_STEP_ROWS`] row, whose `arguments` are that row's argument schema,
/// and one catch-all branch for the other [`PROPOSAL_STEP_ROWS`].
#[allow(dead_code)]
struct ProposalStep;
impl JsonSchema for ProposalStep {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "ProposalStep".into()
    }
    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        let mut branches = Vec::new();
        for id in SPELLED_STEP_ROWS {
            let Some(row) = crate::capabilities::find(id) else {
                continue;
            };
            let mut arguments = crate::capabilities::registry::build_argument_schema(row);
            if let Some(map) = arguments.as_object_mut() {
                map.remove("$schema");
                map.remove("title");
                if let Some(serde_json::Value::Object(defs)) = map.remove("$defs") {
                    let target = generator.definitions_mut();
                    for (name, def) in defs {
                        target.entry(name).or_insert(def);
                    }
                }
            }
            branches.push(json!({
                "type": "object",
                "properties": {
                    "operation": {"const": id},
                    "arguments": arguments,
                },
                "required": ["operation", "arguments"],
                "additionalProperties": false,
            }));
        }
        let rest: Vec<&str> = PROPOSAL_STEP_ROWS
            .iter()
            .copied()
            .filter(|id| !SPELLED_STEP_ROWS.contains(id))
            .collect();
        branches.push(json!({
            "type": "object",
            "properties": {
                "operation": {"type": "string", "enum": rest},
                "arguments": {
                    "type": "object",
                    "description": "That operation's arguments exactly as its direct tool takes them; layer.style.set needs a complete style with rules (not style.simple.get's flat shape); prefer style.simple.set for fill/stroke/width.",
                },
            },
            "required": ["operation", "arguments"],
            "additionalProperties": false,
        }));
        schemars::json_schema!({
            "description": "One step: an operation and exactly that operation's direct-tool arguments, e.g. {\"operation\":\"style.simple.set\",\"arguments\":{\"layer_id\":\"<id>\",\"fill\":\"#1d4e89\"}}.",
            "oneOf": branches,
        })
    }
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProposalSpec {
    pub operation_id: String,
    pub title: String,
    pub rationale: String,
    pub base_revision: u64,
    #[schemars(with = "Vec<ProposalStep>")]
    pub steps: Vec<ChangeStep>,
    /// Optional second complete layout treatment of the same page, starting from the same base.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Option<Vec<ProposalStep>>")]
    pub alternative_steps: Option<Vec<ChangeStep>>,
}
/// The [`ProposalSpec`] of an `agent.proposal.begin` call (#731). Its
/// `operation_id` is optional on that row: an absent or empty one is the
/// caller's per-call idempotency key (the assistant host's `op:<run>:<n>`), so
/// a model need not invent a key and a retried call stays idempotent. With
/// neither, the call is refused as `missing_required` at `/operation_id`, as
/// before.
pub(crate) fn spec_from_arguments(
    arguments: &crate::capabilities::registry::Arguments,
) -> Result<ProposalSpec, Outcome> {
    let mut values = arguments.values().clone();
    let given = values
        .get("operation_id")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|id| !id.trim().is_empty());
    if !given {
        let Some(key) = arguments.idempotency_key().filter(|key| !key.is_empty()) else {
            return Err(Outcome::problem(
                "/operation_id",
                "missing_required",
                "\"operation_id\" is a required property when the caller supplies no idempotency key",
            ));
        };
        values.insert("operation_id".into(), serde_json::Value::String(key.into()));
    }
    serde_json::from_value(serde_json::Value::Object(values))
        .map_err(|error| Outcome::problem("/", "proposal", error.to_string()))
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProposalState {
    Previewing,
    Applied,
    Discarded,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ProposalRecord {
    pub operation_id: String,
    pub title: String,
    pub rationale: String,
    pub document_id: String,
    pub base_revision: u64,
    pub state: ProposalState,
    pub steps: Vec<StepRecord>,
    pub committed_revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alternative_steps: Option<Vec<StepRecord>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chosen_variant: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProposalPreviewOptions {
    pub width: u32,
    pub height: u32,
    pub extent: Option<Bbox>,
}
pub struct ProposalPreview {
    pub record: ProposalRecord,
    pub width: u32,
    pub height: u32,
    pub extent: Bbox,
    pub before_png: Vec<u8>,
    pub after_png: Vec<u8>,
    pub alternative_png: Option<Vec<u8>>,
    _alternative: Option<crate::map_export::MapPreview>,
    pub warnings: Vec<String>,
    _before: crate::map_export::MapPreview,
    _after: crate::map_export::MapPreview,
    control: carto_terrain::TerrainReadControl,
}
impl ProposalPreview {
    pub(crate) fn transport(self, revision: u64) -> Result<InvokeTransport, SessionError> {
        let grant = self.control.reserve_bytes(
            ((self.before_png.len()
                + self.after_png.len()
                + self.alternative_png.as_ref().map_or(0, Vec::len)) as u64)
                .saturating_mul(6)
                .saturating_add(65536),
        )?;
        let mut result = json!({"record": self.record, "width":self.width,"height":self.height,"extent":self.extent,
            "before_png_base64":base64::engine::general_purpose::STANDARD.encode(&self.before_png),
            "after_png_base64":base64::engine::general_purpose::STANDARD.encode(&self.after_png),"warnings":self.warnings});
        if let Some(png) = self.alternative_png {
            result["alternative_png_base64"] =
                base64::engine::general_purpose::STANDARD.encode(png).into();
        }
        // Native reservations outlive base64/JSON construction.
        Ok(InvokeTransport::from_parts(
            Outcome::Success {
                revision,
                result,
                summary: "Proposal comparison; not applied".into(),
            },
            Some(Arc::new(grant)),
        ))
    }
}
#[derive(Debug)]
pub enum ProposalError {
    Outcome(Outcome),
    Session(SessionError),
}
impl From<carto_data::DataError> for ProposalError {
    fn from(value: carto_data::DataError) -> Self {
        Self::Session(value.into())
    }
}
impl From<carto_terrain::TerrainReadError> for ProposalError {
    fn from(value: carto_terrain::TerrainReadError) -> Self {
        Self::Session(value.into())
    }
}
impl From<SessionError> for ProposalError {
    fn from(value: SessionError) -> Self {
        Self::Session(value)
    }
}
impl std::fmt::Display for ProposalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Outcome(o) => write!(f, "{}", o.to_json()),
            Self::Session(e) => e.fmt(f),
        }
    }
}
impl std::error::Error for ProposalError {}
impl ProposalError {
    pub fn into_outcome(self) -> Outcome {
        match self {
            Self::Outcome(o) => o,
            Self::Session(e) => {
                let row = crate::capabilities::find("agent.proposal.begin").expect("proposal row");
                crate::invoke::outcome_of_error(row, &json!({}), e)
            }
        }
    }
}
fn invalid(path: &str, message: impl Into<String>) -> ProposalError {
    ProposalError::Outcome(Outcome::problem(path, "proposal", message))
}
fn denied(reason: &str) -> ProposalError {
    ProposalError::Outcome(Outcome::Denied {
        diagnostic: None,
        reason_code: reason.into(),
        scope: "agent.proposal".into(),
    })
}
fn changeset(spec: &ProposalSpec) -> ChangeSetSpec {
    ChangeSetSpec {
        operation_id: spec.operation_id.clone(),
        label: format!("Assistant: {}", spec.title.trim()),
        expected_revision: Some(spec.base_revision),
        reads: vec![ReadScope::Document],
        steps: spec.steps.clone(),
    }
}
fn stage(
    session: &mut Session,
    spec: &ProposalSpec,
) -> Result<crate::ChangeSetRecord, ProposalError> {
    session
        .prepare_change_set(changeset(spec), true)
        .map_err(|e| match e {
            ChangeSetError::Invalid(p) => ProposalError::Outcome(Outcome::validation(p)),
            ChangeSetError::Session(e) => e.into(),
        })?;
    let result = session.commit_prepared_change_set(&spec.operation_id, true)?;
    match result {
        ChangeSetOutcome::Committed(r) | ChangeSetOutcome::Unchanged(r) => Ok(r),
        other => Err(ProposalError::Outcome(other.into_outcome())),
    }
}
/// Opaque shadow state, independent caches, history and terrain lifecycle.
pub struct ProposalSession {
    pub(crate) before: Session,
    pub(crate) after: Session,
    alternative: Option<Box<Session>>,
    page: Option<carto_core::art::PageId>,
    alternative_pixels: Option<Vec<u8>>,
    document: AgentDocumentControl,
    source: MapPreviewSource,
    data: Option<DataVersion>,
    pub(crate) control: MapExportControl,
    spec: Option<ProposalSpec>,
    record: Option<ProposalRecord>,
    detail: Option<layout::ProofSet>,
    previewed: Option<(ProposalPreviewOptions, Vec<u8>)>,
    preview_memory: Option<carto_terrain::TerrainMemoryReservation>,
    dependencies: Option<ProposalDependencies>,
}
#[derive(Default)]
pub(crate) struct ProposalLedger {
    active: Option<Arc<Mutex<ProposalSession>>>,
    terminal: Vec<(
        ProposalSpec,
        ProposalRecord,
        Option<crate::ChangeSetRecord>,
        AgentDocumentControl,
    )>,
    retired: std::collections::BTreeSet<String>,
    applied: std::collections::BTreeMap<String, AppliedProposalProof>,
    compensations: Vec<CompensationReceipt>,
    retries: Vec<RetryReceipt>,
    retry_busy: Arc<std::sync::atomic::AtomicBool>,
}
impl Session {
    fn proposal_data(&self) -> Option<DataVersion> {
        self.db.as_ref().map(|db| DataVersion {
            database_id: db.id(),
            revision: self.data_revision,
        })
    }
    pub(crate) fn proposal_slot_empty(&self) -> bool {
        self.proposals.active.is_none()
    }
    pub(crate) fn proposal_shadow(&self) -> Session {
        let mut shadow = Session::new(self.project.name.clone());
        shadow.project = self.project.clone();
        shadow.history = History::new_at(self.revision());
        shadow.assets = self.assets.clone();
        shadow.terrain_assets = self.terrain_assets.clone();
        shadow.context = self.context.clone();
        shadow.package_dir = self.package_dir.clone();
        shadow.tile_cache_directory = self.tile_cache_directory.clone();
        shadow.package_working = self.package_working.clone();
        shadow
    }
    /// Freeze a base into independent project/history/data/render ownership.
    pub(crate) fn capture_proposal_fork(
        &self,
        base_revision: u64,
    ) -> Result<(ProposalSession, Option<carto_data::DatabaseReadCapture>), SessionError> {
        self.check_revision(Some(base_revision))?;
        let control = MapExportControl::preview()?;
        let before = self.proposal_shadow();
        let after = before.proposal_shadow();

        let fork = ProposalSession {
            before,
            after,
            alternative: None,
            alternative_pixels: None,
            page: None,
            document: self.agent_document_control(),
            source: self.map_output_source(&control)?,
            data: self.proposal_data(),
            control,
            spec: None,
            record: None,
            detail: None,
            previewed: None,
            preview_memory: None,
            dependencies: None,
        };
        Ok((
            fork,
            self.db
                .as_ref()
                .map(|db| db.capture_read_snapshot())
                .transpose()?,
        ))
    }
    pub fn fork_for_proposal(&self, base_revision: u64) -> Result<ProposalSession, SessionError> {
        let (fork, database) = self.capture_proposal_fork(base_revision)?;
        fork.freeze(database)
    }
    /// Validate and stage only in a shadow; no live History transaction is opened.
    fn validate_proposal_begin(
        &self,
        spec: &ProposalSpec,
    ) -> Result<Option<ProposalRecord>, ProposalError> {
        self.validate_proposal_candidate(spec, None)
    }
    fn validate_proposal_candidate(
        &self,
        spec: &ProposalSpec,
        replacing: Option<&Arc<Mutex<ProposalSession>>>,
    ) -> Result<Option<ProposalRecord>, ProposalError> {
        if spec.operation_id.trim().is_empty()
            || spec.operation_id.chars().count() > crate::changeset::MAX_OPERATION_ID_CHARS
        {
            return Err(invalid(
                "/operation_id",
                "Proposal ID must be 1 to 128 characters",
            ));
        }
        if spec.steps.is_empty() || spec.steps.len() > crate::changeset::MAX_STEPS {
            return Err(invalid("/steps", "A proposal has 1 to 64 steps"));
        }
        if spec.title.trim().is_empty()
            || format!("Assistant: {}", spec.title.trim()).chars().count()
                > crate::changeset::MAX_LABEL_CHARS
        {
            return Err(invalid(
                "/title",
                "Title must fit the 80-character Assistant Undo label",
            ));
        }
        if spec.rationale.trim().is_empty() || spec.rationale.len() > 2048 {
            return Err(invalid(
                "/rationale",
                "Rationale must be 1 to 2048 UTF-8 bytes",
            ));
        }
        if spec
            .steps
            .iter()
            .any(|step| !PROPOSAL_STEP_ROWS.contains(&step.operation.as_str()))
        {
            return Err(invalid(
                "/steps",
                "Proposal steps must be project-only reversible commands; view changes, data writes and external-file steps are unsupported",
            ));
        }
        if let Some(active) = self
            .proposals
            .active
            .as_ref()
            .filter(|active| replacing.is_none_or(|old| !Arc::ptr_eq(active, old)))
        {
            let active = active
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if active.spec.as_ref() == Some(spec) {
                active.check(self)?;
                return Ok(active.record.clone());
            }
            return Err(denied("proposal.already_previewing"));
        }
        if let Some((old, record, _, document)) = self
            .proposals
            .terminal
            .iter()
            .find(|(old, _, _, _)| old.operation_id == spec.operation_id)
        {
            if document.is_closed() || !document.same_document(&self.agent_document_control()) {
                return Err(denied("host.document_closed_or_replaced"));
            }
            if old == spec {
                return Ok(Some(record.clone()));
            }
            return Err(invalid(
                "/operation_id",
                "Proposal operation ID was already used",
            ));
        }
        if self.proposals.retired.contains(&spec.operation_id)
            || self
                .proposals
                .compensations
                .iter()
                .any(|r| r.spec.operation_id == spec.operation_id)
        {
            return Err(invalid(
                "/operation_id",
                "Proposal operation ID was retired",
            ));
        }
        spec.layout_page(self)?;
        if self.change_set(&spec.operation_id).is_some() {
            return Err(invalid(
                "/operation_id",
                "Operation ID already belongs to a change-set",
            ));
        }
        Ok(None)
    }
    pub(crate) fn capture_proposal_begin(
        &self,
        spec: ProposalSpec,
    ) -> Result<Result<ProposalBeginInvocation, ProposalRecord>, ProposalError> {
        if let Some(record) = self.validate_proposal_begin(&spec)? {
            return Ok(Err(record));
        }
        let (fork, database) = self.capture_proposal_fork(spec.base_revision)?;
        let agent = self.active_agent_run();
        let cancel = agent
            .as_ref()
            .map(|a| a.track_read_cancellation(fork.control.terrain().cancellation_token()))
            .transpose()?;
        Ok(Ok(ProposalBeginInvocation {
            fork,
            database,
            spec,
            agent,
            _cancel: cancel,
        }))
    }
    pub fn begin_proposal(&mut self, spec: ProposalSpec) -> Result<ProposalRecord, ProposalError> {
        match self.capture_proposal_begin(spec)? {
            Err(record) => Ok(record),
            Ok(work) => self.finish_proposal_begin(work.run()?),
        }
    }
    pub fn finish_proposal_begin(
        &mut self,
        completed: CompletedProposalBegin,
    ) -> Result<ProposalRecord, ProposalError> {
        completed.fork.check(self)?;
        if let Some(agent) = &completed.agent {
            self.check_agent_control(agent, "agent.proposal.begin")
                .map_err(ProposalError::Outcome)?;
        }
        let spec = completed.fork.spec.as_ref().expect("staged spec");
        if let Some(record) = self.validate_proposal_begin(spec)? {
            return Ok(record);
        }
        let record = completed.fork.record.clone().expect("staged record");
        let active = Arc::new(Mutex::new(completed.fork));
        // finish runs outside ambient agent dispatch; use originating run admission.
        let document = self.agent_document_control();
        let mut slot = self.proposals.active.take();
        let result = self.publish_captured_runtime_state(
            &document,
            completed.agent.as_ref().map(|a| (a, record.base_revision)),
            || {
                slot = Some(active);
                Ok(())
            },
        );
        self.proposals.active = slot;
        result?;
        Ok(record)
    }
    pub fn proposal(&self, operation_id: &str) -> Option<ProposalRecord> {
        self.proposals
            .active
            .as_ref()
            .and_then(|p| {
                let p = p.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                p.record
                    .as_ref()
                    .filter(|r| r.operation_id == operation_id)
                    .cloned()
            })
            .or_else(|| {
                self.proposals
                    .terminal
                    .iter()
                    .find(|(_, r, _, _)| r.operation_id == operation_id)
                    .map(|(_, r, _, _)| r.clone())
            })
    }
    pub(crate) fn capture_proposal_preview(
        &self,
        operation_id: &str,
        mut options: ProposalPreviewOptions,
    ) -> Result<ProposalPreviewInvocation, ProposalError> {
        let active = self
            .proposals
            .active
            .as_ref()
            .ok_or_else(|| invalid("/operation_id", "No proposal is previewing"))?
            .clone();
        let p = active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        p.check(self)?;
        if p.record
            .as_ref()
            .is_none_or(|r| r.operation_id != operation_id)
        {
            return Err(invalid("/operation_id", "Unknown proposal"));
        }
        if options.width == 0
            || options.height == 0
            || options.width > 1024
            || options.height > 1024
        {
            return Err(invalid("/width", "Preview dimensions must be 1 to 1024"));
        }
        let extent = options.extent.unwrap_or(p.before.project.view.extent);
        options.extent = Some(extent);
        let map = MapExportOptions {
            size: crate::ExportSize::Pixels {
                width: options.width,
                height: options.height,
                dpi: 72.,
            },
            extent: Some(extent),
            ..crate::RasterExportOptions::default().into()
        };
        // Each read owns a fresh cancellation token on the shared process
        // budget. Stopping one read must not poison the proposal retained
        // for retry, or a later Apply after a successful new preview.
        let read = MapExportControl::preview()?;
        debug_assert!(read.terrain().same_budget(p.control.terrain()));
        let maps = if p.page.is_some() {
            None
        } else {
            let capture = |s: &Session| {
                s.capture_map_preview(map, &read).map(|capture| {
                    capture.with_url_resolver(crate::terrain::local_only_url_resolver())
                })
            };
            Some(Box::new((capture(&p.before)?, capture(&p.after)?)))
        };
        let agent = self.active_agent_run();
        let cancel = agent
            .as_ref()
            .map(|a| a.track_read_cancellation(read.terrain().cancellation_token()))
            .transpose()?;
        drop(p);
        Ok(ProposalPreviewInvocation {
            read,
            active,
            maps,
            options,
            extent,
            agent,
            _cancel: cancel,
        })
    }
    pub fn preview_proposal(
        &self,
        operation_id: &str,
        options: ProposalPreviewOptions,
    ) -> Result<ProposalPreview, ProposalError> {
        let completed = self
            .capture_proposal_preview(operation_id, options)?
            .run()?;
        self.finish_proposal_preview(completed)
    }
    pub fn apply_proposal(
        &mut self,
        operation_id: &str,
    ) -> Result<ChangeSetOutcome, ProposalError> {
        self.apply_proposal_variant(operation_id, None)
    }

    /// Accept only the reviewed treatment. A two-way comparison has no implicit default.
    pub fn apply_proposal_variant(
        &mut self,
        operation_id: &str,
        variant: Option<&str>,
    ) -> Result<ChangeSetOutcome, ProposalError> {
        self.apply_reviewed_variant(operation_id, variant, None)
    }

    /// The manual host can accept just the two prepared typography changes
    /// per variant. A model cannot submit its own label or declare authorship.
    pub fn apply_manual_title_variant(
        &mut self,
        operation_id: &str,
        variant: &str,
        title_id: &str,
        revision: u64,
    ) -> Result<Outcome, SessionError> {
        let mismatch =
            || SessionError::Other("The title comparison changed. Review the current page.".into());
        let record = self.proposal(operation_id).ok_or_else(mismatch)?;
        let alternative = record.alternative_steps.as_ref().ok_or_else(mismatch)?;
        let matches = |steps: &[StepRecord]| {
            let [size, ink] = steps else { return false };
            let target = |s: &StepRecord| {
                s.arguments.as_object().is_some_and(|args| {
                    args.len() == 2
                        && args.get("art_id").and_then(serde_json::Value::as_str) == Some(title_id)
                })
            };
            target(size)
                && target(ink)
                && size.operation == "art.text.set"
                && size.arguments["font"].as_object().is_some_and(|font| {
                    font.len() == 1
                        && font
                            .get("size_pt")
                            .is_some_and(serde_json::Value::is_number)
                })
                && ink.operation == "art.node.set"
                && ink.arguments["fill"].is_string()
        };
        if self.change_origin() != crate::ChangeOrigin::Manual
            || record.base_revision != revision
            || revision != self.revision()
            || !matches!(variant, "A" | "B")
            || !matches(&record.steps)
            || !matches(alternative)
        {
            return Err(mismatch());
        }
        let label = format!("Apply Title Treatment {variant}");
        Ok(
            match self.apply_reviewed_variant(operation_id, Some(variant), Some(label)) {
                Ok(result) => result.into_outcome(),
                Err(error) => error.into_outcome(),
            },
        )
    }

    fn apply_reviewed_variant(
        &mut self,
        operation_id: &str,
        variant: Option<&str>,
        manual_label: Option<String>,
    ) -> Result<ChangeSetOutcome, ProposalError> {
        if let Some((_, record, Some(result), document)) = self
            .proposals
            .terminal
            .iter()
            .find(|(_, r, _, _)| r.operation_id == operation_id)
        {
            if document.is_closed() || !document.same_document(&self.agent_document_control()) {
                return Err(denied("host.document_closed_or_replaced"));
            }
            if record.chosen_variant.as_deref() != variant {
                return Err(invalid(
                    "/variant",
                    "A different treatment has already been applied",
                ));
            }
            return Ok(ChangeSetOutcome::AlreadyCommitted(result.clone()));
        }
        let active = self
            .proposals
            .active
            .as_ref()
            .ok_or_else(|| invalid("/operation_id", "No proposal is previewing"))?
            .clone();
        let p = active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        p.check(self)?;
        let spec = p.spec.clone().expect("staged spec");
        if spec.operation_id != operation_id {
            return Err(invalid("/operation_id", "Unknown proposal"));
        }
        if p.previewed.is_none() {
            return Err(invalid(
                "/operation_id",
                "Render the proposal before applying it",
            ));
        }
        let (preview_options, preview_pixels) = p.previewed.as_ref().expect("preview checked");
        let mut expected = p.record.clone().expect("staged record");
        let mut choice = spec.clone();
        let preview_pixels = match (
            variant,
            choice.alternative_steps.take(),
            expected.alternative_steps.take(),
        ) {
            (None, None, None) | (Some("A"), Some(_), Some(_)) => preview_pixels,
            (Some("B"), Some(steps), Some(rows)) => {
                choice.steps = steps;
                expected.steps = rows;
                p.alternative_pixels
                    .as_ref()
                    .ok_or_else(|| invalid("/variant", "Render B before applying it"))?
            }
            _ => {
                return Err(invalid(
                    "/variant",
                    "Choose A or B for a two-treatment proposal only",
                ));
            }
        };
        expected.chosen_variant = variant.map(str::to_owned);
        let mut current = self.proposal_shadow();
        if let Some(db) = &p.before.db {
            current.data.set(db.try_clone()?);
            current.db = Some(db.try_clone()?);
        }
        let verified = stage(&mut current, &choice)?;
        if verified.steps.len() != expected.steps.len()
            || verified.steps.iter().zip(&expected.steps).any(|(a, b)| {
                a.path != b.path
                    || a.before != b.before
                    || a.after != b.after
                    || a.arguments != b.arguments
            })
        {
            return Err(invalid(
                "/steps",
                "Prepared writes changed; discard and propose again",
            ));
        }
        // Re-open physical inputs through the shared immutable map path before
        // publication. A source that produces a different result cannot be applied.
        let map = MapExportOptions {
            size: crate::ExportSize::Pixels {
                width: preview_options.width,
                height: preview_options.height,
                dpi: 72.,
            },
            extent: preview_options.extent,
            ..crate::RasterExportOptions::default().into()
        };
        let image = if let Some(page) = p.page {
            crate::map_export::MapPreview::layout_page(
                &current,
                page,
                false,
                preview_options.width,
                preview_options.height,
                p.control.terrain(),
                None,
            )?
        } else {
            current
                .finish_map_preview(
                    current
                        .capture_map_preview(map, &p.control)?
                        .with_url_resolver(crate::terrain::local_only_url_resolver())
                        .prepare()?,
                )?
                .render_preview()?
        };
        if image.png() != Some(preview_pixels.as_slice()) {
            return Err(invalid(
                "/steps",
                "Preview sources changed; discard and propose again",
            ));
        }
        // Re-run the shared preparers against actual current constraints/locks.
        // A document-only read plus check() refuses every moved base.
        let mut accepted = changeset(&choice);
        if let Some(label) = manual_label {
            accepted.label = label;
        }
        self.prepare_change_set(accepted, true)
            .map_err(|e| match e {
                ChangeSetError::Invalid(p) => ProposalError::Outcome(Outcome::validation(p)),
                ChangeSetError::Session(e) => e.into(),
            })?;
        let prepared = self.change_set(operation_id).expect("prepared change-set");
        if prepared.steps.len() != expected.steps.len()
            || prepared.steps.iter().zip(&expected.steps).any(|(a, b)| {
                a.path != b.path || a.before != b.before || a.arguments != b.arguments
            })
        {
            return Err(invalid(
                "/steps",
                "Prepared writes changed; discard and propose again",
            ));
        }
        drop(p);
        let result = self.commit_prepared_change_set(operation_id, true)?;
        if matches!(
            result,
            ChangeSetOutcome::Committed(_) | ChangeSetOutcome::Unchanged(_)
        ) {
            let record = result.record().clone();
            let mut proposal = expected;
            proposal.state = ProposalState::Applied;
            proposal.committed_revision = record.committed_revision;
            if let (Some(revision), Some(step_id)) =
                (record.committed_revision, self.history.undo_step_id())
            {
                self.proposals.applied.insert(
                    operation_id.to_string(),
                    AppliedProposalProof {
                        document: self.agent_document_control(),
                        revision,
                        step_id,
                        dependencies: ProposalDependencies::capture(
                            self,
                            &record.steps,
                            self.proposal_data(),
                        ),
                    },
                );
            }
            self.proposals.active = None;
            self.retain_proposal(spec, proposal, Some(record));
        }
        Ok(result)
    }
    pub fn cancel_proposal(&mut self, operation_id: &str) -> Result<ProposalRecord, ProposalError> {
        if let Some((_, record, _, _)) = self
            .proposals
            .terminal
            .iter()
            .find(|(_, r, _, _)| r.operation_id == operation_id)
        {
            return Ok(record.clone());
        }
        let active = self
            .proposals
            .active
            .as_ref()
            .ok_or_else(|| invalid("/operation_id", "No proposal is previewing"))?
            .clone();
        let p = active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if p.record
            .as_ref()
            .is_none_or(|r| r.operation_id != operation_id)
        {
            return Err(invalid("/operation_id", "Unknown proposal"));
        }
        let spec = p.spec.clone().expect("staged spec");
        let mut record = p.record.clone().expect("staged record");
        record.state = ProposalState::Discarded;
        drop(p);
        let displaced = self.publish_agent_state(|s| s.proposals.active.take())?;
        drop(displaced);
        self.retain_proposal(spec, record.clone(), None);
        Ok(record)
    }
    fn retain_proposal(
        &mut self,
        spec: ProposalSpec,
        record: ProposalRecord,
        result: Option<crate::ChangeSetRecord>,
    ) {
        self.proposals
            .terminal
            .push((spec, record, result, self.agent_document_control()));
        if self.proposals.terminal.len() > 64 {
            let (old, _, _, _) = self.proposals.terminal.remove(0);
            self.proposals.applied.remove(&old.operation_id);
            self.proposals.retired.insert(old.operation_id);
        }
    }
    /// Exact-origin completion for the off-lock proposal preview transport.
    pub fn finish_proposal_preview_invocation(
        &self,
        completed: CompletedProposalPreview,
    ) -> InvokeTransport {
        match self.finish_proposal_preview(completed) {
            Ok(preview) => match preview.transport(self.revision()) {
                Ok(transport) => transport,
                Err(error) => ProposalError::from(error).into_outcome().into(),
            },
            Err(error) => error.into_outcome().into(),
        }
    }
    pub(crate) fn finish_proposal_preview(
        &self,
        completed: CompletedProposalPreview,
    ) -> Result<ProposalPreview, ProposalError> {
        let p = completed
            .active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        p.check(self)?;
        if self
            .proposals
            .active
            .as_ref()
            .is_none_or(|active| !Arc::ptr_eq(active, &completed.active))
        {
            return Err(denied("proposal.discarded"));
        }
        if let Some(agent) = &completed.agent {
            self.check_agent_control(agent, "agent.proposal.preview")
                .map_err(ProposalError::Outcome)?;
        }
        let mut warnings = completed.before.warnings.clone();
        warnings.extend(completed.after.warnings.clone());
        if let Some(alternative) = &completed.alternative {
            warnings.extend(alternative.warnings.iter().cloned());
        }
        let preview = ProposalPreview {
            record: p.record.clone().expect("staged record"),
            width: completed.options.width,
            height: completed.options.height,
            extent: completed.extent,
            before_png: completed.before.png().unwrap_or_default().to_vec(),
            after_png: completed.after.png().unwrap_or_default().to_vec(),
            alternative_png: completed
                .alternative
                .as_ref()
                .and_then(|image| image.png())
                .map(<[u8]>::to_vec),
            _alternative: completed.alternative,
            warnings,
            control: p.control.terrain().clone(),
            _before: completed.before,
            _after: completed.after,
        };
        drop(p);
        let mut p = completed
            .active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let memory = p.control.terrain().reserve_bytes(
            (preview.after_png.len() + preview.alternative_png.as_ref().map_or(0, Vec::len)) as u64,
        )?;
        let alternative = preview.alternative_png.clone();
        let pixels = preview.after_png.clone();
        let document = p.document.clone();
        let revision = p.before.revision();
        let displaced = self.publish_captured_runtime_state(
            &document,
            completed.agent.as_ref().map(|agent| (agent, revision)),
            || {
                Ok((
                    std::mem::replace(&mut p.detail, layout::ProofSet::capture(&preview)),
                    p.previewed.replace((completed.options, pixels)),
                    std::mem::replace(&mut p.alternative_pixels, alternative),
                    p.preview_memory.replace(memory),
                ))
            },
        )?;
        drop(displaced);
        Ok(preview)
    }
}
impl ProposalSession {
    pub(crate) fn freeze(
        mut self,
        database: Option<carto_data::DatabaseReadCapture>,
    ) -> Result<Self, SessionError> {
        if let Some(database) = database {
            let directory = Arc::new(
                crate::native_resources::retained_directory("carto-proposal-")
                    .map_err(|e| SessionError::Other(e.to_string()))?,
            );
            let path = directory.path().join("snapshot.duckdb");
            let mut frozen = database.copy_to_file(&path, self.control.terrain())?;
            frozen.retain_directory(directory);
            self.before.data.set(frozen.try_clone()?);
            self.after.data.set(frozen.try_clone()?);
            self.after.db = Some(frozen.try_clone()?);
            self.before.db = Some(frozen);
        }
        Ok(self)
    }
    pub(crate) fn check(&self, live: &Session) -> Result<(), ProposalError> {
        if self.document.is_closed() || !self.document.same_document(&live.agent_document_control())
        {
            return Err(denied("host.document_closed_or_replaced"));
        }
        let base = self.before.revision();
        if live.revision() != base {
            return Err(ProposalError::Outcome(Outcome::StaleRevision {
                expected: base,
                actual: live.revision(),
            }));
        }
        if self.data != live.proposal_data() {
            return Err(invalid(
                "/base_revision",
                "Document data changed; discard and propose again",
            ));
        }
        if self.page.is_some()
            && self
                .dependencies
                .as_ref()
                .is_some_and(|deps| !deps.globals_match(live))
        {
            return Err(invalid(
                "/steps",
                "Layout constraints changed. Review the current page again.",
            ));
        }
        self.source.check(live)?;
        self.control.terrain().check_cancelled()?;
        Ok(())
    }
}
/// Immutable pair of captures; SQL and encoding run outside Engine.session.
pub struct ProposalPreviewInvocation {
    read: MapExportControl,
    active: Arc<Mutex<ProposalSession>>,
    maps: Option<Box<(MapExportCapture, MapExportCapture)>>,
    options: ProposalPreviewOptions,
    extent: Bbox,
    agent: Option<AgentRunControl>,
    _cancel: Option<crate::agent_control::AgentReadCancellationLease>,
}
pub struct CompletedProposalPreview {
    active: Arc<Mutex<ProposalSession>>,
    before: crate::map_export::MapPreview,
    after: crate::map_export::MapPreview,
    alternative: Option<crate::map_export::MapPreview>,
    options: ProposalPreviewOptions,
    extent: Bbox,
    agent: Option<AgentRunControl>,
    _cancel: Option<crate::agent_control::AgentReadCancellationLease>,
}
impl ProposalPreviewInvocation {
    pub fn run(self) -> Result<CompletedProposalPreview, ProposalError> {
        let (before, after, alternative) = if let Some(maps) = self.maps {
            let (before, after) = *maps;
            // Both captures already share the frozen revision. Render one at
            // a time so the first Final scene and terrain workspace are gone
            // before the second is prepared. Only the PNG and its grant stay.
            let render = |capture: MapExportCapture, shadow: fn(&ProposalSession) -> &Session| {
                let prepared = capture.prepare()?;
                let job = {
                    let p = self
                        .active
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    shadow(&p).finish_map_preview(prepared)?
                };
                job.render_preview()
            };
            (
                render(before, |p| &p.before)?,
                render(after, |p| &p.after)?,
                None,
            )
        } else {
            let comparison = {
                let p = self
                    .active
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                layout::PageComparison::capture(&p, self.read.terrain())?
            };
            comparison.render(&self.options)?
        };
        Ok(CompletedProposalPreview {
            active: self.active,
            before,
            after,
            alternative,
            options: self.options,
            extent: self.extent,
            agent: self.agent,
            _cancel: self._cancel,
        })
    }
}
#[derive(JsonSchema)]
#[allow(dead_code)]
struct ProposalSchemas {
    spec: ProposalSpec,
    record: ProposalRecord,
    options: ProposalPreviewOptions,
    status: ProposalStatus,
    retry: ProposalRetrySpec,
    row_revert: ProposalRowRevertSpec,
}
pub(crate) fn schema_file_contents() -> String {
    let mut text = serde_json::to_string_pretty(&schemars::schema_for!(ProposalSchemas))
        .expect("proposal schema");
    text.push('\n');
    text
}
#[cfg(test)]
mod collaboration_tests;
#[cfg(test)]
mod linked_source_tests;
#[cfg(test)]
mod tests;

/// Captured staging work: database copy and shadow commands execute off-lock.
pub struct ProposalBeginInvocation {
    fork: ProposalSession,
    database: Option<carto_data::DatabaseReadCapture>,
    spec: ProposalSpec,
    agent: Option<AgentRunControl>,
    _cancel: Option<crate::agent_control::AgentReadCancellationLease>,
}
pub struct CompletedProposalBegin {
    fork: ProposalSession,
    agent: Option<AgentRunControl>,
    _cancel: Option<crate::agent_control::AgentReadCancellationLease>,
}
impl ProposalBeginInvocation {
    pub fn run(self) -> Result<CompletedProposalBegin, ProposalError> {
        let mut fork = self.fork.freeze(self.database)?;
        fork.page = self.spec.layout_page(&fork.before)?;
        let staged = stage(&mut fork.after, &self.spec)?;
        let alternative_steps = if let Some(alternative) = &self.spec.alternative_steps {
            let mut session = layout::shadow(&fork.before)?;
            let second = stage(
                &mut session,
                &ProposalSpec {
                    steps: alternative.clone(),
                    alternative_steps: None,
                    ..self.spec.clone()
                },
            )?;
            if session.project.pages == fork.after.project.pages {
                return Err(invalid(
                    "/alternative_steps",
                    "The two proposals must differ.",
                ));
            }
            fork.alternative = Some(Box::new(session));
            Some(second.steps)
        } else {
            None
        };
        for step in &staged.steps {
            if matches!(
                step.operation.as_str(),
                "terrain.preset.apply" | "terrain.builtin_preset.apply"
            ) {
                let node_count = |value: &serde_json::Value| {
                    value
                        .pointer("/pipeline/nodes")
                        .and_then(serde_json::Value::as_array)
                        .map_or(0, Vec::len)
                };
                if step
                    .after
                    .as_ref()
                    .is_some_and(|after| node_count(after) > node_count(&step.before))
                {
                    return Err(invalid(
                        "/steps",
                        "This preset would create fresh node IDs on replay. Propose terrain.pipeline.set with explicit durable node IDs instead.",
                    ));
                }
            }
        }
        fork.record = Some(ProposalRecord {
            operation_id: self.spec.operation_id.clone(),
            title: self.spec.title.clone(),
            rationale: self.spec.rationale.clone(),
            document_id: fork.before.document_id().to_string(),
            base_revision: self.spec.base_revision,
            state: ProposalState::Previewing,
            steps: staged.steps,
            alternative_steps,
            chosen_variant: None,
            committed_revision: None,
        });
        let record = fork.record.as_ref().expect("staged record");
        let dependencies: Vec<_> = record
            .steps
            .iter()
            .chain(record.alternative_steps.iter().flatten())
            .cloned()
            .collect();
        fork.dependencies = Some(ProposalDependencies::capture(
            &fork.before,
            &dependencies,
            fork.data,
        ));
        fork.spec = Some(self.spec);
        Ok(CompletedProposalBegin {
            fork,
            agent: self.agent,
            _cancel: self._cancel,
        })
    }
}

impl ProposalSession {
    /// Stage the label search's final values as an ordinary proposal on a
    /// fresh shadow of the frozen base; the search's trial history is dropped.
    pub(crate) fn stage_label_result(
        mut self,
        spec: ProposalSpec,
        agent: Option<AgentRunControl>,
    ) -> Result<CompletedProposalBegin, ProposalError> {
        let mut after = self.before.proposal_shadow();
        if let Some(db) = &self.before.db {
            after.data.set(db.try_clone()?);
            after.db = Some(db.try_clone()?);
        }
        self.after = after;
        ProposalBeginInvocation {
            fork: self,
            database: None,
            spec,
            agent,
            _cancel: None,
        }
        .run()
    }
}
impl CompletedProposalBegin {
    pub(crate) fn record(&self) -> &ProposalRecord {
        self.fork.record.as_ref().expect("staged record")
    }
}
