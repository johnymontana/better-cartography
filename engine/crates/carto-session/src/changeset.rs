//! Revision-aware agent commits (#44, ADR 0012): prepared change-sets,
//! their preconditions, the one-transaction commit and the compensating
//! revert.
//!
//! An agent edit is prepared, then committed, in two short calls with
//! inference, downloads, renders and the user's answers in between, so no
//! [`History`](carto_core::command::History) transaction spans a wait:
//!
//! 1. [`Session::begin_change_set`] validates a [`ChangeSetSpec`] (each
//!    step's arguments against its manifest row, the same schema `invoke`
//!    uses) and runs each step's preparer, which holds the direct
//!    `Session` call's own checks (`prepare_<name>`: value ranges, parsing,
//!    style validation, locks, the unchanged test). Nothing is applied: it
//!    records the document id, the revision it prepared at, each write
//!    target's layer revision and value before, and each read scope's
//!    revision. It opens no transaction, commits nothing and emits no
//!    change event. A raster style step reads the raster's metadata to
//!    validate the band count, as `Session::set_raster_style` does, while
//!    the caller holds the session (the app's engine lock).
//! 2. [`Session::commit_change_set`] checks the preconditions under the
//!    same lock: the document is the one prepared against; when the
//!    revision moved, a document read scope is a conflict, a read layer
//!    whose revision moved is one, a removed write target is one, and a
//!    write target whose value is no longer the one prepared against is
//!    one, while an unrelated edit (the layer's revision moved, the value
//!    did not) is preserved. Every conflict is collected and nothing is
//!    applied. Otherwise each step is prepared again (so a lock taken since
//!    is refused exactly as the direct call refuses it) and every command
//!    runs in exactly one `History::transaction_for`, labelled with the
//!    spec's label and tagged with its operation id: one undo step, one
//!    revision, one change event. A command that fails reverts the others
//!    (the record is `failed`); when reverting fails as well, the
//!    revision has moved and the record is `integrity_error`, with the
//!    values found kept as evidence.
//! 3. [`Session::revert_change_set`] restores each step's value before
//!    only where the current value is still the one the change-set wrote.
//!    Any other value (the user changed it since) is a conflict and nothing
//!    is reverted: blue → agent red → user green keeps green. The
//!    compensation is prepared through the same preparers and committed as
//!    one transaction labelled `Revert <label>` with operation id
//!    `<operation id>/revert`. The state follows the values, not the
//!    calls: after the user undoes the commit by hand nothing is reverted
//!    and the record stays `committed`, so a redo followed by a revert
//!    still reverts; a `reverted` record whose revert the user undid
//!    (its values are the change-set's again) reverts again.
//!
//! Operation ids make retries safe: a repeated `begin` with the same spec
//! returns the existing record, with a different one is refused
//! (`operation_id_reused`), and a repeated `commit` reports the committed
//! record (`AlreadyCommitted`) without applying anything again. The ledger
//! is session memory (never in `project.json`), bounded to
//! [`LEDGER_CAPACITY`] records, terminal ones evicted first; an evicted
//! record's operation id is remembered, and a `begin` that reuses it is
//! refused (`operation_id_reused`) rather than prepared and committed a
//! second time. Save As keeps the session's history, so it carries the
//! committed records over to the new identity (they can still be
//! reverted), while a prepared one is `document_replaced`. Revert to Saved
//! retains the same document's inspection/retry records, invalidates every old
//! incarnation's edit authority and releases its column snapshots; commit and
//! revert then report `document_replaced` before any terminal fast path.
//! Opening another document clears the old document's records and retry keys.
//!
//! The step vocabulary ([`STEP_ROWS`]) is the project-only rows backed by
//! one `Command` each. Tree moves and grouping, CRS and terrain edits, and
//! the data edits other than `data.column.add`, `data.column.set` and `data.join.apply`
//! are refused at `begin` until their adapter issues (#326/#327) add a
//! preparer here and the row to [`STEP_ROWS`]; the invoke handlers of
//! these rows call the same `prepare_<name>` methods. A revert may also use
//! the rows of [`REVERT_PREPARERS`], which `begin` refuses.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use carto_core::command::{Command, CommandError};
use carto_core::project::{LabelOverride, LayerId};

use crate::capabilities::{
    self,
    registry::{self, Arguments, Registry},
};
use crate::data_commands::ColumnSnapshot;
use crate::invoke::{Outcome, ValidationProblem};
use crate::{Bbox, Session, SessionError};

mod inverse;
pub(crate) mod layout;
use inverse::inverse;
#[cfg(test)]
mod replacement_tests;

/// The manifest rows a change-set step may name: project-only, reversible
/// edits backed by one `Command` each.
pub const STEP_ROWS: &[&str] = &[
    "layer.opacity.set",
    "layer.blend.set",
    "layer.visibility.set",
    "layer.name.set",
    "layer.scale_range.set",
    "layer.style.set",
    "label.override.set",
    "label.override.remove",
    "view.extent.set",
    // Terrain v1 (#328): each writes the layer's `/terrain` value.
    "terrain.scale.set",
    "terrain.pipeline.set",
    "terrain.node.set",
    "terrain.node.set_parameter",
    "terrain.node.set_port",
    "terrain.node.add",
    "terrain.node.remove",
    "terrain.node.move",
    "terrain.node.set_enabled",
    "terrain.output.set",
    "terrain.preset.apply",
    "terrain.builtin_preset.apply",
    "style.simple.set",
    "style.raster.set",
    "style.preset.apply",
    "label.layer_overrides.remove",
    "layer.style.set_patch",
    "label.simple.set",
    "data.column.add",
    "data.column.set",
    "data.join.apply",
];

/// How many records the ledger keeps.
pub const LEDGER_CAPACITY: usize = 64;
/// The longest label, in characters.
pub const MAX_LABEL_CHARS: usize = 80;
/// The longest operation id, in characters.
pub const MAX_OPERATION_ID_CHARS: usize = 128;
/// The most steps in one change-set.
pub const MAX_STEPS: usize = 64;

/// History/compensation restores document model and its working data. Issued
/// filesystem effects are separate jobs/checkpoints and are never undone by it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum ChangeSetRollbackScope {
    #[default]
    DocumentOnly,
}

/// A change-set to prepare: the agent's edit as a bounded group of steps.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ChangeSetSpec {
    /// The caller's id for the operation (#324's operation key): a retry
    /// with the same id and spec returns the existing record.
    pub operation_id: String,
    /// The Undo menu's name for the commit, 1 to 80 characters.
    pub label: String,
    /// The project revision the steps were built against; refused as a
    /// stale revision at `begin` when the project is elsewhere.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_revision: Option<u64>,
    /// What the steps were decided from, checked again at commit.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reads: Vec<ReadScope>,
    /// The edits, applied in order as one undo step.
    pub steps: Vec<ChangeStep>,
}

/// One edit: a row of [`STEP_ROWS`] with exactly that row's arguments.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ChangeStep {
    /// A manifest row id of [`STEP_ROWS`], e.g. `layer.opacity.set`.
    pub operation: String,
    /// The row's arguments, validated against its argument schema. JSON text
    /// of an object is read as that object (#731: a model given a JSON-text
    /// schema writes one); any other string stays a string, which validation
    /// refuses as `type` at `/steps/<i>/arguments`.
    #[serde(default = "empty_object", deserialize_with = "object_or_json_text")]
    pub arguments: Value,
}

fn empty_object() -> Value {
    Value::Object(Map::new())
}

fn object_or_json_text<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Value, D::Error> {
    let value = Value::deserialize(deserializer)?;
    Ok(match value {
        Value::String(text) => match serde_json::from_str::<Value>(&text) {
            Ok(object @ Value::Object(_)) => object,
            _ => Value::String(text),
        },
        other => other,
    })
}

/// State the agent read to decide the steps: a change to it since `begin`
/// is a conflict at commit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ReadScope {
    /// Anything in the document: the conservative fallback.
    Document,
    /// One layer (its tree row, style, labels, terrain or data).
    Layer { layer_id: String },
}

/// What `commit` checks, as [`ChangeSetRecord::preconditions`] lists it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Precondition {
    /// The document is still the one prepared against.
    Document { document_id: String },
    /// A read scope is still at its revision.
    Read { scope: ReadScope, revision: u64 },
    /// A step's target still has the value it had at `begin`.
    Value {
        step: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        layer_id: Option<String>,
        path: String,
        expected: Value,
    },
}

/// Why a commit or revert did not run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ConflictKind {
    /// Another document (or a reopened copy of this one) replaced the one
    /// prepared against.
    DocumentReplaced,
    /// A read scope changed.
    ReadChanged,
    /// A step's target was removed.
    TargetRemoved,
    /// A step's target holds another value than the one expected.
    ValueChanged,
}

/// One conflict.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Conflict {
    /// The step it is about; `None` for the document or a read scope.
    pub step: Option<usize>,
    pub kind: ConflictKind,
    /// The step's value path (`/opacity`), or `/reads/<i>` for a read.
    pub path: Option<String>,
    /// What was expected: the value before (commit), the value written
    /// (revert), or a revision or document id.
    pub expected: Option<Value>,
    /// What was found.
    pub actual: Option<Value>,
    /// The project revision it was found at.
    pub revision: u64,
}

/// Where a change-set is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ChangeSetState {
    /// Prepared; nothing applied.
    Prepared,
    /// Committed as one undo step.
    Committed,
    /// Every step was a no-op; nothing committed.
    Unchanged,
    /// Cancelled before commit; nothing applied.
    Cancelled,
    /// A precondition failed; nothing applied (see `conflicts`).
    Conflict,
    /// Committed, then reverted by a compensating commit.
    Reverted,
    /// A command failed; the others were reverted and nothing is applied.
    Failed,
    /// A command failed and reverting the others failed too: the project
    /// may be changed part way. `diagnostic` and the steps' `after` values
    /// are the evidence; the user should check the map (or undo).
    IntegrityError,
}

impl ChangeSetState {
    fn name(self) -> &'static str {
        match self {
            ChangeSetState::Prepared => "prepared",
            ChangeSetState::Committed => "committed",
            ChangeSetState::Unchanged => "unchanged",
            ChangeSetState::Cancelled => "cancelled",
            ChangeSetState::Conflict => "conflict",
            ChangeSetState::Reverted => "reverted",
            ChangeSetState::Failed => "failed",
            ChangeSetState::IntegrityError => "integrity_error",
        }
    }

    /// Whether nothing further can happen to the record (it may be
    /// evicted before others).
    fn is_settled(self) -> bool {
        matches!(
            self,
            ChangeSetState::Unchanged
                | ChangeSetState::Cancelled
                | ChangeSetState::Conflict
                | ChangeSetState::Failed
        )
    }

    /// Whether the change-set's values may be live in the project: what
    /// Save As carries over to the new document identity.
    fn applied(self) -> bool {
        matches!(
            self,
            ChangeSetState::Committed | ChangeSetState::Reverted | ChangeSetState::IntegrityError
        )
    }
}

/// A read scope and the revision it had at `begin`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ReadRecord {
    pub scope: ReadScope,
    pub revision: u64,
}

/// One step as prepared, and as committed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct StepRecord {
    pub operation: String,
    /// The validated arguments.
    pub arguments: Value,
    /// The layer it writes; `None` for the view.
    pub layer_id: Option<String>,
    /// That layer's revision at `begin`.
    pub layer_revision: Option<u64>,
    /// What it writes: `/opacity`, `/blend`, `/visible`, `/name`,
    /// `/scale_range`, `/style`, `/labels/<feature id>`, `/view/extent`,
    /// `/columns/<name>` (one column) or `/columns` (joined columns).
    pub path: String,
    /// The value there at `begin`.
    pub before: Value,
    /// The value there after the commit (or found after a failure).
    pub after: Option<Value>,
    /// The session-owned snapshot of old column values for a committed
    /// `data.column.set` (#595). It is retained until ledger eviction or
    /// session close or document replacement; after replacement the identifier
    /// is historical metadata, never authority to restore the old table.
    /// Clients cannot choose or mutate this table.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub column_snapshot: Option<String>,
    /// The step changes nothing (the value is already the one asked for).
    pub noop: bool,
}

/// A change-set: what was prepared and what happened to it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ChangeSetRecord {
    #[serde(default)]
    pub rollback_scope: ChangeSetRollbackScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery_directory: Option<std::path::PathBuf>,
    pub operation_id: String,
    pub label: String,
    pub document_id: String,
    pub prepared_revision: u64,
    pub state: ChangeSetState,
    pub committed_revision: Option<u64>,
    pub reverted_revision: Option<u64>,
    pub reads: Vec<ReadRecord>,
    pub steps: Vec<StepRecord>,
    /// The conflicts of the last commit or revert that found any.
    pub conflicts: Vec<Conflict>,
    /// Why a commit or revert failed.
    pub diagnostic: Option<String>,
    /// The project revision when a change-set call last reported this
    /// record (the `actual` of a conflict's `stale_revision`).
    pub observed_revision: u64,
}

impl ChangeSetRecord {
    /// The checks `commit` makes, in order.
    pub fn preconditions(&self) -> Vec<Precondition> {
        let mut out = vec![Precondition::Document {
            document_id: self.document_id.clone(),
        }];
        out.extend(self.reads.iter().map(|r| Precondition::Read {
            scope: r.scope.clone(),
            revision: r.revision,
        }));
        out.extend(
            self.steps
                .iter()
                .enumerate()
                .map(|(step, s)| Precondition::Value {
                    step,
                    layer_id: s.layer_id.clone(),
                    path: s.path.clone(),
                    expected: s.before.clone(),
                }),
        );
        out
    }
}

/// How a commit, revert or cancel ended.
#[derive(Debug, Clone, PartialEq)]
pub enum ChangeSetOutcome {
    /// Committed (or, for a revert, reverted) as one undo step.
    Committed(ChangeSetRecord),
    /// Nothing to do.
    Unchanged(ChangeSetRecord),
    /// A precondition failed; nothing applied. `conflicts` says which.
    Conflict(ChangeSetRecord),
    /// It was committed before; nothing applied again.
    AlreadyCommitted(ChangeSetRecord),
    /// Cancelled before commit; nothing applied.
    Cancelled(ChangeSetRecord),
    /// A command failed; nothing is applied.
    Failed(ChangeSetRecord),
    /// A command failed and so did reverting: see the record's evidence.
    IntegrityError(ChangeSetRecord),
}

impl ChangeSetOutcome {
    pub fn record(&self) -> &ChangeSetRecord {
        match self {
            ChangeSetOutcome::Committed(r)
            | ChangeSetOutcome::Unchanged(r)
            | ChangeSetOutcome::Conflict(r)
            | ChangeSetOutcome::AlreadyCommitted(r)
            | ChangeSetOutcome::Cancelled(r)
            | ChangeSetOutcome::Failed(r)
            | ChangeSetOutcome::IntegrityError(r) => r,
        }
    }

    /// The `invoke` outcome (ADR 0012), with no outcome tag of its own: a
    /// conflict is `stale_revision` (expected: the prepared revision, or the
    /// committed one for a revert), whose details `agent.changeset.get`
    /// reports; a failure is `failed` naming the record's state.
    pub fn into_outcome(self) -> Outcome {
        let to_value = |r: &ChangeSetRecord| serde_json::to_value(r).unwrap_or(Value::Null);
        match self {
            ChangeSetOutcome::Committed(r) => {
                let summary = match r.state {
                    ChangeSetState::Reverted => format!(
                        "Reverted “{}” as one undo step (revision {})",
                        r.label, r.observed_revision
                    ),
                    _ => format!(
                        "Committed “{}”: {} step(s) as one undo step (revision {})",
                        r.label,
                        r.steps.iter().filter(|s| !s.noop).count(),
                        r.observed_revision
                    ),
                };
                Outcome::Success {
                    revision: r.observed_revision,
                    result: to_value(&r),
                    summary,
                }
            }
            ChangeSetOutcome::AlreadyCommitted(r) => {
                let summary = format!(
                    "“{}” was already committed at revision {}; nothing was applied again",
                    r.label,
                    r.committed_revision.unwrap_or(r.observed_revision)
                );
                Outcome::Success {
                    revision: r.observed_revision,
                    result: to_value(&r),
                    summary,
                }
            }
            ChangeSetOutcome::Unchanged(r) => Outcome::Unchanged {
                revision: r.observed_revision,
            },
            ChangeSetOutcome::Conflict(r) => Outcome::StaleRevision {
                expected: match r.state {
                    ChangeSetState::Committed | ChangeSetState::Reverted => {
                        r.committed_revision.unwrap_or(r.prepared_revision)
                    }
                    _ => r.prepared_revision,
                },
                actual: r.observed_revision,
            },
            ChangeSetOutcome::Cancelled(_) => Outcome::Cancelled { job_id: None },
            ChangeSetOutcome::Failed(r) | ChangeSetOutcome::IntegrityError(r) => Outcome::Failed {
                message: format!(
                    "change-set {} {}: {}",
                    r.operation_id,
                    r.state.name(),
                    r.diagnostic.as_deref().unwrap_or("no diagnostic")
                ),
            },
        }
    }
}

/// Why `begin` refused a spec.
#[derive(Debug)]
pub enum ChangeSetError {
    /// The spec is malformed: each problem with a JSON pointer into it.
    Invalid(Vec<ValidationProblem>),
    /// The session refused a step (a lock, a stale revision, a value the
    /// direct call refuses).
    Session(SessionError),
}

impl std::fmt::Display for ChangeSetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ChangeSetError::Invalid(problems) => {
                let lines: Vec<String> = problems
                    .iter()
                    .map(|p| format!("{} ({}): {}", p.path, p.code, p.message))
                    .collect();
                write!(f, "invalid change-set: {}", lines.join("; "))
            }
            ChangeSetError::Session(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for ChangeSetError {}

impl From<SessionError> for ChangeSetError {
    fn from(e: SessionError) -> Self {
        ChangeSetError::Session(e)
    }
}

/// The JSON Schema `$defs` of `schemas/changeset.schema.json`.
#[derive(JsonSchema)]
#[allow(dead_code)]
pub(crate) struct ChangeSetSchemas {
    spec: ChangeSetSpec,
    step: ChangeStep,
    read: ReadScope,
    precondition: Precondition,
    conflict: Conflict,
    record: ChangeSetRecord,
    state: ChangeSetState,
}

/// What a step writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StepTarget {
    Layer(LayerId),
    Label { layer: LayerId, feature_id: i64 },
    View,
    Layout,
}

impl StepTarget {
    fn layer(self) -> Option<LayerId> {
        match self {
            StepTarget::Layer(id) | StepTarget::Label { layer: id, .. } => Some(id),
            StepTarget::View | StepTarget::Layout => None,
        }
    }

    /// Bulk label removal writes every per-feature override on that layer.
    /// Other layer values retain the existing exact-target/path rule.
    fn overlaps(self, path: &str, other: Self, other_path: &str) -> bool {
        (self == other && path == other_path)
            || matches!((self, other),
                (Self::Layer(layer), Self::Label { layer: other, .. })
                    if layer == other && path == "/labels")
            || matches!((self, other),
                (Self::Label { layer, .. }, Self::Layer(other))
                    if layer == other && other_path == "/labels")
    }
}

/// A step prepared against the current state.
pub(crate) struct PreparedStep {
    /// The command to record; `None` when the step changes nothing.
    pub(crate) command: Option<Box<dyn Command>>,
    pub(crate) target: StepTarget,
    pub(crate) path: String,
    /// The exact columns of a join's `/columns` value. Kept in the
    /// session ledger rather than encoded into its public value path.
    pub(crate) columns: Option<Vec<String>>,
    /// The target's value now.
    pub(crate) before: Value,
}

/// A step row's preparer: validated arguments in, the direct call's checks
/// and command out.
pub(crate) type Preparer = fn(&Session, &mut Arguments) -> Result<PreparedStep, SessionError>;

/// The preparer of each row of [`STEP_ROWS`].
pub(crate) const STEP_PREPARERS: &[(&str, Preparer)] = &[
    ("layer.opacity.set", prepare_opacity),
    ("layer.blend.set", prepare_blend),
    ("layer.visibility.set", prepare_visibility),
    ("layer.name.set", prepare_name),
    ("layer.scale_range.set", prepare_scale_range),
    ("layer.style.set", prepare_style),
    ("label.override.set", prepare_label_set),
    ("label.override.remove", prepare_label_remove),
    ("view.extent.set", prepare_view),
    ("terrain.scale.set", prepare_terrain_scale),
    ("terrain.pipeline.set", prepare_terrain_pipeline),
    ("terrain.node.set", prepare_terrain_node),
    ("terrain.node.set_parameter", prepare_terrain_node_parameter),
    ("terrain.node.set_port", prepare_terrain_node_port),
    ("terrain.node.add", prepare_terrain_node_add),
    ("terrain.node.remove", prepare_terrain_node_remove),
    ("terrain.node.move", prepare_terrain_node_order),
    ("terrain.node.set_enabled", prepare_terrain_node_enabled),
    ("terrain.output.set", prepare_terrain_output),
    ("terrain.preset.apply", prepare_terrain_preset_apply),
    (
        "terrain.builtin_preset.apply",
        prepare_terrain_builtin_preset_apply,
    ),
    ("style.simple.set", prepare_simple_style),
    ("style.raster.set", prepare_raster_style),
    ("style.preset.apply", prepare_style_preset),
    ("label.layer_overrides.remove", prepare_label_layer_clear),
    ("layer.style.set_patch", prepare_style_patch),
    ("label.simple.set", prepare_simple_label),
    ("data.column.add", prepare_column_add),
    ("data.column.set", prepare_column_set),
    ("data.join.apply", prepare_join),
];

/// The preparers of rows a revert's compensating steps use but `begin`
/// refuses as steps (#505): `data.column.remove` takes back a column a
/// `data.column.add` or `data.join.apply` step added. It is a staged
/// destructive edit, so an agent never names it in a change-set; reverting
/// the agent's own column is the revert's (`agent.changeset.revert`) policy.
pub(crate) const REVERT_PREPARERS: &[(&str, Preparer)] =
    &[("data.column.remove", prepare_column_remove)];

/// The preparer of step row `id`, or of the revert-only row `id`.
pub(crate) fn preparer(id: &str) -> Option<Preparer> {
    STEP_PREPARERS
        .iter()
        .chain(REVERT_PREPARERS)
        .chain(layout::PREPARERS)
        .find(|(row, _)| *row == id)
        .map(|(_, p)| *p)
}

/// Whether `row` runs without approval or consent of its own, as a step
/// must: a change-set step is applied under `agent.changeset.commit`'s
/// policy and never with weaker rules than its direct call.
pub(crate) fn step_policy_allows(row: &capabilities::Capability) -> bool {
    matches!(crate::policy::rule_for(row), crate::policy::Rule::Allow)
        && !row
            .prerequisites
            .contains(&capabilities::Prerequisite::UserConsent)
        && !crate::policy::PROTECTION_ROWS.contains(&row.id)
}

fn layer_target(s: &Session, id: &str) -> Result<LayerId, SessionError> {
    s.existing_layer(id)
}

fn prepared(
    s: &Session,
    target: StepTarget,
    path: impl Into<String>,
    command: Option<Box<dyn Command>>,
) -> Result<PreparedStep, SessionError> {
    let path = path.into();
    let before = current_value(s, target, &path)?;
    Ok(PreparedStep {
        command,
        target,
        path,
        columns: None,
        before,
    })
}

fn prepare_opacity(s: &Session, a: &mut Arguments) -> Result<PreparedStep, SessionError> {
    let id = a.layer_id("layer_id")?;
    let opacity: f32 = a.get("opacity")?;
    let target = StepTarget::Layer(layer_target(s, &id)?);
    let command = s.prepare_layer_opacity(&id, opacity)?;
    prepared(s, target, "/opacity", command)
}

fn prepare_blend(s: &Session, a: &mut Arguments) -> Result<PreparedStep, SessionError> {
    let id = a.layer_id("layer_id")?;
    let blend = a.str("blend")?;
    let target = StepTarget::Layer(layer_target(s, &id)?);
    let command = s.prepare_layer_blend(&id, &blend)?;
    prepared(s, target, "/blend", command)
}

fn prepare_visibility(s: &Session, a: &mut Arguments) -> Result<PreparedStep, SessionError> {
    let id = a.layer_id("layer_id")?;
    let visible = a.bool("visible")?;
    let target = StepTarget::Layer(layer_target(s, &id)?);
    let command = s.prepare_layer_visibility(&id, visible)?;
    // The direct call records a step even when unchanged; a change-set
    // does not.
    let unchanged = current_value(s, target, "/visible")? == json!(visible);
    prepared(s, target, "/visible", command.filter(|_| !unchanged))
}

fn prepare_name(s: &Session, a: &mut Arguments) -> Result<PreparedStep, SessionError> {
    let id = a.layer_id("layer_id")?;
    let name = a.str("name")?;
    let target = StepTarget::Layer(layer_target(s, &id)?);
    let command = s.prepare_rename_layer(&id, &name)?;
    prepared(s, target, "/name", command)
}

fn prepare_scale_range(s: &Session, a: &mut Arguments) -> Result<PreparedStep, SessionError> {
    let id = a.layer_id("layer_id")?;
    let min_scale = a.opt_f64("min_scale")?;
    let max_scale = a.opt_f64("max_scale")?;
    let target = StepTarget::Layer(layer_target(s, &id)?);
    let command = s.prepare_layer_scale_range(&id, min_scale, max_scale)?;
    prepared(s, target, "/scale_range", command)
}

fn prepare_style(s: &Session, a: &mut Arguments) -> Result<PreparedStep, SessionError> {
    let id = a.layer_id("layer_id")?;
    let style = a
        .json("style")
        .ok_or_else(|| SessionError::Other("argument style: required but not given".into()))?;
    let target = StepTarget::Layer(layer_target(s, &id)?);
    let command = s.prepare_vector_style_document(&id, &style)?;
    prepared(s, target, "/style", command)
}

fn prepare_label_set(s: &Session, a: &mut Arguments) -> Result<PreparedStep, SessionError> {
    let id = a.layer_id("layer_id")?;
    let feature_id: i64 = a.get("feature_id")?;
    let label_override: LabelOverride = a.get("override")?;
    let target = StepTarget::Label {
        layer: layer_target(s, &id)?,
        feature_id,
    };
    let command = s.prepare_label_override(&id, feature_id, label_override)?;
    prepared(s, target, format!("/labels/{feature_id}"), command)
}

fn prepare_label_remove(s: &Session, a: &mut Arguments) -> Result<PreparedStep, SessionError> {
    let id = a.layer_id("layer_id")?;
    let feature_id: i64 = a.get("feature_id")?;
    let target = StepTarget::Label {
        layer: layer_target(s, &id)?,
        feature_id,
    };
    let command = s.prepare_clear_label_override(&id, feature_id)?;
    prepared(s, target, format!("/labels/{feature_id}"), command)
}

fn prepare_view(s: &Session, a: &mut Arguments) -> Result<PreparedStep, SessionError> {
    let extent: Bbox = a.get("extent")?;
    // #633 requires the same valid view for native setters and package loads.
    // Keep the agent's typed argument refusal, including overflowing spans.
    if !extent.is_valid() {
        return Err(a.refuse(
            "extent",
            "range",
            format!(
                "an extent and its spans are finite with min_x < max_x and min_y < max_y, not [{}, {}, {}, {}]",
                extent.min_x, extent.min_y, extent.max_x, extent.max_y
            ),
        ));
    }
    let command = s.prepare_view_extent(extent)?;
    let unchanged = current_value(s, StepTarget::View, "/view/extent")? == json(&extent)?;
    prepared(
        s,
        StepTarget::View,
        "/view/extent",
        command.filter(|_| !unchanged),
    )
}

/// A terrain step (#328): the layer's `/terrain` value before, and the
/// command of `prepare` (one of `Session::prepare_terrain_*`).
fn terrain_step(
    s: &Session,
    a: &mut Arguments,
    prepare: impl FnOnce(
        &Session,
        &str,
        &mut Arguments,
    ) -> Result<Option<Box<dyn Command>>, SessionError>,
) -> Result<PreparedStep, SessionError> {
    let id = a.layer_id("layer_id")?;
    let target = StepTarget::Layer(layer_target(s, &id)?);
    // Read-only terrain is refused as `SessionError::TerrainReadOnly`
    // (`denied prerequisite.terrain_writable`), before any preparer runs.
    s.terrain_writable()?;
    let command = prepare(s, &id, a)?;
    prepared(s, target, "/terrain", command)
}

fn prepare_terrain_scale(s: &Session, a: &mut Arguments) -> Result<PreparedStep, SessionError> {
    terrain_step(s, a, |s, id, a| {
        s.prepare_terrain_scale(id, a.f64("map_scale_denominator")?)
    })
}

fn prepare_terrain_pipeline(s: &Session, a: &mut Arguments) -> Result<PreparedStep, SessionError> {
    terrain_step(s, a, |s, id, a| {
        let pipeline = a.get("pipeline")?;
        let scale = a.opt_f64("map_scale_denominator")?;
        s.prepare_terrain_pipeline(id, pipeline, scale)
    })
}

fn prepare_terrain_node(s: &Session, a: &mut Arguments) -> Result<PreparedStep, SessionError> {
    terrain_step(s, a, |s, id, a| s.prepare_terrain_node(id, a.get("node")?))
}

fn prepare_terrain_node_parameter(
    s: &Session,
    a: &mut Arguments,
) -> Result<PreparedStep, SessionError> {
    terrain_step(s, a, |s, id, a| {
        let node = a.get("node_id")?;
        let key = a.str("key")?;
        let value = a.get("value")?;
        s.prepare_terrain_node_parameter(id, node, &key, value)
    })
}

fn prepare_terrain_node_port(s: &Session, a: &mut Arguments) -> Result<PreparedStep, SessionError> {
    terrain_step(s, a, |s, id, a| {
        let node = a.get("node_id")?;
        let key = a.str("key")?;
        let input = a.opt("input")?;
        s.prepare_terrain_node_port(id, node, &key, input)
    })
}

fn prepare_terrain_node_add(s: &Session, a: &mut Arguments) -> Result<PreparedStep, SessionError> {
    terrain_step(s, a, |s, id, a| {
        let node = a.get("node")?;
        let index: usize = a.get("index")?;
        s.prepare_terrain_node_add(id, node, index)
    })
}

fn prepare_terrain_node_remove(
    s: &Session,
    a: &mut Arguments,
) -> Result<PreparedStep, SessionError> {
    terrain_step(s, a, |s, id, a| {
        let node = a.get("node_id")?;
        let replacement = a.opt("replacement")?;
        s.prepare_terrain_node_remove(id, node, replacement)
    })
}

fn prepare_terrain_node_order(
    s: &Session,
    a: &mut Arguments,
) -> Result<PreparedStep, SessionError> {
    terrain_step(s, a, |s, id, a| {
        let order: Vec<carto_core::terrain::TerrainNodeId> = a.get("order")?;
        s.prepare_terrain_node_order(id, &order)
    })
}

fn prepare_terrain_node_enabled(
    s: &Session,
    a: &mut Arguments,
) -> Result<PreparedStep, SessionError> {
    terrain_step(s, a, |s, id, a| {
        let node = a.get("node_id")?;
        let enabled = a.bool("enabled")?;
        let bypass = a.opt("bypass")?;
        s.prepare_terrain_node_enabled(id, node, enabled, bypass)
    })
}

fn prepare_terrain_output(s: &Session, a: &mut Arguments) -> Result<PreparedStep, SessionError> {
    terrain_step(s, a, |s, id, a| {
        s.prepare_terrain_output(id, a.get("output")?)
    })
}

fn prepare_terrain_preset_apply(
    s: &Session,
    a: &mut Arguments,
) -> Result<PreparedStep, SessionError> {
    terrain_step(s, a, |s, id, a| {
        let preset = s.terrain_preset(&a.str("name")?)?;
        s.prepare_terrain_preset_apply(id, &preset)
    })
}

fn prepare_terrain_builtin_preset_apply(
    s: &Session,
    a: &mut Arguments,
) -> Result<PreparedStep, SessionError> {
    terrain_step(s, a, |s, id, a| {
        let preset = crate::terrain::builtin_terrain_preset(&a.str("name")?)?;
        s.prepare_terrain_preset_apply(id, &preset)
    })
}

/// `style.simple.set`'s arguments as a [`SimpleStyle`](carto_core::SimpleStyle):
/// at least one of `fill`, `stroke` and `width`, the width finite and not
/// negative; the invoke handler and the step read them the same way.
pub(crate) fn simple_style_arguments(
    a: &mut Arguments,
) -> Result<carto_core::SimpleStyle, SessionError> {
    let fill: Option<carto_core::Color> = a.opt("fill")?;
    let stroke: Option<carto_core::Color> = a.opt("stroke")?;
    let width = a.opt_f64("width")?;
    if fill.is_none() && stroke.is_none() && width.is_none() {
        return Err(SessionError::Validation(vec![ValidationProblem {
            path: String::new(),
            code: "missing_required".into(),
            message: "give at least one of fill, stroke and width".into(),
        }]));
    }
    if let Some(w) = width
        && !(w.is_finite() && w >= 0.0)
    {
        return Err(a.refuse(
            "width",
            "range",
            format!("a stroke width is a finite number of points, 0 or more, not {w}"),
        ));
    }
    Ok(carto_core::SimpleStyle {
        fill,
        stroke,
        stroke_width: width,
    })
}

fn prepare_simple_style(s: &Session, a: &mut Arguments) -> Result<PreparedStep, SessionError> {
    let id = a.layer_id("layer_id")?;
    let simple = simple_style_arguments(a)?;
    let target = StepTarget::Layer(layer_target(s, &id)?);
    let command = s.prepare_simple_style(&id, &simple)?;
    prepared(s, target, "/style", command)
}

/// `label.simple.set`'s arguments as a [`SimpleLabel`](carto_core::SimpleLabel)
/// (#731): at least one of `size`, `color` and `halo_width`; the size finite
/// and above 0, the halo width finite and 0 or more. The invoke handler and
/// the step read them the same way.
pub(crate) fn simple_label_arguments(
    a: &mut Arguments,
) -> Result<carto_core::SimpleLabel, SessionError> {
    let size = a.opt_f64("size")?;
    let color: Option<carto_core::Color> = a.opt("color")?;
    let halo_width = a.opt_f64("halo_width")?;
    if size.is_none() && color.is_none() && halo_width.is_none() {
        return Err(SessionError::Validation(vec![ValidationProblem {
            path: String::new(),
            code: "missing_required".into(),
            message: "give at least one of size, color and halo_width".into(),
        }]));
    }
    if let Some(size) = size
        && !(size.is_finite() && size > 0.0)
    {
        return Err(a.refuse(
            "size",
            "range",
            format!("a label size is a finite number of points above 0, not {size}"),
        ));
    }
    if let Some(width) = halo_width
        && !(width.is_finite() && width >= 0.0)
    {
        return Err(a.refuse(
            "halo_width",
            "range",
            format!("a halo width is a finite number of points, 0 or more, not {width}"),
        ));
    }
    Ok(carto_core::SimpleLabel {
        size,
        color,
        halo_width,
    })
}

fn prepare_simple_label(s: &Session, a: &mut Arguments) -> Result<PreparedStep, SessionError> {
    let id = a.layer_id("layer_id")?;
    let simple = simple_label_arguments(a)?;
    let target = StepTarget::Layer(layer_target(s, &id)?);
    let command = s.prepare_simple_label(&id, &simple)?;
    prepared(s, target, "/style", command)
}

fn prepare_raster_style(s: &Session, a: &mut Arguments) -> Result<PreparedStep, SessionError> {
    let id = a.layer_id("layer_id")?;
    let style: carto_core::RasterStyle = a.get("style")?;
    let target = StepTarget::Layer(layer_target(s, &id)?);
    let command = s.prepare_raster_style(&id, style)?;
    prepared(s, target, "/raster_style", command)
}

fn prepare_style_preset(s: &Session, a: &mut Arguments) -> Result<PreparedStep, SessionError> {
    let id = a.layer_id("layer_id")?;
    let preset_id = a.str("preset_id")?;
    let target = StepTarget::Layer(layer_target(s, &id)?);
    let command = s.prepare_style_preset(&id, &preset_id)?;
    prepared(s, target, "/style", command)
}

fn prepare_label_layer_clear(s: &Session, a: &mut Arguments) -> Result<PreparedStep, SessionError> {
    let id = a.layer_id("layer_id")?;
    let target = StepTarget::Layer(layer_target(s, &id)?);
    let command = s.prepare_clear_label_overrides(&id)?;
    prepared(s, target, "/labels", command)
}

fn prepare_style_patch(s: &Session, a: &mut Arguments) -> Result<PreparedStep, SessionError> {
    let id = a.layer_id("layer_id")?;
    let ops: Vec<crate::style_patch::StylePatchOp> = a.get("patch")?;
    let target = StepTarget::Layer(layer_target(s, &id)?);
    let command = s.prepare_style_patch(&id, &ops)?;
    prepared(s, target, "/style", command)
}

fn prepare_column_add(s: &Session, a: &mut Arguments) -> Result<PreparedStep, SessionError> {
    let id = a.layer_id("layer_id")?;
    let name = a.str("name")?;
    let data_type = a.opt_str("data_type")?;
    let expression = a.str("expression")?;
    let target = StepTarget::Layer(layer_target(s, &id)?);
    // The lock first, as the data.column.add adapter checks it; then an
    // expression DuckDB refuses is the caller's, at its argument, as the
    // adapter reports it.
    s.check_unlocked(s.existing_layer(&id)?)?;
    if let Some(objection) = s.check_column_expr(&id, &expression)? {
        return Err(a.refuse("expression", "format", objection));
    }
    let command = s.prepare_add_column(&id, &name, data_type.as_deref(), &expression)?;
    prepared(s, target, column_path(&name), command)
}

fn prepare_column_set(s: &Session, a: &mut Arguments) -> Result<PreparedStep, SessionError> {
    let id = a.layer_id("layer_id")?;
    let name = a.str("name")?;
    let expression = a.str("expression")?;
    let target = StepTarget::Layer(layer_target(s, &id)?);
    s.check_unlocked(s.existing_layer(&id)?)?;
    if let Some(objection) = s.check_column_expr(&id, &expression)? {
        return Err(a.refuse("expression", "format", objection));
    }
    let (_, column, _) = s.editable_column(&id, &name)?;
    let command = s.prepare_set_column(&id, &column, &expression, Session::fresh_undo_table())?;
    prepared(s, target, column_path(&column), command)
}

fn prepare_join(s: &Session, a: &mut Arguments) -> Result<PreparedStep, SessionError> {
    let id = a.layer_id("layer_id")?;
    let path = a.local_path("path")?;
    let key = a.str("key")?;
    let other_key = a.str("other_key")?;
    let columns: Option<Vec<String>> = a.opt("columns")?;
    let prefix = a.opt_str("prefix")?;
    let target = StepTarget::Layer(layer_target(s, &id)?);
    let file = std::path::Path::new(&path);
    let joined = s.join_targets(
        &id,
        file,
        &key,
        &other_key,
        columns.as_deref(),
        prefix.as_deref(),
    )?;
    // The file columns the join takes are pinned into the step's
    // arguments: `columns` omitted means "every column but the key" of
    // the file as it is at `begin`, and the commit, which prepares the
    // step again, joins exactly those (a column the file gains while the
    // change-set waits is not added behind the step's value).
    let sources: Vec<String> = joined.iter().map(|(source, _)| source.clone()).collect();
    a.pin("columns", json!(sources));
    let command = s.prepare_join_table(
        &id,
        file,
        &key,
        &other_key,
        Some(&sources),
        prefix.as_deref(),
    )?;
    let names: Vec<String> = joined.into_iter().map(|(_, target)| target).collect();
    let before = Value::Array(column_values(s, layer_target(s, &id)?, &names)?);
    Ok(PreparedStep {
        command,
        target,
        path: "/columns".into(),
        columns: Some(names),
        before,
    })
}

/// A revert's step only (`REVERT_PREPARERS`): drop a column the change-set
/// added, its values kept for the revert's own undo.
fn prepare_column_remove(s: &Session, a: &mut Arguments) -> Result<PreparedStep, SessionError> {
    let id = a.layer_id("layer_id")?;
    let name = a.str("name")?;
    let target = StepTarget::Layer(layer_target(s, &id)?);
    let command = s.prepare_drop_column(&id, &name, Session::fresh_undo_table())?;
    prepared(s, target, column_path(&name), command)
}

/// The step path of column `name`: `/columns/<name>`.
fn column_path(name: &str) -> String {
    format!("/columns/{}", name.trim())
}

/// `{name, data_type, digest}` of the columns `names` of layer `id` that
/// exist (its geometry never), in the pinned name order. Undo can restore
/// columns in another table order without changing their values. The digest folds each
/// feature's `hash(rowid, value)` with `bit_xor`, read through the guarded
/// `Database::query_json`: one pass and a fixed-size state per column, so a
/// value edited since is a different value without the column's values
/// ever held as one string (#505).
fn column_values(s: &Session, id: LayerId, names: &[String]) -> Result<Vec<Value>, SessionError> {
    let schema = s.describe_layer(&id.to_string())?;
    let columns: Vec<_> = names
        .iter()
        .filter_map(|name| {
            schema.columns.iter().find(|c| {
                c.name != schema.geometry_column && c.name.eq_ignore_ascii_case(name.trim())
            })
        })
        .collect();
    if columns.is_empty() {
        return Ok(Vec::new());
    }
    let db = s.db.as_ref().ok_or(SessionError::NoDatabase)?;
    let digests: Vec<String> = columns
        .iter()
        .enumerate()
        .map(|(i, c)| {
            format!(
                "CAST(coalesce(bit_xor(hash(rowid, {})), 0) AS VARCHAR) AS d{i}",
                carto_data::quote_ident(&c.name)
            )
        })
        .collect();
    let sql = format!(
        "SELECT {} FROM {}",
        digests.join(", "),
        carto_data::quote_ident(&schema.table)
    );
    let row: Value = match db.query_json(&sql)?.first() {
        Some(line) => serde_json::from_str(line)?,
        None => Value::Null,
    };
    Ok(columns
        .iter()
        .enumerate()
        .map(|(i, c)| {
            json!({
                "name": c.name,
                "data_type": c.data_type,
                "digest": row.get(format!("d{i}")).cloned().unwrap_or(Value::Null),
            })
        })
        .collect())
}

/// A value as `invoke` results show it (an `f32` opacity of 0.6 is `0.6`).
fn json<T: Serialize>(value: &T) -> Result<Value, SessionError> {
    registry::result_json(value)
}

/// The value a step writes, now: the one comparison preconditions, commit
/// and revert make.
pub(crate) fn current_value(
    s: &Session,
    target: StepTarget,
    path: &str,
) -> Result<Value, SessionError> {
    let layer = |id: LayerId| {
        s.project
            .layer(id)
            .ok_or_else(|| SessionError::LayerNotFound(id.to_string()))
    };
    match target {
        StepTarget::Layout => layout::value(s, path),
        StepTarget::View => match path {
            "/view/extent" => json(&s.project.view.extent),
            _ => Err(SessionError::Other(format!("no view value at {path}"))),
        },
        StepTarget::Label {
            layer: id,
            feature_id,
        } => {
            let overrides = s.overrides_of(&id.to_string())?;
            json(&overrides.get(&feature_id))
        }
        StepTarget::Layer(id) => {
            let l = layer(id)?;
            match path {
                "/opacity" => json(&l.opacity),
                "/blend" => Ok(json!(l.blend.name())),
                "/visible" => Ok(json!(l.visible)),
                "/name" => Ok(json!(l.name)),
                "/scale_range" => Ok(json!({"min_scale": l.min_scale, "max_scale": l.max_scale})),
                "/style" => Ok(serde_json::from_str(&s.style_json(&id.to_string())?)?),
                "/terrain" => {
                    let document = s.terrain_document(&id.to_string())?;
                    Ok(json!({
                        "pipeline": json(&document.pipeline)?,
                        "map_scale_denominator": document.map_scale_denominator,
                    }))
                }
                "/raster_style" => json(&s.raster_style(&id.to_string())?),
                "/labels" => json(s.overrides_of(&id.to_string())?),
                _ => match path.strip_prefix("/columns/") {
                    Some(name) => Ok(column_values(s, id, &[name.to_string()])?
                        .into_iter()
                        .next()
                        .unwrap_or(Value::Null)),
                    None => Err(SessionError::Other(format!("no layer value at {path}"))),
                },
            }
        }
    }
}

/// The names of the columns a step's `after` holds and its `before` did
/// not (`/columns/<name>`: an object or null; `/columns`: a list of them).
fn added_columns(step: &StepRecord) -> Vec<String> {
    let names = |value: Option<&Value>| -> Vec<String> {
        let items = match value {
            Some(Value::Array(items)) => items.clone(),
            Some(v @ Value::Object(_)) => vec![v.clone()],
            _ => Vec::new(),
        };
        items
            .iter()
            .filter_map(|c| c.get("name").and_then(Value::as_str).map(str::to_string))
            .collect()
    };
    let before = names(Some(&step.before));
    names(step.after.as_ref())
        .into_iter()
        .filter(|name| !before.iter().any(|b| b.eq_ignore_ascii_case(name)))
        .collect()
}

/// When an injected failure strikes (tests only).
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FailWhen {
    Apply,
    Revert,
}

/// A command that fails on apply or on revert (tests only).
#[cfg(test)]
#[derive(Debug)]
struct Failing {
    inner: Box<dyn Command>,
    when: FailWhen,
}

#[cfg(test)]
impl Command for Failing {
    fn write_targets(&self) -> Vec<carto_core::command::WriteTarget> {
        self.inner.write_targets()
    }
    fn label(&self) -> String {
        self.inner.label()
    }
    fn apply(&mut self, project: &mut carto_core::Project) -> Result<(), CommandError> {
        if self.when == FailWhen::Apply {
            return Err(CommandError::Other("injected apply failure".into()));
        }
        self.inner.apply(project)
    }
    fn revert(&mut self, project: &mut carto_core::Project) -> Result<(), CommandError> {
        if self.when == FailWhen::Revert {
            return Err(CommandError::Other("injected revert failure".into()));
        }
        self.inner.revert(project)
    }
    fn touches_data(&self) -> bool {
        self.inner.touches_data()
    }
    fn changes(&self) -> carto_core::command::ChangeSet {
        self.inner.changes()
    }
}

struct Entry {
    record: ChangeSetRecord,
    /// The canonical JSON of the spec, for retries.
    canonical: String,
    /// The ledger's replacement generation at `begin`.
    generation: u64,
    targets: Vec<StepTarget>,
    /// Each join's resolved destination names at `begin`; all other
    /// steps use the ordinary value identified by their path.
    columns: Vec<Option<Vec<String>>>,
    /// Independently owned old values of committed column-set steps.
    snapshots: Vec<Option<ColumnSnapshot>>,
}

impl Entry {
    fn current_value(&self, session: &Session, index: usize) -> Result<Value, SessionError> {
        let target = self.targets[index];
        match (&self.columns[index], target) {
            (Some(names), StepTarget::Layer(id)) => {
                Ok(Value::Array(column_values(session, id, names)?))
            }
            _ => current_value(session, target, &self.record.steps[index].path),
        }
    }
}

/// The session's change-sets (#44): in memory only.
#[derive(Default)]
pub(crate) struct ChangeSetLedger {
    entries: Vec<Entry>,
    /// Bumped whenever the document is replaced in place (a revert to the
    /// saved file): a change-set prepared before is `document_replaced`.
    generation: u64,
    /// The operation ids of evicted records and the state each had: a
    /// `begin` reusing one is refused, so a retry after an eviction never
    /// prepares and commits the same edit again.
    evicted: std::collections::HashMap<String, ChangeSetState>,
    #[cfg(test)]
    failures: Vec<(String, usize, FailWhen)>,
}

/// Capacity and the retained retry key are prepared before commit admission.
/// The Session is still exclusively borrowed between preparation/publication,
/// so this victim cannot change while Stop races the final gate.
struct PreparedLedgerInsert {
    entry: Entry,
    eviction: Option<(usize, String, ChangeSetState)>,
}

impl ChangeSetLedger {
    /// The document was replaced in place (`Session::continue_revision`).
    pub(crate) fn document_replaced(&mut self) {
        self.generation += 1;
        self.release_invalidated_snapshots();
    }

    /// Only owner moves under replacement publication. Failed admission leaves
    /// the original ledger alone. The caller releases old snapshots afterward.
    pub(crate) fn inherit_replaced_document(&mut self, previous: &mut Self) {
        std::mem::swap(self, previous);
        self.generation += 1;
    }

    /// A retained record is inspection/retry history, not an owner of resources
    /// from an invalidated document incarnation. SQL/drop stays off admission.
    pub(crate) fn release_invalidated_snapshots(&mut self) {
        for entry in &mut self.entries {
            if entry.generation != self.generation {
                for snapshot in &mut entry.snapshots {
                    drop(snapshot.take());
                }
            }
        }
    }

    /// The document took identity `new` in place of `old` (Save As,
    /// `Session::set_document_identity`). The session's history goes with
    /// it, so a change-set whose values may be live there (committed,
    /// reverted, integrity error) follows it and can still be reverted; a
    /// prepared one stays prepared against `old` and is
    /// `document_replaced` at commit.
    pub(crate) fn prepare_document_fork(&self, old: &str, new: &str) -> Vec<(usize, String)> {
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.record.state.applied() && entry.record.document_id == old)
            .map(|(index, _)| (index, new.to_string()))
            .collect()
    }
    /// The returned vector owns displaced strings for Drop outside admission.
    pub(crate) fn publish_document_fork(
        &mut self,
        mut prepared: Vec<(usize, String)>,
    ) -> Vec<(usize, String)> {
        for (index, document) in &mut prepared {
            std::mem::swap(&mut self.entries[*index].record.document_id, document);
        }
        prepared
    }

    fn index(&self, operation_id: &str) -> Option<usize> {
        self.entries
            .iter()
            .position(|e| e.record.operation_id == operation_id)
    }

    fn prepare_insert(&mut self, entry: Entry) -> PreparedLedgerInsert {
        let eviction = if self.entries.len() >= LEDGER_CAPACITY {
            // The oldest settled record, else the oldest applied one, else
            // the oldest of any state.
            let victim = self
                .entries
                .iter()
                .position(|e| e.record.state.is_settled())
                .or_else(|| self.entries.iter().position(|e| e.record.state.applied()))
                .unwrap_or(0);
            let gone = &self.entries[victim];
            let key = gone.record.operation_id.clone();
            let state = gone.record.state;
            // This map deliberately retains every evicted key: a retry must
            // never become a fresh edit. Its growth/rehash is outside admission.
            self.evicted.reserve(1);
            Some((victim, key, state))
        } else {
            self.entries.reserve(1);
            None
        };
        PreparedLedgerInsert { entry, eviction }
    }

    /// Only bounded moves/hash work: at most 64 entries, and an already
    /// validated key of at most 128 Unicode characters. No allocation, cloned
    /// payload or displaced snapshot destruction is needed under the permit.
    fn insert_prepared(&mut self, prepared: PreparedLedgerInsert) -> Option<Entry> {
        let displaced = prepared.eviction.map(|(victim, key, state)| {
            let gone = self.entries.remove(victim);
            debug_assert_eq!(gone.record.operation_id, key);
            let replaced = self.evicted.insert(key, state);
            debug_assert!(replaced.is_none());
            gone
        });
        self.entries.push(prepared.entry);
        displaced
    }

    /// `command`, failing as a test injected for step `index` of `op`.
    #[cfg_attr(not(test), allow(unused_variables))]
    fn wrap(&mut self, op: &str, index: usize, command: Box<dyn Command>) -> Box<dyn Command> {
        #[cfg(test)]
        if let Some(i) = self
            .failures
            .iter()
            .position(|(o, n, _)| o == op && *n == index)
        {
            let (_, _, when) = self.failures.remove(i);
            return Box::new(Failing {
                inner: command,
                when,
            });
        }
        command
    }
}

fn problem(path: String, code: &str, message: impl Into<String>) -> ValidationProblem {
    ValidationProblem {
        path,
        code: code.into(),
        message: message.into(),
    }
}

fn not_found(operation_id: &str) -> SessionError {
    SessionError::Other(format!(
        "no change-set has the operation id {operation_id:?}; agent.changeset.list lists them"
    ))
}

impl Session {
    /// Prepare a change-set (#44): validate it, run each step's preparer
    /// (the direct call's own checks) and record its preconditions. Nothing
    /// is applied, no transaction is opened and no change event is emitted.
    /// A repeated operation id with the same spec returns the existing
    /// record; with another spec it is refused (`operation_id_reused`).
    pub fn begin_change_set(
        &mut self,
        spec: ChangeSetSpec,
    ) -> Result<ChangeSetRecord, ChangeSetError> {
        self.prepare_change_set(spec, false)
    }

    /// Only proposal staging and explicit user Apply may prepare layout steps.
    pub(crate) fn prepare_change_set(
        &mut self,
        spec: ChangeSetSpec,
        proposal: bool,
    ) -> Result<ChangeSetRecord, ChangeSetError> {
        if !proposal
            && spec
                .steps
                .iter()
                .any(|step| layout::supports(&step.operation))
        {
            return Err(ChangeSetError::Invalid(vec![problem(
                "/steps".into(),
                "enum",
                "Layout changes require a proposal review",
            )]));
        }
        let canonical = crate::policy::canonical_json(
            &serde_json::to_value(&spec).map_err(SessionError::from)?,
        );
        if let Some(i) = self.changesets.index(&spec.operation_id) {
            let entry = &self.changesets.entries[i];
            if entry.canonical == canonical {
                return Ok(entry.record.clone());
            }
            return Err(ChangeSetError::Invalid(vec![problem(
                "/operation_id".into(),
                "operation_id_reused",
                format!(
                    "the operation id {:?} was used for another change-set; use a new id",
                    spec.operation_id
                ),
            )]));
        }
        if let Some(state) = self.changesets.evicted.get(&spec.operation_id) {
            return Err(ChangeSetError::Invalid(vec![problem(
                "/operation_id".into(),
                "operation_id_reused",
                format!(
                    "the change-set {:?} ({}) was dropped from the session's ledger of \
                     {LEDGER_CAPACITY}; its id is not reused, so a retry never applies it \
                     twice: use a new id",
                    spec.operation_id,
                    state.name()
                ),
            )]));
        }
        let mut problems = Vec::new();
        // The retained key is the exact id, including surrounding whitespace.
        // Counting only its trimmed form would allow unbounded hash work in the
        // final publication despite the declared 128-character limit.
        let op_chars = spec.operation_id.chars().count();
        if spec.operation_id.trim().is_empty() || op_chars > MAX_OPERATION_ID_CHARS {
            problems.push(problem(
                "/operation_id".into(),
                "range",
                format!("an operation id is 1 to {MAX_OPERATION_ID_CHARS} characters"),
            ));
        }
        let label = spec.label.trim().to_string();
        let label_chars = label.chars().count();
        if label_chars == 0 || label_chars > MAX_LABEL_CHARS {
            problems.push(problem(
                "/label".into(),
                "range",
                format!("a label is 1 to {MAX_LABEL_CHARS} characters, not {label_chars}"),
            ));
        }
        if spec.steps.is_empty() || spec.steps.len() > MAX_STEPS {
            problems.push(problem(
                "/steps".into(),
                "range",
                format!(
                    "a change-set has 1 to {MAX_STEPS} steps, not {}",
                    spec.steps.len()
                ),
            ));
        }
        let mut arguments = Vec::new();
        for (i, step) in spec.steps.iter().enumerate() {
            let row = capabilities::find(&step.operation);
            // A step commits under agent.changeset.commit's policy, so a row
            // that needs its own approval or the user's consent is never a
            // step (STEP_ROWS is pinned to allowed rows by a test as well).
            let row = row.filter(|row| {
                (STEP_ROWS.contains(&row.id) || proposal && layout::supports(row.id))
                    && step_policy_allows(row)
            });
            let (Some(row), Some(_)) = (row, preparer(&step.operation)) else {
                problems.push(problem(
                    format!("/steps/{i}/operation"),
                    "enum",
                    format!(
                        "{:?} is not a change-set step; steps are {}",
                        step.operation,
                        STEP_ROWS.join(", ")
                    ),
                ));
                continue;
            };
            match registry::validate_in(row, &step.arguments, Registry::PRODUCTION) {
                Ok(args) => arguments.push((i, args)),
                Err(found) => problems.extend(found.into_iter().map(|p| ValidationProblem {
                    path: format!("/steps/{i}/arguments{}", p.path),
                    ..p
                })),
            }
        }
        for (i, read) in spec.reads.iter().enumerate() {
            if let ReadScope::Layer { layer_id } = read
                && self.existing_layer(layer_id).is_err()
            {
                problems.push(problem(
                    format!("/reads/{i}/layer_id"),
                    "missing_target",
                    format!("no layer has the id {layer_id}"),
                ));
            }
        }
        if !problems.is_empty() {
            return Err(ChangeSetError::Invalid(problems));
        }
        self.check_revision(spec.expected_revision)?;
        let mut steps = Vec::new();
        let mut targets: Vec<StepTarget> = Vec::new();
        let mut columns = Vec::new();
        for (i, mut args) in arguments {
            let step = &spec.steps[i];
            let prepare = preparer(&step.operation).expect("validated above");
            let prepared = match prepare(self, &mut args) {
                Ok(p) => p,
                Err(e) => {
                    if let Some(p) = args.take_decode_problem() {
                        return Err(ChangeSetError::Invalid(vec![ValidationProblem {
                            path: format!("/steps/{i}/arguments{}", p.path),
                            ..p
                        }]));
                    }
                    let e = match crate::invoke::validation_problems(e) {
                        Ok(found) => {
                            return Err(ChangeSetError::Invalid(
                                found
                                    .into_iter()
                                    .map(|p| ValidationProblem {
                                        path: format!("/steps/{i}/arguments{}", p.path),
                                        ..p
                                    })
                                    .collect(),
                            ));
                        }
                        Err(e) => e,
                    };
                    if let SessionError::LayerNotFound(id) = &e {
                        return Err(ChangeSetError::Invalid(vec![problem(
                            format!("/steps/{i}/arguments/layer_id"),
                            "missing_target",
                            format!("no layer has the id {id}"),
                        )]));
                    }
                    return Err(e.into());
                }
            };
            let repeated =
                targets
                    .iter()
                    .zip(&steps)
                    .position(|(t, s): (&StepTarget, &StepRecord)| {
                        t.overlaps(&s.path, prepared.target, &prepared.path)
                    });
            if let Some(previous) = repeated {
                return Err(ChangeSetError::Invalid(vec![problem(
                    format!("/steps/{i}"),
                    "duplicate_target",
                    format!(
                        "step {i} ({}) writes {} overlapping step {previous} ({}) at {}; one step per value",
                        step.operation,
                        prepared.path,
                        steps[previous].operation,
                        steps[previous].path
                    ),
                )]));
            }
            let layer = prepared.target.layer();
            steps.push(StepRecord {
                operation: step.operation.clone(),
                arguments: Value::Object(args.values().clone()),
                layer_id: layer.map(|id| id.to_string()),
                layer_revision: layer.map(|id| self.history.layer_revision(id)),
                path: prepared.path,
                before: prepared.before,
                after: None,
                column_snapshot: None,
                noop: prepared.command.is_none(),
            });
            targets.push(prepared.target);
            columns.push(prepared.columns);
        }
        let revision = self.revision();
        let reads = spec
            .reads
            .iter()
            .map(|scope| {
                let revision = match scope {
                    ReadScope::Document => Ok(revision),
                    ReadScope::Layer { layer_id } => self.layer_revision(layer_id),
                };
                revision.map(|revision| ReadRecord {
                    scope: scope.clone(),
                    revision,
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        let record = ChangeSetRecord {
            rollback_scope: ChangeSetRollbackScope::DocumentOnly,
            recovery_directory: None,
            operation_id: spec.operation_id.clone(),
            label,
            document_id: self.document_id().to_string(),
            prepared_revision: revision,
            state: ChangeSetState::Prepared,
            committed_revision: None,
            reverted_revision: None,
            reads,
            steps,
            conflicts: Vec::new(),
            diagnostic: None,
            observed_revision: revision,
        };
        let snapshots = (0..record.steps.len()).map(|_| None).collect();
        let entry = Entry {
            record: record.clone(),
            canonical,
            generation: self.changesets.generation,
            targets,
            columns,
            snapshots,
        };
        let prepared = self.changesets.prepare_insert(entry);
        let displaced =
            self.publish_agent_state(|session| session.changesets.insert_prepared(prepared))?;
        // Eviction may delete retained DuckDB column snapshots.
        drop(displaced);
        Ok(record)
    }

    /// Commit a prepared change-set as exactly one undo step, or report why
    /// not (a conflict, a no-op, an earlier commit, a cancel, a failure).
    /// A lock taken since `begin` is `SessionError::Locked`, with nothing
    /// applied and the record still prepared.
    pub fn commit_change_set(
        &mut self,
        operation_id: &str,
    ) -> Result<ChangeSetOutcome, SessionError> {
        self.commit_prepared_change_set(operation_id, false)
    }

    /// A failed Apply may have left a prepared receipt in the ledger. Ordinary
    /// change-set callers still cannot consume it without a reviewed choice.
    pub(crate) fn commit_prepared_change_set(
        &mut self,
        operation_id: &str,
        proposal: bool,
    ) -> Result<ChangeSetOutcome, SessionError> {
        let index = self
            .changesets
            .index(operation_id)
            .ok_or_else(|| not_found(operation_id))?;
        if !proposal
            && self.changesets.entries[index]
                .record
                .steps
                .iter()
                .any(|step| layout::supports(&step.operation))
        {
            return Err(SessionError::Other(
                "Use the reviewed proposal to change this artwork".into(),
            ));
        }
        let now = self.revision();
        self.changesets.entries[index].record.observed_revision = now;
        if let Some(outcome) = self.change_set_replacement_conflict(index, now) {
            return Ok(outcome);
        }
        let record = &self.changesets.entries[index].record;
        match record.state {
            ChangeSetState::Prepared => {}
            ChangeSetState::Committed | ChangeSetState::Reverted => {
                return Ok(ChangeSetOutcome::AlreadyCommitted(record.clone()));
            }
            ChangeSetState::Cancelled => return Ok(ChangeSetOutcome::Cancelled(record.clone())),
            ChangeSetState::Unchanged => return Ok(ChangeSetOutcome::Unchanged(record.clone())),
            ChangeSetState::Conflict => return Ok(ChangeSetOutcome::Conflict(record.clone())),
            ChangeSetState::Failed => return Ok(ChangeSetOutcome::Failed(record.clone())),
            ChangeSetState::IntegrityError => {
                return Ok(ChangeSetOutcome::IntegrityError(record.clone()));
            }
        }
        let conflicts = self.commit_conflicts(index);
        if !conflicts.is_empty() {
            let record = &mut self.changesets.entries[index].record;
            record.state = ChangeSetState::Conflict;
            record.conflicts = conflicts;
            return Ok(ChangeSetOutcome::Conflict(record.clone()));
        }
        // Prepared again: the values are the ones prepared against, and a
        // lock taken since is refused as the direct call refuses it.
        let steps = self.changesets.entries[index].record.steps.clone();
        let prepared_data = if steps.iter().any(|step| step.operation == "data.join.apply") {
            Some(self.prepare_data_publication()?)
        } else {
            None
        };
        let mut commands = Vec::new();
        let mut moved = Vec::new();
        for (i, step) in steps.iter().enumerate() {
            let prepared = if let Some(data) = &prepared_data {
                self.with_preparing_data(data.link.clone(), |session| {
                    session.prepare_step(&step.operation, &step.arguments)
                })?
            } else {
                self.prepare_step(&step.operation, &step.arguments)?
            };
            // A step that would now write another value than the one its
            // record names (a join whose columns would get other names)
            // is a conflict: its revert could not take back what it wrote.
            let columns = &self.changesets.entries[index].columns[i];
            if prepared.path != step.path || &prepared.columns != columns {
                moved.push(Conflict {
                    step: Some(i),
                    kind: ConflictKind::ValueChanged,
                    path: Some(step.path.clone()),
                    expected: Some(json!({"path": step.path, "columns": columns})),
                    actual: Some(json!({"path": prepared.path, "columns": prepared.columns})),
                    revision: now,
                });
                continue;
            }
            if let Some(command) = prepared.command {
                commands.push(self.changesets.wrap(operation_id, i, command));
            }
        }
        if !moved.is_empty() {
            let record = &mut self.changesets.entries[index].record;
            record.state = ChangeSetState::Conflict;
            record.conflicts = moved;
            return Ok(ChangeSetOutcome::Conflict(record.clone()));
        }
        if commands.is_empty() {
            let record = &mut self.changesets.entries[index].record;
            record.state = ChangeSetState::Unchanged;
            return Ok(ChangeSetOutcome::Unchanged(record.clone()));
        }
        let label = self.changesets.entries[index].record.label.clone();
        let then = self.revision();
        let terrain = steps.iter().any(|s| s.operation.starts_with("terrain."));
        // Capture only after every step has been prepared and every
        // precondition passed. Begin creates no database table. These
        // snapshots belong to the ledger rather than the History commands,
        // whose own backup is consumed by ordinary Undo.
        let mut column_snapshots: Vec<Option<ColumnSnapshot>> = Vec::new();
        for step in &steps {
            let snapshot = if step.operation == "data.column.set" && !step.noop {
                let id = step.layer_id.as_deref().ok_or(SessionError::NoDatabase)?;
                let name = step.arguments["name"].as_str().ok_or_else(|| {
                    SessionError::Other("a prepared column-set has no column name".into())
                })?;
                let (table, column, _) = self.editable_column(id, name)?;
                let link = prepared_data
                    .as_ref()
                    .map(|data| data.link.clone())
                    .unwrap_or(self.data_link()?);
                Some(ColumnSnapshot::capture(link, &table, &column)?)
            } else {
                None
            };
            column_snapshots.push(snapshot);
        }
        let snapshots = self.join_snapshots();
        let private_directory = prepared_data
            .as_ref()
            .map(|data| data.directory_path.clone());
        let mut result = if let Some(data) = prepared_data {
            self.commit_prepared_data(data, label, Some(operation_id.to_string()), commands)
                .map_err(|error| match error {
                    SessionError::Command(error) => error,
                    other => CommandError::Other(other.to_string()),
                })
        } else {
            self.run_change_set(label, operation_id.to_string(), commands)
        };
        if terrain && self.revision() != then {
            self.invalidate_terrain_edits();
        }
        if result.is_err() && self.revision() == then {
            // A rolled-back join snapshot is referenced by no History command.
            self.drop_join_snapshots_since(&snapshots);
            // No effects survived: no record needs the old values.
            column_snapshots
                .iter_mut()
                .for_each(|snapshot| *snapshot = None);
        }
        let retained_private = private_directory.filter(|path| result.is_err() && path.exists());
        if let (Some(path), Err(error)) = (&retained_private, &result) {
            result = Err(CommandError::Other(format!(
                "{error}; private candidate remains at {} for recovery",
                path.display()
            )));
        }
        let after = self.values_after(index);
        let now = self.revision();
        let entry = &mut self.changesets.entries[index];
        entry.record.recovery_directory = retained_private;
        entry.snapshots = column_snapshots;
        let record = &mut entry.record;
        for ((step, value), snapshot) in record.steps.iter_mut().zip(after).zip(&entry.snapshots) {
            step.after = value;
            step.column_snapshot = snapshot.as_ref().map(|snapshot| snapshot.name.clone());
        }
        record.observed_revision = now;
        Ok(match result {
            Ok(()) => {
                record.state = ChangeSetState::Committed;
                record.committed_revision = Some(now);
                record.conflicts.clear();
                ChangeSetOutcome::Committed(record.clone())
            }
            Err(e) if now != then => {
                record.state = ChangeSetState::IntegrityError;
                record.diagnostic = Some(format!(
                    "a command failed ({e}) and reverting the others failed too: the project \
                     moved from revision {then} to {now} and may be changed part way; the \
                     steps' after values are what was found"
                ));
                ChangeSetOutcome::IntegrityError(record.clone())
            }
            Err(CommandError::Cancelled) => {
                record.state = ChangeSetState::Cancelled;
                record.diagnostic =
                    Some("Stop won before commit; every applied command was compensated".into());
                ChangeSetOutcome::Cancelled(record.clone())
            }
            Err(e) => {
                record.state = ChangeSetState::Failed;
                record.diagnostic = Some(format!("a command failed and nothing was applied: {e}"));
                ChangeSetOutcome::Failed(record.clone())
            }
        })
    }

    /// Undo a committed change-set's effect with a compensating commit,
    /// only where each value is still the one it wrote. A value the user
    /// changed since is a conflict and nothing is reverted.
    pub fn revert_change_set(
        &mut self,
        operation_id: &str,
    ) -> Result<ChangeSetOutcome, SessionError> {
        let index = self
            .changesets
            .index(operation_id)
            .ok_or_else(|| not_found(operation_id))?;
        if self.changesets.entries[index]
            .record
            .steps
            .iter()
            .any(|step| layout::supports(&step.operation))
        {
            return Err(SessionError::Other(
                "Use the reviewed proposal to change this artwork".into(),
            ));
        }
        let now = self.revision();
        self.changesets.entries[index].record.observed_revision = now;
        if let Some(outcome) = self.change_set_replacement_conflict(index, now) {
            return Ok(outcome);
        }
        let entry = &self.changesets.entries[index];
        match entry.record.state {
            ChangeSetState::Committed => {}
            // Reverted, and the user undid the revert (or redid the
            // commit): where any value is the change-set's again, revert
            // again; otherwise there is nothing to revert.
            ChangeSetState::Reverted => {
                let live = entry.record.steps.iter().enumerate().any(|(i, step)| {
                    !step.noop
                        && step.after.is_some()
                        && entry.current_value(self, i).ok() == step.after
                });
                if !live {
                    return Ok(ChangeSetOutcome::Unchanged(entry.record.clone()));
                }
            }
            ChangeSetState::IntegrityError => {
                return Ok(ChangeSetOutcome::IntegrityError(entry.record.clone()));
            }
            // Never committed: nothing to revert.
            _ => return Ok(ChangeSetOutcome::Unchanged(entry.record.clone())),
        }
        let mut conflicts = Vec::new();
        if let Some(c) = self.replaced(entry, now) {
            conflicts.push(c);
        }
        let mut to_revert = Vec::new();
        if conflicts.is_empty() {
            for (i, step) in entry.record.steps.iter().enumerate() {
                if step.noop {
                    continue;
                }
                let current = match entry.current_value(self, i) {
                    Ok(v) => v,
                    Err(_) => {
                        conflicts.push(Conflict {
                            step: Some(i),
                            kind: ConflictKind::TargetRemoved,
                            path: Some(step.path.clone()),
                            expected: step.after.clone(),
                            actual: None,
                            revision: now,
                        });
                        continue;
                    }
                };
                if Some(&current) == step.after.as_ref() {
                    to_revert.push(i);
                } else if current != step.before {
                    conflicts.push(Conflict {
                        step: Some(i),
                        kind: ConflictKind::ValueChanged,
                        path: Some(step.path.clone()),
                        expected: step.after.clone(),
                        actual: Some(current),
                        revision: now,
                    });
                }
            }
        }
        if !conflicts.is_empty() {
            let record = &mut self.changesets.entries[index].record;
            record.conflicts = conflicts;
            return Ok(ChangeSetOutcome::Conflict(record.clone()));
        }
        if to_revert.is_empty() {
            // Every value is back at `before` (the user undid the commit):
            // nothing was reverted, so the state stays as it is and a redo
            // followed by a revert still reverts.
            let record = &self.changesets.entries[index].record;
            return Ok(ChangeSetOutcome::Unchanged(record.clone()));
        }
        let steps = self.changesets.entries[index].record.steps.clone();
        let mut commands = Vec::new();
        // A column two steps added (an added one a join also listed) is
        // removed once.
        let mut seen: Vec<(&str, Value)> = Vec::new();
        for i in to_revert {
            if steps[i].operation == "data.column.set" {
                let entry = &self.changesets.entries[index];
                let snapshot = entry.snapshots[i].as_ref().ok_or_else(|| {
                    SessionError::Other("the column-set has no retained snapshot".into())
                })?;
                let id = steps[i]
                    .layer_id
                    .as_deref()
                    .ok_or(SessionError::NoDatabase)?;
                let name = steps[i].arguments["name"].as_str().ok_or_else(|| {
                    SessionError::Other("a prepared column-set has no column name".into())
                })?;
                let (table, column, _) = self.editable_column(id, name)?;
                let command = snapshot.restore_command(Self::parse_id(id)?, table, column);
                commands.push(self.changesets.wrap(operation_id, i, command));
                continue;
            }
            for (operation, arguments) in inverse(&steps[i])? {
                if seen.iter().any(|(o, a)| *o == operation && *a == arguments) {
                    continue;
                }
                let command = if operation == "terrain.pipeline.set" {
                    self.prepare_terrain_inverse(&arguments)?
                } else {
                    self.prepare_step(operation, &arguments)?.command
                };
                if let Some(command) = command {
                    commands.push(self.changesets.wrap(operation_id, i, command));
                }
                seen.push((operation, arguments));
            }
        }
        let label = format!("Revert {}", self.changesets.entries[index].record.label);
        let then = self.revision();
        let terrain = steps.iter().any(|s| s.operation.starts_with("terrain."));
        let result = self.run_change_set(label, format!("{operation_id}/revert"), commands);
        if terrain && self.revision() != then {
            self.invalidate_terrain_edits();
        }
        let found = serde_json::to_string(&self.values_after(index)).unwrap_or_default();
        let now = self.revision();
        let record = &mut self.changesets.entries[index].record;
        record.observed_revision = now;
        Ok(match result {
            Ok(()) => {
                record.state = ChangeSetState::Reverted;
                record.reverted_revision = Some(now);
                record.conflicts.clear();
                ChangeSetOutcome::Committed(record.clone())
            }
            Err(e) if now != then => {
                record.state = ChangeSetState::IntegrityError;
                record.diagnostic = Some(format!(
                    "reverting failed ({e}) and so did undoing the partial revert: the project \
                     moved from revision {then} to {now} and may be changed part way; the \
                     steps' values found were {found}"
                ));
                ChangeSetOutcome::IntegrityError(record.clone())
            }
            Err(CommandError::Cancelled) => {
                record.diagnostic =
                    Some("Stop won before revert commit; no committed values changed".into());
                return Err(SessionError::Cancelled);
            }
            Err(e) => {
                record.diagnostic = Some(format!(
                    "reverting failed and nothing was reverted; the change-set is still \
                     committed: {e}"
                ));
                ChangeSetOutcome::Failed(record.clone())
            }
        })
    }

    /// Cancel a change-set: a prepared one is never applied; a committed
    /// one stays committed and is reported (stopping further work is the
    /// caller's).
    pub fn cancel_change_set(
        &mut self,
        operation_id: &str,
    ) -> Result<ChangeSetOutcome, SessionError> {
        let index = self
            .changesets
            .index(operation_id)
            .ok_or_else(|| not_found(operation_id))?;
        let now = self.revision();
        let mut record = self.changesets.entries[index].record.clone();
        record.observed_revision = now;
        let outcome = match record.state {
            ChangeSetState::Prepared | ChangeSetState::Conflict | ChangeSetState::Cancelled => {
                record.state = ChangeSetState::Cancelled;
                ChangeSetOutcome::Cancelled(record.clone())
            }
            ChangeSetState::Committed | ChangeSetState::Reverted => {
                ChangeSetOutcome::AlreadyCommitted(record.clone())
            }
            ChangeSetState::Unchanged => ChangeSetOutcome::Unchanged(record.clone()),
            ChangeSetState::Failed => ChangeSetOutcome::Failed(record.clone()),
            ChangeSetState::IntegrityError => ChangeSetOutcome::IntegrityError(record.clone()),
        };
        let displaced = self.publish_agent_state(|session| {
            std::mem::replace(&mut session.changesets.entries[index].record, record)
        })?;
        drop(displaced);
        Ok(outcome)
    }

    /// One change-set's record.
    pub fn change_set(&self, operation_id: &str) -> Option<&ChangeSetRecord> {
        self.changesets
            .index(operation_id)
            .map(|i| &self.changesets.entries[i].record)
    }

    /// Every change-set the session keeps, oldest first.
    pub fn change_sets(&self) -> Vec<ChangeSetRecord> {
        self.changesets
            .entries
            .iter()
            .map(|e| e.record.clone())
            .collect()
    }

    /// Make the next commit or revert of `operation_id` fail at step
    /// `index` (tests only).
    #[cfg(test)]
    pub(crate) fn inject_change_set_failure(
        &mut self,
        operation_id: &str,
        index: usize,
        when: FailWhen,
    ) {
        self.changesets
            .failures
            .push((operation_id.to_string(), index, when));
    }

    /// `operation`'s preparer on `arguments`, validated against its row.
    /// A terrain step's [`inverse`] (`terrain.pipeline.set` arguments whose
    /// scale may be null) as the command that restores `/terrain` exactly.
    fn prepare_terrain_inverse(
        &self,
        arguments: &Value,
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        let id = arguments["layer_id"].as_str().unwrap_or_default();
        let pipeline = serde_json::from_value(arguments["pipeline"].clone())?;
        let scale = arguments["map_scale_denominator"].as_f64();
        self.prepare_terrain_restore(id, pipeline, scale)
    }

    fn prepare_step(
        &self,
        operation: &str,
        arguments: &Value,
    ) -> Result<PreparedStep, SessionError> {
        let (Some(row), Some(prepare)) = (capabilities::find(operation), preparer(operation))
        else {
            return Err(SessionError::Other(format!(
                "{operation} is not a change-set step"
            )));
        };
        let mut args =
            registry::validate_in(row, arguments, Registry::PRODUCTION).map_err(|problems| {
                let lines: Vec<String> = problems
                    .iter()
                    .map(|p| format!("{} ({})", p.path, p.code))
                    .collect();
                SessionError::Other(format!("{operation}: {}", lines.join(", ")))
            })?;
        prepare(self, &mut args)
    }

    /// Every command as one transaction labelled `label`, tagged
    /// `operation_id`; the caches follow whatever it did.
    fn run_change_set(
        &mut self,
        label: String,
        operation_id: String,
        commands: Vec<Box<dyn Command>>,
    ) -> Result<(), CommandError> {
        let result =
            self.history
                .transaction_for(&mut self.project, label, Some(operation_id), |h, p| {
                    for command in commands {
                        h.execute(p, command)?;
                    }
                    Ok::<_, CommandError>(())
                });
        self.after_history();
        result
    }

    pub(crate) fn proposal_row_value(&self, step: &StepRecord) -> Result<Value, SessionError> {
        if layout::supports(&step.operation) {
            return layout::value(self, &step.path);
        }
        let id = step
            .layer_id
            .as_deref()
            .ok_or_else(|| SessionError::Other("proposal row has no layer".into()))?;
        let layer = self.existing_layer(id)?;
        let target = if matches!(
            step.operation.as_str(),
            "label.override.set" | "label.override.remove"
        ) {
            StepTarget::Label {
                layer,
                feature_id: step.arguments["feature_id"]
                    .as_i64()
                    .ok_or_else(|| SessionError::Other("invalid retained feature ID".into()))?,
            }
        } else {
            StepTarget::Layer(layer)
        };
        current_value(self, target, &step.path)
    }

    pub(crate) fn prepare_proposal_row_inverse(
        &self,
        step: &StepRecord,
    ) -> Result<Vec<Box<dyn Command>>, SessionError> {
        let mut commands = Vec::new();
        if layout::supports(&step.operation) {
            let inverse = layout::inverse(step)?;
            let prepared = self.prepare_step(&step.operation, &inverse)?;
            if prepared.path != step.path
                || prepared.before
                    != *step
                        .after
                        .as_ref()
                        .ok_or_else(|| SessionError::Other("Missing layout result".into()))?
            {
                return Err(SessionError::Other("The layout value changed".into()));
            }
            return Ok(prepared.command.into_iter().collect());
        }
        for (operation, arguments) in inverse::inverse(step)? {
            let command = if step.path == "/terrain" {
                let layer = self.existing_layer(step.layer_id.as_deref().unwrap_or_default())?;
                self.check_terrain_write_constraints(
                    &[layer],
                    crate::constraint_edits::EditIntent::Capability,
                )?;
                self.prepare_terrain_inverse(&arguments)?
            } else {
                self.prepare_step(operation, &arguments)?.command
            };
            if let Some(command) = command {
                commands.push(command);
            }
        }
        Ok(commands)
    }

    pub(crate) fn run_proposal_compensation(
        &mut self,
        operation_id: String,
        commands: Vec<Box<dyn Command>>,
    ) -> Result<(), CommandError> {
        let revision = self.revision();
        let result = self.run_change_set(
            "Assistant: Revert proposal change".into(),
            operation_id,
            commands,
        );
        if self.revision() != revision {
            self.invalidate_terrain_edits();
        }
        result
    }

    /// The join snapshot tables of the project database.
    fn join_snapshots(&self) -> Vec<String> {
        let Some(db) = &self.db else {
            return Vec::new();
        };
        db.list_tables()
            .map(|tables| {
                tables
                    .into_iter()
                    .map(|t| t.name)
                    .filter(|name| name.starts_with(carto_data::join::JOIN_SNAPSHOT_PREFIX))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Drop the join snapshots that are not among `before` (#505): those
    /// a change-set's commands made in a transaction that was rolled back.
    fn drop_join_snapshots_since(&mut self, before: &[String]) {
        let stray: Vec<String> = self
            .join_snapshots()
            .into_iter()
            .filter(|name| !before.contains(name))
            .collect();
        if stray.is_empty() {
            return;
        }
        self.invalidate_data();
        if let Some(db) = &self.db {
            for name in stray {
                let _ = db.execute_batch(&format!(
                    "DROP TABLE IF EXISTS {};",
                    carto_data::quote_ident(&name)
                ));
            }
        }
    }

    /// Each step's value now, `None` where it cannot be read.
    fn values_after(&self, index: usize) -> Vec<Option<Value>> {
        let entry = &self.changesets.entries[index];
        entry
            .record
            .steps
            .iter()
            .enumerate()
            .map(|(i, _)| entry.current_value(self, i).ok())
            .collect()
    }

    /// The conflict of a document that is no longer the one prepared
    /// against.
    fn replaced(&self, entry: &Entry, now: u64) -> Option<Conflict> {
        let document = self.document_id().to_string();
        (entry.record.document_id != document || entry.generation != self.changesets.generation)
            .then(|| Conflict {
                step: None,
                kind: ConflictKind::DocumentReplaced,
                path: None,
                expected: Some(json!(entry.record.document_id)),
                actual: Some(json!(document)),
                revision: now,
            })
    }

    /// Replacement wins over terminal/idempotent fast paths, including a
    /// previously reverted record whose old values are absent from the new map.
    fn change_set_replacement_conflict(
        &mut self,
        index: usize,
        now: u64,
    ) -> Option<ChangeSetOutcome> {
        let conflict = self.replaced(&self.changesets.entries[index], now)?;
        let record = &mut self.changesets.entries[index].record;
        record.conflicts = vec![conflict];
        if record.state == ChangeSetState::Prepared {
            record.state = ChangeSetState::Conflict;
        }
        Some(ChangeSetOutcome::Conflict(record.clone()))
    }

    /// Every precondition of entry `index` that no longer holds.
    fn commit_conflicts(&self, index: usize) -> Vec<Conflict> {
        let entry = &self.changesets.entries[index];
        let record = &entry.record;
        let now = self.revision();
        if let Some(c) = self.replaced(entry, now) {
            return vec![c];
        }
        if now == record.prepared_revision {
            return Vec::new();
        }
        let mut out = Vec::new();
        for (i, read) in record.reads.iter().enumerate() {
            let actual = match &read.scope {
                ReadScope::Document => Some(now),
                ReadScope::Layer { layer_id } => self.layer_revision(layer_id).ok(),
            };
            if actual != Some(read.revision) {
                out.push(Conflict {
                    step: None,
                    kind: ConflictKind::ReadChanged,
                    path: Some(format!("/reads/{i}")),
                    expected: Some(json!(read.revision)),
                    actual: Some(json!(actual)),
                    revision: now,
                });
            }
        }
        for (i, (step, target)) in record.steps.iter().zip(&entry.targets).enumerate() {
            if let Some(layer) = target.layer() {
                if self.project.layer(layer).is_none() {
                    out.push(Conflict {
                        step: Some(i),
                        kind: ConflictKind::TargetRemoved,
                        path: Some(step.path.clone()),
                        expected: Some(step.before.clone()),
                        actual: None,
                        revision: now,
                    });
                    continue;
                }
                if Some(self.history.layer_revision(layer)) == step.layer_revision {
                    continue;
                }
            }
            match entry.current_value(self, i) {
                Ok(v) if v == step.before => {}
                Ok(v) => out.push(Conflict {
                    step: Some(i),
                    kind: ConflictKind::ValueChanged,
                    path: Some(step.path.clone()),
                    expected: Some(step.before.clone()),
                    actual: Some(v),
                    revision: now,
                }),
                Err(_) => out.push(Conflict {
                    step: Some(i),
                    kind: ConflictKind::TargetRemoved,
                    path: Some(step.path.clone()),
                    expected: Some(step.before.clone()),
                    actual: None,
                    revision: now,
                }),
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::capabilities::conformance::{
        assert_inspect_matches, assert_reads_every_argument, session_with_layer,
    };
    use crate::capabilities::{Effect, find};
    use crate::{ChangeOrigin, InvokeRequest};

    fn spec(operation_id: &str, label: &str, steps: Vec<(&str, Value)>) -> ChangeSetSpec {
        ChangeSetSpec {
            operation_id: operation_id.into(),
            label: label.into(),
            expected_revision: None,
            reads: Vec::new(),
            steps: steps
                .into_iter()
                .map(|(operation, arguments)| ChangeStep {
                    operation: operation.into(),
                    arguments,
                })
                .collect(),
        }
    }

    /// The layer's style with its first symbol layer (the fill) in `color`.
    fn with_fill(s: &Session, layer: &str, color: &str) -> Value {
        let mut style: Value = serde_json::from_str(&s.style_json(layer).unwrap()).unwrap();
        let fill = &mut style["rules"][0]["symbol"]["layers"][0];
        assert_eq!(fill["type"], "fill");
        fill["color"] = json!(color);
        style
    }

    fn fill(s: &Session, layer: &str) -> Value {
        let style: Value = serde_json::from_str(&s.style_json(layer).unwrap()).unwrap();
        style["rules"][0]["symbol"]["layers"][0]["color"].clone()
    }

    fn opacity(s: &Session, layer: &str) -> f32 {
        s.layer(layer).unwrap().opacity
    }

    /// A second layer beside the conformance square.
    fn second_layer(s: &mut Session, dir: &tempfile::TempDir) -> String {
        let path = dir.path().join("second.geojson");
        std::fs::write(
            &path,
            r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"name":"b"},
            "geometry":{"type":"Polygon","coordinates":[[[2,0],[3,0],[3,1],[2,1],[2,0]]]}}]}"#,
        )
        .unwrap();
        let id = s.import_vector(&path, Some("Second")).unwrap().id;
        s.take_change_events();
        id
    }

    fn style_steps(s: &Session, layer: &str, color: &str) -> Vec<(&'static str, Value)> {
        vec![
            (
                "layer.opacity.set",
                json!({"layer_id": layer, "opacity": 0.5}),
            ),
            (
                "layer.blend.set",
                json!({"layer_id": layer, "blend": "multiply"}),
            ),
            (
                "layer.style.set",
                json!({"layer_id": layer, "style": with_fill(s, layer, color)}),
            ),
        ]
    }

    #[test]
    fn three_style_steps_commit_as_one_undo_step_and_revert_keeps_manual_edits() {
        let (mut s, _dir, layer) = session_with_layer();
        let blue = fill(&s, &layer);
        s.set_change_origin(ChangeOrigin::Agent);
        let start = s.revision();
        let record = s
            .begin_change_set(spec(
                "op-style",
                "Style the square",
                style_steps(&s, &layer, "#ff0000"),
            ))
            .unwrap();
        assert_eq!(record.state, ChangeSetState::Prepared);
        assert_eq!(record.prepared_revision, start);
        assert_eq!(s.revision(), start, "begin applies nothing");
        assert!(s.take_change_events().is_empty(), "begin emits nothing");
        assert!(!s.history_is_open());

        let outcome = s.commit_change_set("op-style").unwrap();
        let ChangeSetOutcome::Committed(record) = outcome else {
            panic!("{outcome:?}");
        };
        assert_eq!(s.revision(), start + 1, "three steps, one commit");
        assert_eq!(record.committed_revision, Some(start + 1));
        assert_eq!(s.undo_label(), Some("Style the square"));
        assert_eq!(
            (opacity(&s, &layer), fill(&s, &layer)),
            (0.5, json!("#ff0000"))
        );
        assert_eq!(s.layer(&layer).unwrap().blend, "multiply");
        let events = s.take_change_events();
        assert_eq!(events.len(), 1, "one change event");
        assert_eq!(events[0].operation_id.as_deref(), Some("op-style"));
        assert_eq!(events[0].origin, ChangeOrigin::Agent);
        assert_eq!(events[0].revision, start + 1);
        assert!(record.steps.iter().all(|step| step.after.is_some()));

        // The user renames the layer by hand: a separate undo step that the
        // agent's revert leaves alone.
        s.set_change_origin(ChangeOrigin::Manual);
        assert!(s.rename_layer(&layer, "Mine").unwrap());
        s.set_change_origin(ChangeOrigin::Agent);
        let outcome = s.revert_change_set("op-style").unwrap();
        let ChangeSetOutcome::Committed(record) = outcome else {
            panic!("{outcome:?}");
        };
        assert_eq!(record.state, ChangeSetState::Reverted);
        assert_eq!(record.reverted_revision, Some(start + 3));
        assert_eq!((opacity(&s, &layer), fill(&s, &layer)), (1.0, blue));
        assert_eq!(s.layer(&layer).unwrap().blend, "normal");
        assert_eq!(
            s.layer(&layer).unwrap().name,
            "Mine",
            "the manual edit survives"
        );
        let events = s.take_change_events();
        assert_eq!(
            events.last().and_then(|e| e.operation_id.as_deref()),
            Some("op-style/revert")
        );
        // Undo walks back revert, manual edit, commit: one step each.
        assert_eq!(
            s.undo().unwrap().as_deref(),
            Some("Revert Style the square")
        );
        s.undo().unwrap();
        assert_eq!(s.layer(&layer).unwrap().name, "square");
        assert_eq!(s.undo().unwrap().as_deref(), Some("Style the square"));
        assert_eq!(opacity(&s, &layer), 1.0);
        assert!(!s.history_is_open());
    }

    #[test]
    fn revert_after_a_user_edit_of_the_same_value_is_a_conflict() {
        let (mut s, _dir, layer) = session_with_layer();
        // Blue, then the agent's red.
        assert!(
            s.set_style_json(&layer, &with_fill(&s, &layer, "#0000ff").to_string())
                .unwrap()
        );
        let steps = vec![(
            "layer.style.set",
            json!({"layer_id": layer, "style": with_fill(&s, &layer, "#ff0000")}),
        )];
        s.begin_change_set(spec("op-red", "Make it red", steps))
            .unwrap();
        assert!(matches!(
            s.commit_change_set("op-red").unwrap(),
            ChangeSetOutcome::Committed(_)
        ));
        // The user's green.
        assert!(
            s.set_style_json(&layer, &with_fill(&s, &layer, "#00ff00").to_string())
                .unwrap()
        );
        let revision = s.revision();
        let outcome = s.revert_change_set("op-red").unwrap();
        let ChangeSetOutcome::Conflict(record) = outcome.clone() else {
            panic!("{outcome:?}");
        };
        assert_eq!(fill(&s, &layer), json!("#00ff00"), "green is kept");
        assert_eq!(s.revision(), revision, "nothing was reverted");
        assert_eq!(record.state, ChangeSetState::Committed);
        assert_eq!(record.conflicts.len(), 1);
        let conflict = &record.conflicts[0];
        assert_eq!(conflict.kind, ConflictKind::ValueChanged);
        assert_eq!(conflict.path.as_deref(), Some("/style"));
        assert_eq!(
            conflict.actual.as_ref().unwrap()["rules"][0]["symbol"]["layers"][0]["color"],
            "#00ff00"
        );
        assert_eq!(
            outcome.into_outcome(),
            Outcome::StaleRevision {
                expected: record.committed_revision.unwrap(),
                actual: revision
            }
        );
        // The record keeps saying so.
        assert_eq!(s.change_set("op-red").unwrap().conflicts, record.conflicts);
    }

    #[test]
    fn unrelated_manual_edit_after_prepare_still_commits() {
        let (mut s, _dir, layer) = session_with_layer();
        let steps = vec![(
            "layer.opacity.set",
            json!({"layer_id": layer, "opacity": 0.4}),
        )];
        s.begin_change_set(spec("op-fade", "Fade", steps.clone()))
            .unwrap();
        // The user renames the same layer meanwhile: its revision moves, the
        // opacity does not.
        s.rename_layer(&layer, "Renamed").unwrap();
        assert!(matches!(
            s.commit_change_set("op-fade").unwrap(),
            ChangeSetOutcome::Committed(_)
        ));
        assert_eq!(opacity(&s, &layer), 0.4);
        assert_eq!(s.layer(&layer).unwrap().name, "Renamed");

        // The user changing the very value is a conflict, nothing applied.
        let steps = vec![(
            "layer.opacity.set",
            json!({"layer_id": layer, "opacity": 0.9}),
        )];
        s.begin_change_set(spec("op-fade-2", "Fade more", steps))
            .unwrap();
        s.set_layer_opacity(&layer, 0.7).unwrap();
        let revision = s.revision();
        let ChangeSetOutcome::Conflict(record) = s.commit_change_set("op-fade-2").unwrap() else {
            panic!("not a conflict");
        };
        assert_eq!(record.state, ChangeSetState::Conflict);
        assert_eq!(record.conflicts[0].kind, ConflictKind::ValueChanged);
        assert_eq!(record.conflicts[0].expected, Some(json!(0.4)));
        assert_eq!(record.conflicts[0].actual, Some(json!(0.7)));
        assert_eq!((s.revision(), opacity(&s, &layer)), (revision, 0.7));
        // A conflict is final: committing again reports it, applies nothing.
        assert!(matches!(
            s.commit_change_set("op-fade-2").unwrap(),
            ChangeSetOutcome::Conflict(_)
        ));
        assert_eq!(s.revision(), revision);
    }

    #[test]
    fn read_scopes_conflict_when_what_was_read_changed() {
        let (mut s, dir, layer) = session_with_layer();
        let other = second_layer(&mut s, &dir);
        let steps = vec![(
            "layer.opacity.set",
            json!({"layer_id": layer, "opacity": 0.3}),
        )];
        // The document as a whole: any commit since is a conflict.
        let mut document = spec("op-doc", "Fade", steps.clone());
        document.reads = vec![ReadScope::Document];
        s.begin_change_set(document).unwrap();
        // Another layer read: a change to it is a conflict, a change
        // elsewhere is not.
        let mut read_other = spec("op-other", "Fade", steps.clone());
        read_other.reads = vec![ReadScope::Layer {
            layer_id: other.clone(),
        }];
        s.begin_change_set(read_other).unwrap();
        let mut read_self = spec("op-self", "Fade", steps);
        read_self.reads = vec![ReadScope::Layer {
            layer_id: layer.clone(),
        }];
        let prepared = s.begin_change_set(read_self).unwrap();
        assert_eq!(
            prepared.reads[0].revision,
            s.layer_revision(&layer).unwrap()
        );

        s.rename_layer(&other, "Other").unwrap();
        let ChangeSetOutcome::Conflict(record) = s.commit_change_set("op-doc").unwrap() else {
            panic!("a document read is a conflict after any commit");
        };
        assert_eq!(record.conflicts[0].kind, ConflictKind::ReadChanged);
        assert_eq!(record.conflicts[0].path.as_deref(), Some("/reads/0"));
        let ChangeSetOutcome::Conflict(record) = s.commit_change_set("op-other").unwrap() else {
            panic!("the read layer changed");
        };
        assert_eq!(record.conflicts[0].kind, ConflictKind::ReadChanged);
        assert_eq!(opacity(&s, &layer), 1.0, "conflicts apply nothing");
        assert!(matches!(
            s.commit_change_set("op-self").unwrap(),
            ChangeSetOutcome::Committed(_)
        ));
        assert_eq!(opacity(&s, &layer), 0.3);
        // A removed target is its own conflict.
        let steps = vec![(
            "layer.opacity.set",
            json!({"layer_id": other, "opacity": 0.3}),
        )];
        s.begin_change_set(spec("op-gone", "Fade", steps)).unwrap();
        s.remove_layer(&other).unwrap();
        let ChangeSetOutcome::Conflict(record) = s.commit_change_set("op-gone").unwrap() else {
            panic!("the target is gone");
        };
        assert_eq!(record.conflicts[0].kind, ConflictKind::TargetRemoved);
    }

    #[test]
    fn lock_taken_after_prepare_refuses_the_commit() {
        let (mut s, _dir, layer) = session_with_layer();
        let steps = style_steps(&s, &layer, "#ff0000");
        s.begin_change_set(spec("op-lock", "Style", steps)).unwrap();
        s.set_layer_locked(&layer, true).unwrap();
        let revision = s.revision();
        let refused = s.commit_change_set("op-lock");
        assert!(
            matches!(refused, Err(SessionError::Locked(_))),
            "{refused:?}"
        );
        assert_eq!(s.revision(), revision, "nothing applied");
        assert_eq!(opacity(&s, &layer), 1.0);
        assert_eq!(
            s.change_set("op-lock").unwrap().state,
            ChangeSetState::Prepared
        );
        assert!(!s.history_is_open());
        // Through invoke the lock is the row's unlocked prerequisite.
        let outcome = s.invoke(InvokeRequest::new(
            "agent.changeset.commit",
            json!({"operation_id": "op-lock"}),
        ));
        assert_eq!(
            outcome,
            Outcome::Denied {
                diagnostic: None,
                reason_code: "prerequisite.unlocked".into(),
                scope: "agent.changeset.commit".into()
            }
        );
        // Unlocked again (the lock's own revision moved, the values did not),
        // it commits.
        s.set_layer_locked(&layer, false).unwrap();
        assert!(matches!(
            s.commit_change_set("op-lock").unwrap(),
            ChangeSetOutcome::Committed(_)
        ));
        // A step on a locked layer is refused at begin as the direct call is.
        s.set_layer_locked(&layer, true).unwrap();
        let steps = vec![(
            "layer.opacity.set",
            json!({"layer_id": layer, "opacity": 0.2}),
        )];
        assert!(matches!(
            s.begin_change_set(spec("op-locked", "Fade", steps)),
            Err(ChangeSetError::Session(SessionError::Locked(_)))
        ));
        // Visibility works on locked layers, directly and in a change-set.
        let steps = vec![(
            "layer.visibility.set",
            json!({"layer_id": layer, "visible": false}),
        )];
        s.begin_change_set(spec("op-hide", "Hide", steps)).unwrap();
        assert!(matches!(
            s.commit_change_set("op-hide").unwrap(),
            ChangeSetOutcome::Committed(_)
        ));
        assert!(!s.layer(&layer).unwrap().visible);
    }

    #[test]
    fn injected_apply_failure_leaves_nothing_applied() {
        let (mut s, _dir, layer) = session_with_layer();
        let blue = fill(&s, &layer);
        let steps = style_steps(&s, &layer, "#ff0000");
        s.begin_change_set(spec("op-fail", "Style", steps)).unwrap();
        s.inject_change_set_failure("op-fail", 2, FailWhen::Apply);
        let revision = s.revision();
        let undo = s.undo_label().map(str::to_string);
        let outcome = s.commit_change_set("op-fail").unwrap();
        let ChangeSetOutcome::Failed(record) = outcome.clone() else {
            panic!("{outcome:?}");
        };
        assert_eq!(record.state, ChangeSetState::Failed);
        assert!(
            record
                .diagnostic
                .as_deref()
                .unwrap()
                .contains("injected apply failure")
        );
        assert_eq!(s.revision(), revision, "no half-applied commit");
        assert_eq!((opacity(&s, &layer), fill(&s, &layer)), (1.0, blue));
        assert_eq!(s.layer(&layer).unwrap().blend, "normal");
        assert_eq!(s.undo_label().map(str::to_string), undo, "no undo step");
        assert!(s.take_change_events().is_empty());
        assert!(!s.history_is_open());
        let Outcome::Failed { message } = outcome.into_outcome() else {
            panic!("not failed");
        };
        assert!(message.contains("change-set op-fail failed"), "{message}");
        // A failed change-set never commits later.
        assert!(matches!(
            s.commit_change_set("op-fail").unwrap(),
            ChangeSetOutcome::Failed(_)
        ));
        assert_eq!(s.revision(), revision);
    }

    #[test]
    fn injected_revert_failure_is_an_integrity_error_with_evidence() {
        let (mut s, _dir, layer) = session_with_layer();
        // The second command fails and undoing the first fails too.
        let steps = style_steps(&s, &layer, "#ff0000");
        s.begin_change_set(spec("op-broken", "Style", steps))
            .unwrap();
        s.inject_change_set_failure("op-broken", 0, FailWhen::Revert);
        s.inject_change_set_failure("op-broken", 1, FailWhen::Apply);
        let revision = s.revision();
        let outcome = s.commit_change_set("op-broken").unwrap();
        let ChangeSetOutcome::IntegrityError(record) = outcome.clone() else {
            panic!("{outcome:?}");
        };
        assert!(s.revision() > revision, "the partial change is a commit");
        assert_eq!(record.observed_revision, s.revision());
        let diagnostic = record.diagnostic.clone().unwrap();
        assert!(
            diagnostic.contains("injected apply failure"),
            "{diagnostic}"
        );
        assert!(diagnostic.contains(&format!("from revision {revision}")));
        // The evidence: what each step found afterwards (the opacity was
        // left applied).
        assert_eq!(record.steps[0].after, Some(json!(0.5)));
        assert_eq!(record.steps[0].before, json!(1.0));
        assert_eq!(
            s.change_set("op-broken").unwrap().state,
            ChangeSetState::IntegrityError
        );
        assert!(!s.history_is_open());
        let Outcome::Failed { message } = outcome.into_outcome() else {
            panic!("an integrity error is never success");
        };
        assert!(message.contains("integrity_error"), "{message}");

        // A failing compensation: committed, then the revert breaks.
        let (mut s, _dir, layer) = session_with_layer();
        let steps = style_steps(&s, &layer, "#ff0000");
        s.begin_change_set(spec("op-revert", "Style", steps))
            .unwrap();
        s.commit_change_set("op-revert").unwrap();
        s.inject_change_set_failure("op-revert", 0, FailWhen::Revert);
        s.inject_change_set_failure("op-revert", 1, FailWhen::Apply);
        let revision = s.revision();
        let ChangeSetOutcome::IntegrityError(record) = s.revert_change_set("op-revert").unwrap()
        else {
            panic!("not an integrity error");
        };
        assert!(s.revision() > revision);
        assert!(record.diagnostic.unwrap().contains("values found"));
        // Only a revert failure that rolls back cleanly keeps it committed.
        let (mut s, _dir, layer) = session_with_layer();
        let steps = style_steps(&s, &layer, "#ff0000");
        s.begin_change_set(spec("op-r2", "Style", steps)).unwrap();
        s.commit_change_set("op-r2").unwrap();
        s.inject_change_set_failure("op-r2", 1, FailWhen::Apply);
        let revision = s.revision();
        let ChangeSetOutcome::Failed(record) = s.revert_change_set("op-r2").unwrap() else {
            panic!("not failed");
        };
        assert_eq!(s.revision(), revision);
        assert_eq!(record.state, ChangeSetState::Committed);
        assert_eq!(opacity(&s, &layer), 0.5, "still committed");
    }

    #[test]
    fn cancel_before_and_after_commit() {
        let (mut s, _dir, layer) = session_with_layer();
        let steps = vec![(
            "layer.opacity.set",
            json!({"layer_id": layer, "opacity": 0.5}),
        )];
        s.begin_change_set(spec("op-a", "Fade", steps.clone()))
            .unwrap();
        let revision = s.revision();
        assert!(matches!(
            s.cancel_change_set("op-a").unwrap(),
            ChangeSetOutcome::Cancelled(_)
        ));
        assert!(matches!(
            s.commit_change_set("op-a").unwrap(),
            ChangeSetOutcome::Cancelled(_)
        ));
        assert_eq!((s.revision(), opacity(&s, &layer)), (revision, 1.0));
        assert!(s.take_change_events().is_empty());

        s.begin_change_set(spec("op-b", "Fade", steps)).unwrap();
        s.commit_change_set("op-b").unwrap();
        let committed = s.revision();
        let outcome = s.cancel_change_set("op-b").unwrap();
        let ChangeSetOutcome::AlreadyCommitted(record) = outcome.clone() else {
            panic!("{outcome:?}");
        };
        assert_eq!(record.state, ChangeSetState::Committed);
        assert_eq!(
            s.revision(),
            committed,
            "cancel after commit undoes nothing"
        );
        let Outcome::Success { summary, .. } = outcome.into_outcome() else {
            panic!("an earlier commit is reported");
        };
        assert!(summary.contains("already committed"), "{summary}");
    }

    #[test]
    fn duplicate_operation_id_returns_the_record_or_is_refused() {
        let (mut s, _dir, layer) = session_with_layer();
        let steps = vec![(
            "layer.opacity.set",
            json!({"layer_id": layer, "opacity": 0.5}),
        )];
        let first = s
            .begin_change_set(spec("op-dup", "Fade", steps.clone()))
            .unwrap();
        let again = s
            .begin_change_set(spec("op-dup", "Fade", steps.clone()))
            .unwrap();
        assert_eq!(first, again);
        assert_eq!(s.change_sets().len(), 1);
        let changed = vec![(
            "layer.opacity.set",
            json!({"layer_id": layer, "opacity": 0.6}),
        )];
        let Err(ChangeSetError::Invalid(problems)) =
            s.begin_change_set(spec("op-dup", "Fade", changed))
        else {
            panic!("a changed payload under the same id was accepted");
        };
        assert_eq!(problems[0].code, "operation_id_reused");
        assert_eq!(problems[0].path, "/operation_id");
        // A retried commit applies once.
        s.commit_change_set("op-dup").unwrap();
        let revision = s.revision();
        assert!(matches!(
            s.commit_change_set("op-dup").unwrap(),
            ChangeSetOutcome::AlreadyCommitted(_)
        ));
        assert_eq!(s.revision(), revision, "no duplicate commit");
        // A retried begin after the commit returns the committed record.
        assert_eq!(
            s.begin_change_set(spec("op-dup", "Fade", steps))
                .unwrap()
                .state,
            ChangeSetState::Committed
        );
    }

    /// The model's thinking and the user's answer happen between `begin`
    /// and `commit`: no transaction is open then, and a manual edit made
    /// meanwhile is its own undo step.
    #[test]
    fn no_history_transaction_stays_open_across_a_model_wait() {
        let (mut s, dir, layer) = session_with_layer();
        let other = second_layer(&mut s, &dir);
        let steps = style_steps(&s, &layer, "#ff0000");
        assert!(!s.history_is_open());
        s.begin_change_set(spec("op-wait", "Style", steps)).unwrap();
        assert!(!s.history_is_open(), "after begin");
        // The wait: the user edits another layer.
        s.set_layer_opacity(&other, 0.8).unwrap();
        assert!(!s.history_is_open(), "across the wait");
        s.commit_change_set("op-wait").unwrap();
        assert!(!s.history_is_open(), "after commit");
        assert_eq!(s.undo().unwrap().as_deref(), Some("Style"));
        assert_eq!(opacity(&s, &other), 0.8, "the manual step is separate");
        s.undo().unwrap();
        assert_eq!(opacity(&s, &other), 1.0);
        // Undoing the commit by hand leaves nothing to revert.
        assert!(matches!(
            s.revert_change_set("op-wait").unwrap(),
            ChangeSetOutcome::Unchanged(_)
        ));
    }

    fn fade(layer: &str, to: f64) -> Vec<(&'static str, Value)> {
        vec![(
            "layer.opacity.set",
            json!({"layer_id": layer, "opacity": to}),
        )]
    }

    fn state(s: &Session, op: &str) -> ChangeSetState {
        s.change_set(op).unwrap().state
    }

    /// The state follows the values through the user's undo and redo: a
    /// revert that found nothing to do leaves the record committed, and a
    /// revert the user undid can be made again.
    #[test]
    fn revert_follows_undo_and_redo() {
        let (mut s, _dir, layer) = session_with_layer();
        s.begin_change_set(spec("op-u", "Fade", fade(&layer, 0.5)))
            .unwrap();
        s.commit_change_set("op-u").unwrap();
        assert_eq!(s.undo().unwrap().as_deref(), Some("Fade"));
        assert_eq!(opacity(&s, &layer), 1.0);
        let revision = s.revision();
        assert!(matches!(
            s.revert_change_set("op-u").unwrap(),
            ChangeSetOutcome::Unchanged(_)
        ));
        assert_eq!(s.revision(), revision, "nothing to revert, nothing done");
        assert_eq!(state(&s, "op-u"), ChangeSetState::Committed);
        // Redo: the agent's value is live again, and revert reverts it.
        assert_eq!(s.redo().unwrap().as_deref(), Some("Fade"));
        assert_eq!(opacity(&s, &layer), 0.5);
        let ChangeSetOutcome::Committed(record) = s.revert_change_set("op-u").unwrap() else {
            panic!("the redone commit was not reverted");
        };
        assert_eq!(record.state, ChangeSetState::Reverted);
        assert_eq!(opacity(&s, &layer), 1.0);
        assert_eq!(s.undo_label(), Some("Revert Fade"));
        // A second revert has nothing to do.
        assert!(matches!(
            s.revert_change_set("op-u").unwrap(),
            ChangeSetOutcome::Unchanged(_)
        ));
        // The user undoes the revert: the agent's value is back, and a
        // revert reverts it again.
        assert_eq!(s.undo().unwrap().as_deref(), Some("Revert Fade"));
        assert_eq!(opacity(&s, &layer), 0.5);
        let ChangeSetOutcome::Committed(record) = s.revert_change_set("op-u").unwrap() else {
            panic!("an undone revert could not be made again");
        };
        assert_eq!(record.state, ChangeSetState::Reverted);
        assert_eq!(record.reverted_revision, Some(s.revision()));
        assert_eq!(opacity(&s, &layer), 1.0);
        // The user undoes it and edits the value: none of the change-set's
        // values is live, so nothing is reverted and the user's value stays.
        s.undo().unwrap();
        s.set_layer_opacity(&layer, 0.8).unwrap();
        let revision = s.revision();
        assert!(matches!(
            s.revert_change_set("op-u").unwrap(),
            ChangeSetOutcome::Unchanged(_)
        ));
        assert_eq!((s.revision(), opacity(&s, &layer)), (revision, 0.8));
        assert_eq!(state(&s, "op-u"), ChangeSetState::Reverted);
        assert!(!s.history_is_open());
    }

    /// Save between begin and commit and between commit and revert keeps
    /// the document's identity, so both still work, and what is saved is
    /// what the package reopens with. Closing the session with a prepared
    /// change-set leaves nothing behind.
    #[test]
    fn save_and_close_around_a_change_set() {
        let (mut s, dir, layer) = session_with_layer();
        let package = dir.path().join("doc.bcarto");
        s.save_package(&package).unwrap();
        let document = s.document_id();
        s.begin_change_set(spec("op-save", "Fade", fade(&layer, 0.5)))
            .unwrap();
        // Save during preparation.
        s.save_package(&package).unwrap();
        assert_eq!(s.document_id(), document, "a save keeps the identity");
        assert!(!s.history_is_open());
        assert_eq!(state(&s, "op-save"), ChangeSetState::Prepared);
        assert!(matches!(
            s.commit_change_set("op-save").unwrap(),
            ChangeSetOutcome::Committed(_)
        ));
        s.save_package(&package).unwrap();
        let reopened = Session::open_package(&package).unwrap();
        assert_eq!(opacity(&reopened, &layer), 0.5, "the commit is saved");
        assert!(reopened.change_sets().is_empty(), "the ledger is memory");
        drop(reopened);
        // Save, then revert.
        assert!(matches!(
            s.revert_change_set("op-save").unwrap(),
            ChangeSetOutcome::Committed(_)
        ));
        s.save_package(&package).unwrap();
        let reopened = Session::open_package(&package).unwrap();
        assert_eq!(opacity(&reopened, &layer), 1.0, "the revert is saved");
        drop(reopened);

        // Close with a prepared change-set: nothing applied, nothing kept.
        s.begin_change_set(spec("op-close", "Fade", fade(&layer, 0.25)))
            .unwrap();
        let saved = s.revision();
        drop(s);
        let mut s = Session::open_package(&package).unwrap();
        assert_eq!(opacity(&s, &layer), 1.0);
        assert_eq!(s.revision(), saved);
        assert!(s.change_sets().is_empty());
        assert!(!s.history_is_open());
        assert!(s.commit_change_set("op-close").is_err(), "unknown here");
        let leftovers: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|name| name != "doc.bcarto" && !name.ends_with(".geojson"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }

    /// An undo between begin and commit is a change like any other: an
    /// undone edit of a written value is a conflict, of another layer it
    /// is not.
    #[test]
    fn undo_during_preparation() {
        let (mut s, dir, layer) = session_with_layer();
        let other = second_layer(&mut s, &dir);
        // The user's edit of the target, then the agent prepares against
        // it, then the user undoes it.
        s.set_layer_opacity(&layer, 0.8).unwrap();
        s.begin_change_set(spec("op-target", "Fade", fade(&layer, 0.5)))
            .unwrap();
        s.undo().unwrap();
        assert!(!s.history_is_open());
        let revision = s.revision();
        let ChangeSetOutcome::Conflict(record) = s.commit_change_set("op-target").unwrap() else {
            panic!("committed over an undone value");
        };
        assert_eq!(record.conflicts[0].kind, ConflictKind::ValueChanged);
        assert_eq!(record.conflicts[0].expected, Some(json!(0.8)));
        assert_eq!((s.revision(), opacity(&s, &layer)), (revision, 1.0));
        // An undone edit of another layer leaves the change-set to commit.
        s.set_layer_opacity(&other, 0.8).unwrap();
        s.begin_change_set(spec("op-other", "Fade", fade(&layer, 0.5)))
            .unwrap();
        s.undo().unwrap();
        assert!(matches!(
            s.commit_change_set("op-other").unwrap(),
            ChangeSetOutcome::Committed(_)
        ));
        assert_eq!((opacity(&s, &layer), opacity(&s, &other)), (0.5, 1.0));
        assert_eq!(s.undo_label(), Some("Fade"));
    }

    /// Cancel at every state a change-set can be in.
    #[test]
    fn cancel_at_each_boundary() {
        let (mut s, _dir, layer) = session_with_layer();
        // (operation id, how it got there, the state, cancel's outcome)
        let mut cases: Vec<(&str, ChangeSetState, &str)> = Vec::new();

        s.begin_change_set(spec("prepared", "Fade", fade(&layer, 0.5)))
            .unwrap();
        cases.push(("prepared", ChangeSetState::Cancelled, "cancelled"));

        s.begin_change_set(spec("conflict", "Fade", fade(&layer, 0.5)))
            .unwrap();
        s.set_layer_opacity(&layer, 0.9).unwrap();
        assert!(matches!(
            s.commit_change_set("conflict").unwrap(),
            ChangeSetOutcome::Conflict(_)
        ));
        cases.push(("conflict", ChangeSetState::Cancelled, "cancelled"));

        s.begin_change_set(spec("unchanged", "Same", fade(&layer, 0.9)))
            .unwrap();
        assert!(matches!(
            s.commit_change_set("unchanged").unwrap(),
            ChangeSetOutcome::Unchanged(_)
        ));
        cases.push(("unchanged", ChangeSetState::Unchanged, "unchanged"));

        s.begin_change_set(spec("committed", "Fade", fade(&layer, 0.5)))
            .unwrap();
        s.commit_change_set("committed").unwrap();
        cases.push(("committed", ChangeSetState::Committed, "already"));

        s.begin_change_set(spec("reverted", "Fade", fade(&layer, 0.4)))
            .unwrap();
        s.commit_change_set("reverted").unwrap();
        assert!(matches!(
            s.revert_change_set("reverted").unwrap(),
            ChangeSetOutcome::Committed(_)
        ));
        cases.push(("reverted", ChangeSetState::Reverted, "already"));

        s.begin_change_set(spec("failed", "Fade", fade(&layer, 0.3)))
            .unwrap();
        s.inject_change_set_failure("failed", 0, FailWhen::Apply);
        assert!(matches!(
            s.commit_change_set("failed").unwrap(),
            ChangeSetOutcome::Failed(_)
        ));
        cases.push(("failed", ChangeSetState::Failed, "failed"));

        s.set_layer_opacity(&layer, 1.0).unwrap();
        let steps = style_steps(&s, &layer, "#ff0000");
        s.begin_change_set(spec("integrity", "Style", steps))
            .unwrap();
        s.inject_change_set_failure("integrity", 0, FailWhen::Revert);
        s.inject_change_set_failure("integrity", 1, FailWhen::Apply);
        assert!(matches!(
            s.commit_change_set("integrity").unwrap(),
            ChangeSetOutcome::IntegrityError(_)
        ));
        cases.push(("integrity", ChangeSetState::IntegrityError, "failed"));

        s.take_change_events();
        for (op, after, expected) in cases {
            let revision = s.revision();
            let values = s.project_json().unwrap();
            let outcome = s.cancel_change_set(op).unwrap();
            let got = match &outcome {
                ChangeSetOutcome::Cancelled(_) => "cancelled",
                ChangeSetOutcome::Unchanged(_) => "unchanged",
                ChangeSetOutcome::AlreadyCommitted(_) => "already",
                ChangeSetOutcome::Failed(_) | ChangeSetOutcome::IntegrityError(_) => "failed",
                other => panic!("{op}: {other:?}"),
            };
            assert_eq!(got, expected, "{op}");
            assert_eq!(outcome.record().state, after, "{op}");
            assert_eq!(state(&s, op), after, "{op}");
            assert_eq!(s.revision(), revision, "{op}: cancel changes nothing");
            assert_eq!(s.project_json().unwrap(), values, "{op}");
            assert!(s.take_change_events().is_empty(), "{op}");
            // A second cancel reports the same.
            assert_eq!(s.cancel_change_set(op).unwrap().record().state, after);
            // A cancelled one never commits afterwards.
            if after == ChangeSetState::Cancelled {
                assert!(matches!(
                    s.commit_change_set(op).unwrap(),
                    ChangeSetOutcome::Cancelled(_)
                ));
                assert_eq!(s.revision(), revision);
            }
        }
        assert!(!s.history_is_open());
    }

    /// Save As keeps the session's history: a committed change-set stays
    /// revertible under the copy's identity.
    #[test]
    fn save_as_keeps_committed_change_sets_revertible() {
        let (mut s, _dir, layer) = session_with_layer();
        s.begin_change_set(spec("op-copy", "Fade", fade(&layer, 0.5)))
            .unwrap();
        s.commit_change_set("op-copy").unwrap();
        s.begin_change_set(spec("op-pending", "Fade", fade(&layer, 0.25)))
            .unwrap();
        let copy = s.fork_document_identity();
        assert_eq!(
            s.change_set("op-copy").unwrap().document_id,
            copy.to_string()
        );
        let ChangeSetOutcome::Committed(record) = s.revert_change_set("op-copy").unwrap() else {
            panic!("Save As made a committed change-set unrevertible");
        };
        assert_eq!(record.state, ChangeSetState::Reverted);
        assert_eq!(opacity(&s, &layer), 1.0);
        // A prepared one stays against the original.
        let ChangeSetOutcome::Conflict(record) = s.commit_change_set("op-pending").unwrap() else {
            panic!("a prepared change-set followed Save As");
        };
        assert_eq!(record.conflicts[0].kind, ConflictKind::DocumentReplaced);
    }

    /// A retry after its record was evicted is refused, never applied
    /// twice.
    #[test]
    fn evicted_operation_ids_are_not_reused() {
        let (mut s, _dir, layer) = session_with_layer();
        s.begin_change_set(spec("first", "Fade", fade(&layer, 0.5)))
            .unwrap();
        s.commit_change_set("first").unwrap();
        for i in 0..LEDGER_CAPACITY {
            let op = format!("c{i}");
            let to = if i % 2 == 0 { 0.25 } else { 0.5 };
            s.begin_change_set(spec(&op, "Fade", fade(&layer, to)))
                .unwrap();
            assert!(matches!(
                s.commit_change_set(&op).unwrap(),
                ChangeSetOutcome::Committed(_)
            ));
        }
        assert!(s.change_set("first").is_none(), "evicted");
        let revision = s.revision();
        let Err(ChangeSetError::Invalid(problems)) =
            s.begin_change_set(spec("first", "Fade", fade(&layer, 0.5)))
        else {
            panic!("an evicted id was prepared again");
        };
        assert_eq!(problems[0].code, "operation_id_reused");
        assert!(problems[0].message.contains("committed"), "{problems:?}");
        assert_eq!(s.revision(), revision);
        assert!(s.change_set("first").is_none());
    }

    #[test]
    fn degenerate_view_extents_are_refused() {
        let (mut s, _dir, _layer) = session_with_layer();
        for extent in [
            json!({"min_x": 2.0, "min_y": 0.0, "max_x": 2.0, "max_y": 1.0}),
            json!({"min_x": 0.0, "min_y": 3.0, "max_x": 1.0, "max_y": 1.0}),
        ] {
            let Err(ChangeSetError::Invalid(problems)) = s.begin_change_set(spec(
                "op-view",
                "Zoom",
                vec![("view.extent.set", json!({ "extent": extent }))],
            )) else {
                panic!("{extent} was accepted");
            };
            assert_eq!(problems[0].path, "/steps/0/arguments/extent");
            assert_eq!(problems[0].code, "range");
        }
        assert!(s.change_sets().is_empty());
    }

    #[test]
    fn replaced_document_is_a_conflict() {
        let (mut s, _dir, layer) = session_with_layer();
        let saved = s.project_json().unwrap();
        let steps = vec![(
            "layer.opacity.set",
            json!({"layer_id": layer, "opacity": 0.5}),
        )];
        s.begin_change_set(spec("op-replaced", "Fade", steps.clone()))
            .unwrap();
        // Revert to the saved file: the same document, reopened.
        s.load_project_json(&saved).unwrap();
        let ChangeSetOutcome::Conflict(record) = s.commit_change_set("op-replaced").unwrap() else {
            panic!("committed onto a replaced document");
        };
        assert_eq!(record.conflicts[0].kind, ConflictKind::DocumentReplaced);
        assert_eq!(opacity(&s, &layer), 1.0);
        // Another document.
        s.begin_change_set(spec("op-other-doc", "Fade", steps))
            .unwrap();
        s.fork_document_identity();
        let ChangeSetOutcome::Conflict(record) = s.commit_change_set("op-other-doc").unwrap()
        else {
            panic!("committed onto another document");
        };
        assert_eq!(record.conflicts[0].kind, ConflictKind::DocumentReplaced);
    }

    #[test]
    fn label_and_view_steps_commit_and_revert() {
        let (mut s, _dir, layer) = session_with_layer();
        let feature = s
            .query_table(&layer, &crate::TableQuery::default())
            .unwrap()
            .rows[0]
            .feature_id;
        let extent = s.view_extent();
        let steps = vec![
            (
                "label.override.set",
                json!({"layer_id": layer, "feature_id": feature,
                       "override": {"rotation_deg": 15.0, "text": "A"}}),
            ),
            (
                "view.extent.set",
                json!({"extent": {"min_x": 0.0, "min_y": 0.0, "max_x": 2.0, "max_y": 2.0}}),
            ),
            (
                "layer.scale_range.set",
                json!({"layer_id": layer, "min_scale": 1000.0}),
            ),
            (
                "layer.name.set",
                json!({"layer_id": layer, "name": "Labelled"}),
            ),
            (
                "layer.visibility.set",
                json!({"layer_id": layer, "visible": true}),
            ),
        ];
        let record = s.begin_change_set(spec("op-misc", "Label", steps)).unwrap();
        assert!(record.steps[4].noop, "already visible");
        assert_eq!(record.steps[0].path, format!("/labels/{feature}"));
        assert_eq!(record.steps[0].before, Value::Null);
        s.commit_change_set("op-misc").unwrap();
        assert_eq!(s.label_overrides(&layer).unwrap().len(), 1);
        assert_eq!(s.view_extent(), Bbox::new(0.0, 0.0, 2.0, 2.0));
        assert_eq!(s.layer(&layer).unwrap().min_scale, Some(1000.0));
        assert!(matches!(
            s.revert_change_set("op-misc").unwrap(),
            ChangeSetOutcome::Committed(_)
        ));
        assert!(s.label_overrides(&layer).unwrap().is_empty());
        assert_eq!(s.view_extent(), extent);
        assert_eq!(s.layer(&layer).unwrap().min_scale, None);
        assert_eq!(s.layer(&layer).unwrap().name, "square");
        // Reverting again has nothing to do.
        assert!(matches!(
            s.revert_change_set("op-misc").unwrap(),
            ChangeSetOutcome::Unchanged(_)
        ));
        // Removing an override reverts to it.
        s.set_label_override(
            &layer,
            feature,
            LabelOverride {
                hidden: true,
                ..LabelOverride::default()
            },
        )
        .unwrap();
        let steps = vec![(
            "label.override.remove",
            json!({"layer_id": layer, "feature_id": feature}),
        )];
        s.begin_change_set(spec("op-unlabel", "Unlabel", steps))
            .unwrap();
        s.commit_change_set("op-unlabel").unwrap();
        assert!(s.label_overrides(&layer).unwrap().is_empty());
        s.revert_change_set("op-unlabel").unwrap();
        assert!(s.label_overrides(&layer).unwrap()[0].1.hidden);
        // Every step a no-op: nothing to commit.
        let steps = vec![(
            "layer.name.set",
            json!({"layer_id": layer, "name": "square"}),
        )];
        s.begin_change_set(spec("op-noop", "Nothing", steps))
            .unwrap();
        let revision = s.revision();
        let outcome = s.commit_change_set("op-noop").unwrap();
        assert!(matches!(outcome, ChangeSetOutcome::Unchanged(_)));
        assert_eq!(outcome.into_outcome(), Outcome::Unchanged { revision });
    }

    #[test]
    fn begin_refuses_overlapping_bulk_and_feature_label_steps_without_effects() {
        for operation in ["label.override.set", "label.override.remove"] {
            for bulk_first in [false, true] {
                for seeded in [false, true] {
                    let (mut s, _dir, layer) = session_with_layer();
                    let feature = s
                        .query_table(&layer, &crate::TableQuery::default())
                        .unwrap()
                        .rows[0]
                        .feature_id;
                    if seeded {
                        s.set_label_override(
                            &layer,
                            feature,
                            LabelOverride {
                                hidden: true,
                                ..LabelOverride::default()
                            },
                        )
                        .unwrap();
                    }
                    s.take_change_events();
                    let before = s.label_overrides(&layer).unwrap();
                    let revision = s.revision();
                    let undo = s.undo_label().map(str::to_owned);
                    let mut arguments = json!({"layer_id": layer, "feature_id": feature});
                    if operation == "label.override.set" {
                        arguments["override"] = json!({"rotation_deg": 15.0});
                    }
                    let mut steps = vec![
                        (operation, arguments),
                        ("label.layer_overrides.remove", json!({"layer_id": layer})),
                    ];
                    if bulk_first {
                        steps.reverse();
                    }
                    let first = steps[0].0;
                    let second = steps[1].0;
                    let outcome = s.invoke(InvokeRequest::new(
                        "agent.changeset.begin",
                        serde_json::to_value(spec("overlap", "Label edits", steps)).unwrap(),
                    ));
                    let Outcome::ValidationError { errors: problems } = outcome else {
                        panic!(
                            "accepted overlapping {operation}, bulk_first={bulk_first}, seeded={seeded}"
                        );
                    };
                    assert_eq!(problems.len(), 1);
                    assert_eq!(problems[0].path, "/steps/1");
                    assert_eq!(problems[0].code, "duplicate_target");
                    assert!(problems[0].message.contains(&format!("step 0 ({first})")));
                    assert!(problems[0].message.contains(&format!("step 1 ({second})")));
                    assert_eq!(s.label_overrides(&layer).unwrap(), before);
                    assert_eq!(s.revision(), revision);
                    assert_eq!(s.undo_label(), undo.as_deref());
                    assert!(s.change_sets().is_empty());
                    assert!(s.take_change_events().is_empty());
                    assert!(!s.history_is_open());
                }
            }
        }
    }

    #[test]
    fn bulk_and_feature_labels_on_different_layers_commit_and_revert() {
        for operation in ["label.override.set", "label.override.remove"] {
            for bulk_first in [false, true] {
                let (mut s, dir, a) = session_with_layer();
                let b = second_layer(&mut s, &dir);
                let feature = |s: &Session, layer: &str| {
                    s.query_table(layer, &crate::TableQuery::default())
                        .unwrap()
                        .rows[0]
                        .feature_id
                };
                let fa = feature(&s, &a);
                let fb = feature(&s, &b);
                for (layer, fid) in [(&a, fa), (&b, fb)] {
                    s.set_label_override(
                        layer,
                        fid,
                        LabelOverride {
                            hidden: true,
                            ..LabelOverride::default()
                        },
                    )
                    .unwrap();
                }
                s.take_change_events();
                let before_a = s.label_overrides(&a).unwrap();
                let before_b = s.label_overrides(&b).unwrap();
                let revision = s.revision();
                let mut arguments = json!({"layer_id": b, "feature_id": fb});
                if operation == "label.override.set" {
                    arguments["override"] = json!({"rotation_deg": 15.0});
                }
                let mut steps = vec![
                    (operation, arguments),
                    ("label.layer_overrides.remove", json!({"layer_id": a})),
                ];
                if bulk_first {
                    steps.reverse();
                }
                // Sharing a layer with a different value is also allowed.
                steps.push(("layer.opacity.set", json!({"layer_id": a, "opacity": 0.5})));
                s.begin_change_set(spec("distinct", "Distinct label edits", steps))
                    .unwrap();
                assert_eq!(s.revision(), revision);
                s.commit_change_set("distinct").unwrap();
                assert_eq!(s.revision(), revision + 1);
                assert!(s.label_overrides(&a).unwrap().is_empty());
                let actual = s.label_overrides(&b).unwrap();
                if operation == "label.override.set" {
                    assert_eq!(actual.len(), 1);
                    assert_eq!(actual[0].1.rotation_deg, Some(15.0));
                } else {
                    assert!(actual.is_empty());
                }
                assert_eq!(s.layer(&a).unwrap().opacity, 0.5);
                assert_eq!(s.take_change_events().len(), 1);
                s.revert_change_set("distinct").unwrap();
                assert_eq!(s.label_overrides(&a).unwrap(), before_a);
                assert_eq!(s.label_overrides(&b).unwrap(), before_b);
                assert_eq!(s.layer(&a).unwrap().opacity, 1.0);
                assert_eq!(s.revision(), revision + 2);
                assert_eq!(s.take_change_events().len(), 1);
            }
        }
    }

    #[test]
    fn begin_refuses_rows_outside_the_step_vocabulary() {
        let (mut s, _dir, layer) = session_with_layer();
        let missing = "3f0c1b2a-0000-4000-8000-000000000001";
        let mut bad = spec(
            "op-bad",
            "  ",
            vec![
                ("layer.tree.move", json!({})),
                (
                    "layer.opacity.set",
                    json!({"layer_id": layer, "opacity": 2}),
                ),
                ("layer.opacity.set", json!({"layer_id": layer})),
            ],
        );
        bad.reads = vec![ReadScope::Layer {
            layer_id: missing.into(),
        }];
        let Err(ChangeSetError::Invalid(problems)) = s.begin_change_set(bad) else {
            panic!("accepted");
        };
        let found: Vec<(&str, &str)> = problems
            .iter()
            .map(|p| (p.path.as_str(), p.code.as_str()))
            .collect();
        assert_eq!(
            found,
            [
                ("/label", "range"),
                ("/steps/0/operation", "enum"),
                ("/steps/1/arguments/opacity", "range"),
                ("/steps/2/arguments/opacity", "missing_required"),
                ("/reads/0/layer_id", "missing_target"),
            ]
        );
        let missing_layer = spec(
            "op-missing",
            "Fade",
            vec![(
                "layer.opacity.set",
                json!({"layer_id": missing, "opacity": 0.5}),
            )],
        );
        let Err(ChangeSetError::Invalid(problems)) = s.begin_change_set(missing_layer) else {
            panic!("accepted");
        };
        assert_eq!(
            (problems[0].path.as_str(), problems[0].code.as_str()),
            ("/steps/0/arguments/layer_id", "missing_target")
        );
        let twice = spec(
            "op-twice",
            "Fade",
            vec![
                (
                    "layer.opacity.set",
                    json!({"layer_id": layer, "opacity": 0.5}),
                ),
                (
                    "layer.opacity.set",
                    json!({"layer_id": layer, "opacity": 0.6}),
                ),
            ],
        );
        let Err(ChangeSetError::Invalid(problems)) = s.begin_change_set(twice) else {
            panic!("accepted");
        };
        assert_eq!(problems[0].code, "duplicate_target");
        // The direct call's own checks: a blank name.
        let blank = spec(
            "op-blank",
            "Rename",
            vec![("layer.name.set", json!({"layer_id": layer, "name": "  "}))],
        );
        assert!(matches!(
            s.begin_change_set(blank),
            Err(ChangeSetError::Session(SessionError::Other(_)))
        ));
        let mut stale = spec(
            "op-stale",
            "Fade",
            vec![(
                "layer.opacity.set",
                json!({"layer_id": layer, "opacity": 0.5}),
            )],
        );
        stale.expected_revision = Some(s.revision() + 5);
        assert!(matches!(
            s.begin_change_set(stale),
            Err(ChangeSetError::Session(SessionError::StaleRevision { .. }))
        ));
        assert!(s.change_sets().is_empty(), "nothing refused is recorded");
    }

    #[test]
    fn ledger_keeps_the_latest_records_and_evicts_settled_ones_first() {
        let (mut s, _dir, layer) = session_with_layer();
        let steps = |o: f64| {
            vec![(
                "layer.opacity.set",
                json!({"layer_id": layer, "opacity": o}),
            )]
        };
        s.begin_change_set(spec("keep", "Keep", steps(0.5)))
            .unwrap();
        for i in 0..LEDGER_CAPACITY + 3 {
            let op = format!("n{i}");
            s.begin_change_set(spec(&op, "N", steps(0.25))).unwrap();
            s.cancel_change_set(&op).unwrap();
        }
        assert_eq!(s.change_sets().len(), LEDGER_CAPACITY);
        assert!(
            s.change_set("keep").is_some(),
            "a prepared one outlives settled ones"
        );
        assert!(s.change_set("n0").is_none());
    }

    fn ledger_entry(operation_id: String, state: ChangeSetState) -> Entry {
        Entry {
            record: ChangeSetRecord {
                operation_id,
                label: "Prepared ledger entry".into(),
                rollback_scope: ChangeSetRollbackScope::DocumentOnly,
                recovery_directory: None,
                document_id: "document".into(),
                prepared_revision: 0,
                state,
                committed_revision: None,
                reverted_revision: None,
                reads: Vec::new(),
                steps: Vec::new(),
                conflicts: Vec::new(),
                diagnostic: None,
                observed_revision: 0,
            },
            canonical: "{}".into(),
            generation: 0,
            targets: Vec::new(),
            columns: Vec::new(),
            snapshots: Vec::new(),
        }
    }

    #[test]
    fn ledger_publication_moves_prepared_keys_without_growing_containers() {
        let mut ledger = ChangeSetLedger::default();
        // Cross several retry-map capacity boundaries, using the largest UTF-8
        // keys the public begin validator permits. A prepared record must still
        // outlive all the settled victims.
        for index in 0..LEDGER_CAPACITY * 5 {
            let operation_id = format!("{index:04}{}", "🗺".repeat(124));
            assert_eq!(operation_id.chars().count(), MAX_OPERATION_ID_CHARS);
            let state = if index == 0 {
                ChangeSetState::Prepared
            } else {
                ChangeSetState::Cancelled
            };
            let prepared = ledger.prepare_insert(ledger_entry(operation_id, state));
            let entries = (ledger.entries.as_ptr(), ledger.entries.capacity());
            let evicted_capacity = ledger.evicted.capacity();
            let eviction_key = prepared.eviction.as_ref().map(|(_, key, _)| key.as_ptr());
            let displaced = ledger.insert_prepared(prepared);
            assert_eq!(
                entries,
                (ledger.entries.as_ptr(), ledger.entries.capacity())
            );
            assert_eq!(evicted_capacity, ledger.evicted.capacity());
            if let Some(displaced) = displaced {
                let (key, state) = ledger
                    .evicted
                    .get_key_value(&displaced.record.operation_id)
                    .unwrap();
                assert_eq!(Some(key.as_ptr()), eviction_key, "move the prepared key");
                assert_eq!(*state, ChangeSetState::Cancelled);
            }
        }
        assert_eq!(ledger.entries.len(), LEDGER_CAPACITY);
        assert_eq!(ledger.evicted.len(), LEDGER_CAPACITY * 4);
        assert_eq!(ledger.entries[0].record.state, ChangeSetState::Prepared);
    }

    #[test]
    fn retained_operation_id_limit_includes_surrounding_whitespace() {
        let mut session = Session::new("Bounded retry keys");
        let operation_id = format!("{}id{}", " ".repeat(64), " ".repeat(64));
        let Err(ChangeSetError::Invalid(problems)) = session.begin_change_set(spec(
            &operation_id,
            "Zoom",
            vec![(
                "view.extent.set",
                json!({"extent": {"min_x": 0.0, "min_y": 0.0, "max_x": 2.0, "max_y": 2.0}}),
            )],
        )) else {
            panic!("the exact retained key exceeds the declared length limit");
        };
        assert!(
            problems
                .iter()
                .any(|problem| { problem.path == "/operation_id" && problem.code == "range" })
        );
        assert!(session.change_sets().is_empty());
    }

    #[test]
    fn stop_after_ledger_insert_preparation_keeps_records_and_retry_keys() {
        let mut session = Session::new("Prepared ledger race");
        for index in 0..LEDGER_CAPACITY {
            let prepared = session.changesets.prepare_insert(ledger_entry(
                format!("old-{index}"),
                ChangeSetState::Cancelled,
            ));
            assert!(session.changesets.insert_prepared(prepared).is_none());
        }
        let before = session.change_sets();
        let revision = session.revision();
        let control = session
            .begin_agent_run(&session.document_id().to_string())
            .unwrap();
        session.active_agent_control = Some(control.clone());
        let gate = std::sync::Arc::new(std::sync::Barrier::new(2));
        let (prepared, ready) = std::sync::mpsc::channel();
        let worker_gate = gate.clone();
        let worker = std::thread::spawn(move || {
            let entry = session.changesets.prepare_insert(ledger_entry(
                "stopped-new-entry".into(),
                ChangeSetState::Prepared,
            ));
            prepared.send(()).unwrap();
            worker_gate.wait();
            let result =
                session.publish_agent_state(|session| session.changesets.insert_prepared(entry));
            (session, result)
        });
        ready
            .recv_timeout(std::time::Duration::from_secs(30))
            .unwrap();
        assert!(control.stop(), "Stop does not wait for Session preparation");
        gate.wait();
        let (mut session, result) = worker.join().unwrap();
        assert!(matches!(
            result,
            Err(SessionError::Command(CommandError::Cancelled))
        ));
        assert_eq!(session.change_sets(), before);
        assert!(session.changesets.evicted.is_empty());
        assert_eq!(session.revision(), revision);
        assert!(session.take_change_events().is_empty());
    }

    #[test]
    fn every_step_row_is_reversible_undoable_and_has_a_preparer() {
        assert_eq!(STEP_ROWS.len(), STEP_PREPARERS.len());
        let begin = find("agent.changeset.begin").unwrap();
        for id in STEP_ROWS {
            let row = find(id).unwrap_or_else(|| panic!("{id} is no row"));
            assert_eq!(row.effect, Effect::ReversibleEdit, "{id}");
            assert!(row.undoable, "{id}");
            // A step commits under agent.changeset.commit's policy: a row
            // needing approval or consent of its own is never a step.
            assert!(
                matches!(crate::policy::rule_for(row), crate::policy::Rule::Allow),
                "{id} needs approval"
            );
            assert!(
                !row.prerequisites
                    .contains(&crate::capabilities::Prerequisite::UserConsent),
                "{id} needs consent"
            );
            assert!(!crate::policy::PROTECTION_ROWS.contains(id), "{id}");
            assert!(step_policy_allows(row), "{id}");
            assert!(preparer(id).is_some(), "{id} has no preparer");
            assert!(begin.summary.contains(id), "begin's summary omits {id}");
        }
        for (id, _) in STEP_PREPARERS {
            assert!(STEP_ROWS.contains(id), "{id}");
        }
        // A revert-only preparer is an undoable row begin refuses.
        for (id, _) in REVERT_PREPARERS {
            let row = find(id).unwrap_or_else(|| panic!("{id} is no row"));
            assert!(row.undoable, "{id}");
            assert!(!STEP_ROWS.contains(id), "{id}");
            assert!(!step_policy_allows(row), "{id} would be a step");
        }
    }

    #[test]
    fn changeset_rows_read_every_argument() {
        let (mut s, _dir, layer) = session_with_layer();
        let steps = json!([{"operation": "layer.opacity.set",
                            "arguments": {"layer_id": layer, "opacity": 0.5}}]);
        assert_reads_every_argument(
            &mut s,
            "agent.changeset.begin",
            json!({"operation_id": "conf", "label": "Fade", "expected_revision": 1,
                   "reads": [{"kind": "document"}], "steps": steps}),
        );
        for id in [
            "agent.changeset.get",
            "agent.changeset.commit",
            "agent.changeset.revert",
            "agent.changeset.cancel",
        ] {
            assert_reads_every_argument(&mut s, id, json!({"operation_id": "conf"}));
        }
        assert_reads_every_argument(&mut s, "agent.changeset.list", json!({"state": "reverted"}));
    }

    #[test]
    fn changeset_get_matches_session() {
        let (mut s, _dir, layer) = session_with_layer();
        let steps = vec![(
            "layer.opacity.set",
            json!({"layer_id": layer, "opacity": 0.5}),
        )];
        s.begin_change_set(spec("op-get", "Fade", steps)).unwrap();
        let direct = registry::result_json(s.change_set("op-get").unwrap()).unwrap();
        assert_inspect_matches(
            &mut s,
            "agent.changeset.get",
            json!({"operation_id": "op-get"}),
            direct,
        );
        let all = registry::result_json(&s.change_sets()).unwrap();
        assert_inspect_matches(&mut s, "agent.changeset.list", json!({}), all);
        assert_inspect_matches(
            &mut s,
            "agent.changeset.list",
            json!({"state": "committed"}),
            json!([]),
        );
        let unknown = s.invoke(InvokeRequest::new(
            "agent.changeset.get",
            json!({"operation_id": "nope"}),
        ));
        assert_eq!(unknown.name(), "validation_error");
    }

    #[test]
    fn changeset_commit_through_invoke_is_one_undo_step() {
        let (mut s, _dir, layer) = session_with_layer();
        let steps = json!([
            {"operation": "layer.opacity.set", "arguments": {"layer_id": layer, "opacity": 0.5}},
            {"operation": "layer.blend.set", "arguments": {"layer_id": layer, "blend": "screen"}},
        ]);
        let start = s.revision();
        let begun = s.invoke(InvokeRequest::new(
            "agent.changeset.begin",
            json!({"operation_id": "inv", "label": "Fade and screen", "steps": steps}),
        ));
        let Outcome::Success {
            revision, result, ..
        } = &begun
        else {
            panic!("{}", begun.to_json());
        };
        assert_eq!((*revision, &result["state"]), (start, &json!("prepared")));
        assert!(s.take_change_events().is_empty());
        let commit = InvokeRequest::new("agent.changeset.commit", json!({"operation_id": "inv"}));
        let Outcome::Success {
            revision, result, ..
        } = s.invoke(commit.clone())
        else {
            panic!("not committed");
        };
        assert_eq!(revision, start + 1);
        assert_eq!(result["state"], "committed");
        assert_eq!(s.undo_label(), Some("Fade and screen"));
        assert_eq!(s.take_change_events().len(), 1);
        // A retry reports the commit and applies nothing.
        assert!(matches!(
            s.invoke(commit),
            Outcome::Success { revision: r, .. } if r == start + 1
        ));
        // A conflicting revert is stale_revision, with the record readable.
        s.set_layer_opacity(&layer, 0.9).unwrap();
        let reverted = s.invoke(InvokeRequest::new(
            "agent.changeset.revert",
            json!({"operation_id": "inv"}),
        ));
        assert_eq!(
            reverted,
            Outcome::StaleRevision {
                expected: start + 1,
                actual: start + 2
            }
        );
        let got = s.invoke(InvokeRequest::new(
            "agent.changeset.get",
            json!({"operation_id": "inv"}),
        ));
        let Outcome::Success { result, .. } = got else {
            panic!("not read");
        };
        assert_eq!(result["conflicts"][0]["kind"], "value_changed");
        // Unknown ids are missing targets.
        let unknown = s.invoke(InvokeRequest::new(
            "agent.changeset.cancel",
            json!({"operation_id": "nope"}),
        ));
        assert_eq!(
            unknown,
            Outcome::problem(
                "/operation_id",
                "missing_target",
                "no change-set has the operation id \"nope\"; agent.changeset.list lists them"
            )
        );
        // The policy runs begin and cancel as asked (session memory).
        let cancel = find("agent.changeset.cancel").unwrap();
        assert_eq!(crate::policy::rule_for(cancel), crate::policy::Rule::Allow);
        let begin = find("agent.changeset.begin").unwrap();
        assert_eq!(crate::policy::rule_for(begin), crate::policy::Rule::Allow);
    }

    /// A terrain step (#328) writes the layer's `/terrain` value: an
    /// unrelated manual edit of the same layer is kept, the commit is one
    /// undo step that ends terrain previews, a manual edit of the pipeline
    /// is `value_changed`, and a revert restores `/terrain` exactly.
    #[test]
    fn terrain_steps_commit_revert_and_preserve_newer_manual_edits() {
        use crate::terrain::{TerrainSettings, test_support::terrain_session};
        let (_dir, mut s, layer) = terrain_session();
        let terrain = |s: &Session| {
            current_value(
                s,
                StepTarget::Layer(s.existing_layer(&layer).unwrap()),
                "/terrain",
            )
            .unwrap()
        };
        let before = terrain(&s);
        let node = s.terrain_document(&layer).unwrap().pipeline.nodes[0]
            .id
            .0
            .to_string();
        let steps = vec![(
            "terrain.node.set_parameter",
            json!({"layer_id": layer, "node_id": node, "key": "azimuth_deg",
                   "value": {"kind": "number", "value": 300.0}}),
        )];
        let record = s
            .begin_change_set(spec("op-light", "Light from the west", steps))
            .unwrap();
        assert_eq!(record.steps[0].path, "/terrain");
        assert_eq!(record.steps[0].before, before);
        // The user fades the same layer meanwhile: kept.
        s.set_layer_opacity(&layer, 0.5).unwrap();
        let token = s.begin_terrain_edit(&layer).unwrap();
        let revision = s.revision();
        let ChangeSetOutcome::Committed(record) = s.commit_change_set("op-light").unwrap() else {
            panic!("not committed");
        };
        assert_eq!(s.revision(), revision + 1, "one commit");
        assert_eq!(opacity(&s, &layer), 0.5, "the manual edit is kept");
        let after = terrain(&s);
        assert_eq!(
            after["pipeline"]["nodes"][0]["operation"]["azimuth_deg"],
            json!(300.0)
        );
        assert_eq!(record.steps[0].after.as_ref(), Some(&after));
        assert!(
            s.terrain_preview(token).is_err(),
            "the commit ended the terrain preview"
        );
        // A second change-set whose value the user changes first: conflict.
        let steps = vec![(
            "terrain.scale.set",
            json!({"layer_id": layer, "map_scale_denominator": 100000.0}),
        )];
        s.begin_change_set(spec("op-scale", "Generalize", steps))
            .unwrap();
        s.set_terrain_settings(
            &layer,
            TerrainSettings {
                map_scale_denominator: 50_000.,
            },
        )
        .unwrap();
        let revision = s.revision();
        let ChangeSetOutcome::Conflict(conflict) = s.commit_change_set("op-scale").unwrap() else {
            panic!("not a conflict");
        };
        assert_eq!(conflict.conflicts[0].kind, ConflictKind::ValueChanged);
        assert_eq!(conflict.conflicts[0].path.as_deref(), Some("/terrain"));
        assert_eq!(s.revision(), revision, "nothing applied");
        // Undo the manual scale edit, then revert the first change-set.
        s.undo().unwrap();
        assert_eq!(terrain(&s), after);
        let ChangeSetOutcome::Committed(reverted) = s.revert_change_set("op-light").unwrap() else {
            panic!("not reverted");
        };
        assert_eq!(reverted.state, ChangeSetState::Reverted);
        assert_eq!(terrain(&s), before, "the revert restores /terrain");
        assert_eq!(opacity(&s, &layer), 0.5);
        // Every terrain step row prepares and inverts through
        // terrain.pipeline.set.
        for row in STEP_ROWS.iter().filter(|r| r.starts_with("terrain.")) {
            assert!(preparer(row).is_some(), "{row}");
            let inverses = inverse(&StepRecord {
                operation: (*row).into(),
                arguments: json!({"layer_id": layer}),
                ..record.steps[0].clone()
            })
            .unwrap();
            assert_eq!(inverses.len(), 1);
            let (operation, args) = &inverses[0];
            assert_eq!(*operation, "terrain.pipeline.set", "{row}");
            assert_eq!(args["pipeline"], before["pipeline"]);
            assert_eq!(
                args["map_scale_denominator"], before["map_scale_denominator"],
                "{row}"
            );
        }
    }

    /// A terrain step never meets a null scale: the only documents without
    /// one are unresolved legacy imports, which no terrain step may change
    /// (`validate_storage`), so `begin` refuses the step and records
    /// nothing. The inverse still carries a null scale verbatim, and
    /// `revert_change_set` restores it exactly (`prepare_terrain_restore`).
    #[test]
    fn terrain_steps_refuse_an_unresolved_legacy_document_and_invert_a_null_scale() {
        let document = carto_core::terrain::TerrainDocument::from_legacy(
            carto_core::RasterSource::File {
                path: "missing-relative-dem.tif".into(),
                managed: None,
            },
            carto_core::terrain::LegacyTerrainPipeline::classic(),
        );
        assert_eq!(document.map_scale_denominator, None);
        let mut project = carto_core::Project::new("Legacy");
        project.layers.push(carto_core::Layer::new(
            "Relief",
            carto_core::LayerKind::Terrain { document },
        ));
        let mut s = Session::new("legacy");
        s.load_project_json(&serde_json::to_string(&project).unwrap())
            .unwrap();
        let layer = s.list_layers()[0].id.clone();
        let before = current_value(
            &s,
            StepTarget::Layer(s.existing_layer(&layer).unwrap()),
            "/terrain",
        )
        .unwrap();
        assert_eq!(before["map_scale_denominator"], Value::Null);
        let revision = s.revision();
        for (row, args) in [
            (
                "terrain.scale.set",
                json!({"layer_id": layer, "map_scale_denominator": 50000.0}),
            ),
            (
                "terrain.pipeline.set",
                json!({"layer_id": layer, "pipeline": before["pipeline"],
                       "map_scale_denominator": 50000.0}),
            ),
            (
                "terrain.builtin_preset.apply",
                json!({"layer_id": layer, "name": "swiss-generalization-v1-100000"}),
            ),
        ] {
            let refused = s.begin_change_set(spec("op-legacy", "Scale", vec![(row, args)]));
            assert!(
                matches!(refused, Err(ChangeSetError::Session(SessionError::Other(ref m))) if m.contains("unresolved legacy")),
                "{row}: {refused:?}"
            );
            assert!(s.change_set("op-legacy").is_none(), "{row}");
        }
        assert_eq!(s.revision(), revision);
        let inverses = inverse(&StepRecord {
            operation: "terrain.scale.set".into(),
            arguments: json!({"layer_id": layer}),
            layer_id: Some(layer.clone()),
            layer_revision: None,
            path: "/terrain".into(),
            before: before.clone(),
            after: None,
            column_snapshot: None,
            noop: false,
        })
        .unwrap();
        assert_eq!(inverses.len(), 1);
        let (operation, args) = &inverses[0];
        assert_eq!(*operation, "terrain.pipeline.set");
        assert_eq!(args["map_scale_denominator"], Value::Null);
        assert_eq!(args["pipeline"], before["pipeline"]);
    }

    /// Read-only terrain refuses a terrain step as `TerrainReadOnly`, so
    /// `agent.changeset.begin` reports `denied prerequisite.terrain_writable`
    /// (not a lock), and nothing is recorded.
    #[test]
    fn terrain_steps_on_read_only_terrain_are_denied_terrain_writable() {
        use crate::terrain::test_support::terrain_session;
        let (_dir, mut s, layer) = terrain_session();
        s.set_terrain_edit_permission(false);
        let steps = vec![(
            "terrain.scale.set",
            json!({"layer_id": layer, "map_scale_denominator": 50000.0}),
        )];
        assert!(matches!(
            s.begin_change_set(spec("op-ro", "Scale", steps)),
            Err(ChangeSetError::Session(SessionError::TerrainReadOnly))
        ));
        let outcome = s.invoke(InvokeRequest::new(
            "agent.changeset.begin",
            json!({"operation_id": "op-ro", "label": "Scale", "steps": [
                {"operation": "terrain.scale.set",
                 "arguments": {"layer_id": layer, "map_scale_denominator": 50000.0}}]}),
        ));
        assert_eq!(
            outcome,
            Outcome::Denied {
                diagnostic: None,
                reason_code: "prerequisite.terrain_writable".into(),
                scope: "agent.changeset.begin".into(),
            }
        );
        assert!(s.change_set("op-ro").is_none());
    }

    /// Terrain, style, bulk-label and data inverses share one compensation:
    /// retain every adapter family's restoration path after integration.
    #[test]
    fn mixed_terrain_style_and_bulk_label_steps_revert_together() {
        let (_terrain_dir, mut s, terrain_id) = crate::terrain::test_support::terrain_session();
        let vector_dir = tempfile::tempdir().unwrap();
        let source = vector_dir.path().join("two-points.geojson");
        std::fs::write(&source, r#"{"type":"FeatureCollection","features":[
            {"type":"Feature","properties":{"name":"a"},"geometry":{"type":"Point","coordinates":[0,0]}},
            {"type":"Feature","properties":{"name":"b"},"geometry":{"type":"Point","coordinates":[1,0]}}
        ]}"#).unwrap();
        let vector_id = s.import_vector(&source, None).unwrap().id;
        for feature_id in [0, 1] {
            s.set_label_override(
                &vector_id,
                feature_id,
                LabelOverride {
                    position: Some([feature_id as f64, 0.5]),
                    ..LabelOverride::default()
                },
            )
            .unwrap();
        }
        let terrain_before = current_value(
            &s,
            StepTarget::Layer(s.existing_layer(&terrain_id).unwrap()),
            "/terrain",
        )
        .unwrap();
        let style_before = s.style_json(&vector_id).unwrap();
        let labels_before = s.label_overrides(&vector_id).unwrap();
        let data_before = serde_json::to_value(
            s.query_table(&vector_id, &crate::TableQuery::default())
                .unwrap(),
        )
        .unwrap();
        let csv = vector_dir.path().join("scores.csv");
        std::fs::write(&csv, "code,score,rank\na,7,1\nb,8,2\n").unwrap();
        let scale = terrain_before["map_scale_denominator"].as_f64().unwrap() * 2.0;
        s.begin_change_set(spec(
            "mixed-inverses",
            "Restyle and generalize",
            vec![
                (
                    "terrain.scale.set",
                    json!({"layer_id": terrain_id, "map_scale_denominator": scale}),
                ),
                (
                    "style.simple.set",
                    json!({"layer_id": vector_id, "width": 3.0}),
                ),
                (
                    "label.layer_overrides.remove",
                    json!({"layer_id": vector_id}),
                ),
                (
                    "data.column.add",
                    json!({"layer_id": vector_id, "name": "twice", "expression": "name || name"}),
                ),
                (
                    "data.join.apply",
                    json!({"layer_id": vector_id, "path": csv, "key": "name", "other_key": "code"}),
                ),
            ],
        ))
        .unwrap();
        s.commit_change_set("mixed-inverses").unwrap();
        assert!(s.label_overrides(&vector_id).unwrap().is_empty());
        assert_ne!(s.style_json(&vector_id).unwrap(), style_before);
        let revision = s.revision();
        let reverted = s.revert_change_set("mixed-inverses").unwrap();
        assert!(matches!(reverted, ChangeSetOutcome::Committed(_)));
        assert_eq!(s.revision(), revision + 1, "one compensation transaction");
        assert_eq!(s.style_json(&vector_id).unwrap(), style_before);
        assert_eq!(s.label_overrides(&vector_id).unwrap(), labels_before);
        assert_eq!(
            serde_json::to_value(
                s.query_table(&vector_id, &crate::TableQuery::default())
                    .unwrap()
            )
            .unwrap(),
            data_before
        );
        assert_eq!(
            current_value(
                &s,
                StepTarget::Layer(s.existing_layer(&terrain_id).unwrap()),
                "/terrain"
            )
            .unwrap(),
            terrain_before
        );
    }
}

/// The data steps (#505): `data.column.add` and `data.join.apply`, reverted
/// through the revert-only `data.column.remove`.
#[cfg(test)]
mod data_step_tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::capabilities::conformance::session_with_layer;
    use carto_core::command::ChangeFacet;

    fn spec(operation_id: &str, steps: Vec<(&str, Value)>) -> ChangeSetSpec {
        ChangeSetSpec {
            operation_id: operation_id.into(),
            label: "Add data".into(),
            expected_revision: None,
            reads: Vec::new(),
            steps: steps
                .into_iter()
                .map(|(operation, arguments)| ChangeStep {
                    operation: operation.into(),
                    arguments,
                })
                .collect(),
        }
    }

    /// The layer's columns, sorted (`alter_table` may rebuild the table).
    fn columns(s: &Session, layer: &str) -> Vec<String> {
        let mut names: Vec<String> = s
            .describe_layer(layer)
            .unwrap()
            .columns
            .into_iter()
            .map(|c| c.name)
            .collect();
        names.sort();
        names
    }

    fn snapshots(s: &Session) -> usize {
        s.database()
            .unwrap()
            .list_tables()
            .unwrap()
            .iter()
            .filter(|t| t.name.starts_with(carto_data::join::JOIN_SNAPSHOT_PREFIX))
            .count()
    }

    /// The square of `session_with_layer` with a computed column and a
    /// joined one, as one change-set.
    fn add_and_join(layer: &str, csv: &std::path::Path) -> ChangeSetSpec {
        spec(
            "op-data",
            vec![
                (
                    "data.column.add",
                    json!({"layer_id": layer, "name": "twice", "data_type": "VARCHAR",
                           "expression": "name || name"}),
                ),
                (
                    "data.join.apply",
                    json!({"layer_id": layer, "path": csv, "key": "name", "other_key": "code"}),
                ),
            ],
        )
    }

    #[test]
    fn column_add_and_join_steps_commit_revert_and_undo() {
        let (mut s, dir, layer) = session_with_layer();
        let csv = dir.path().join("extra.csv");
        std::fs::write(&csv, "code,score\na,7\n").unwrap();
        let start = s.revision();
        let record = s.begin_change_set(add_and_join(&layer, &csv)).unwrap();
        assert_eq!(s.revision(), start, "begin applies nothing");
        assert!(s.take_change_events().is_empty());
        assert_eq!(snapshots(&s), 0, "begin imports nothing");
        assert_eq!(record.steps[0].path, "/columns/twice");
        assert_eq!(record.steps[0].before, Value::Null);
        assert_eq!(record.steps[1].path, "/columns");
        assert_eq!(record.steps[1].before, json!([]), "the joined columns only");

        let ChangeSetOutcome::Committed(record) = s.commit_change_set("op-data").unwrap() else {
            panic!("not committed");
        };
        assert_eq!(s.revision(), start + 1, "two steps, one commit");
        assert_eq!(s.undo_label(), Some("Add data"));
        assert_eq!(columns(&s, &layer), ["geom", "name", "score", "twice"]);
        let events = s.take_change_events();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].operation_id.as_deref(), Some("op-data"));
        assert!(events[0].layers[0].facets.contains(&ChangeFacet::Data));
        assert_eq!(record.steps[0].after.as_ref().unwrap()["name"], "twice");
        let joined = record.steps[1].after.as_ref().unwrap();
        assert_eq!(joined.as_array().unwrap().len(), 1);
        assert_eq!(joined[0]["name"], "score");
        assert!(joined[0]["digest"].is_string());
        assert_eq!(snapshots(&s), 1);
        // One undo step, and redo puts both columns back.
        s.undo().unwrap();
        assert_eq!(columns(&s, &layer), ["geom", "name"]);
        s.redo().unwrap();
        assert_eq!(columns(&s, &layer), ["geom", "name", "score", "twice"]);

        let ChangeSetOutcome::Committed(record) = s.revert_change_set("op-data").unwrap() else {
            panic!("not reverted");
        };
        assert_eq!(record.state, ChangeSetState::Reverted);
        assert_eq!(columns(&s, &layer), ["geom", "name"], "each column once");
        assert_eq!(s.undo_label(), Some("Revert Add data"));
        // Undoing the revert brings the columns back with their values.
        s.undo().unwrap();
        assert_eq!(columns(&s, &layer), ["geom", "name", "score", "twice"]);
        let rows = s
            .database()
            .unwrap()
            .query_json("SELECT twice, score FROM square")
            .unwrap();
        assert_eq!(rows, [r#"{"twice":"aa","score":7}"#]);
    }

    /// A value the user changed in an added column since the commit is
    /// `value_changed`, and nothing is reverted.
    #[test]
    fn an_edited_added_column_is_a_revert_conflict() {
        let (mut s, _dir, layer) = session_with_layer();
        let add = spec(
            "op-add",
            vec![(
                "data.column.add",
                json!({"layer_id": layer, "name": "twice", "expression": "name || name"}),
            )],
        );
        s.begin_change_set(add).unwrap();
        s.commit_change_set("op-add").unwrap();
        s.set_column(&layer, "twice", "'edited'").unwrap();
        let ChangeSetOutcome::Conflict(record) = s.revert_change_set("op-add").unwrap() else {
            panic!("no conflict");
        };
        assert_eq!(record.conflicts[0].kind, ConflictKind::ValueChanged);
        assert_eq!(record.conflicts[0].path.as_deref(), Some("/columns/twice"));
        assert!(columns(&s, &layer).contains(&"twice".to_string()));
        // The user undoes the edit: the column is the change-set's again.
        s.undo().unwrap();
        let ChangeSetOutcome::Committed(_) = s.revert_change_set("op-add").unwrap() else {
            panic!("not reverted");
        };
        assert!(!columns(&s, &layer).contains(&"twice".to_string()));
    }

    /// A join's step value is its own columns: the user's later edit of
    /// another column of the layer is no conflict, and only the joined
    /// columns are taken back; an edit of a joined value is one.
    #[test]
    fn a_join_revert_ignores_edits_of_other_columns() {
        let (mut s, dir, layer) = session_with_layer();
        let csv = dir.path().join("extra.csv");
        std::fs::write(&csv, "code,score,rank\na,7,1\n").unwrap();
        let join = spec(
            "op-join",
            vec![(
                "data.join.apply",
                json!({"layer_id": layer, "path": csv, "key": "name", "other_key": "code",
                       "prefix": "x_"}),
            )],
        );
        let record = s.begin_change_set(join).unwrap();
        assert_eq!(record.steps[0].path, "/columns");
        assert_eq!(
            record.preconditions()[1],
            Precondition::Value {
                step: 0,
                layer_id: Some(layer.clone()),
                path: "/columns".into(),
                expected: json!([]),
            }
        );
        // An unrelated column created before commit does not expand the
        // join's value or its compensating removal.
        s.add_column(&layer, "before_commit", None, "1").unwrap();
        s.commit_change_set("op-join").unwrap();
        s.add_column(&layer, "mine", None, "1").unwrap();
        s.set_column(&layer, "name", "'b'").unwrap();
        s.set_column(&layer, "x_rank", "2").unwrap();
        // A joined value edited: a conflict, and nothing is reverted.
        let ChangeSetOutcome::Conflict(record) = s.revert_change_set("op-join").unwrap() else {
            panic!("no conflict");
        };
        assert_eq!(record.conflicts[0].kind, ConflictKind::ValueChanged);
        assert_eq!(record.conflicts[0].path.as_deref(), Some("/columns"));
        // With that edit undone, the other columns' edits do not block it.
        s.undo().unwrap();
        let ChangeSetOutcome::Committed(_) = s.revert_change_set("op-join").unwrap() else {
            panic!("not reverted");
        };
        assert_eq!(
            columns(&s, &layer),
            ["before_commit", "geom", "mine", "name"]
        );
        // Undoing the compensation makes the same scoped value live;
        // another revert still removes exactly the joined columns.
        s.undo().unwrap();
        assert!(matches!(
            s.revert_change_set("op-join").unwrap(),
            ChangeSetOutcome::Committed(_)
        ));
        assert_eq!(
            columns(&s, &layer),
            ["before_commit", "geom", "mine", "name"]
        );
    }

    #[test]
    fn two_join_steps_on_one_layer_are_duplicate_columns_targets() {
        let (mut s, dir, layer) = session_with_layer();
        let csv = dir.path().join("extra.csv");
        std::fs::write(&csv, "code,score,rank\na,7,1\n").unwrap();
        let arguments = |column| {
            json!({
                "layer_id": layer, "path": csv, "key": "name", "other_key": "code",
                "columns": [column],
            })
        };
        let Err(ChangeSetError::Invalid(problems)) = s.begin_change_set(spec(
            "op-two-joins",
            vec![
                ("data.join.apply", arguments("score")),
                ("data.join.apply", arguments("rank")),
            ],
        )) else {
            panic!("two steps wrote the same /columns value");
        };
        assert_eq!(problems[0].path, "/steps/1");
        assert_eq!(problems[0].code, "duplicate_target");
        assert_eq!(columns(&s, &layer), ["geom", "name"]);
        assert_eq!(snapshots(&s), 0);
    }

    /// `data.column.remove` stays a staged destructive edit, never a step;
    /// a refused expression and a lock are the step's.
    #[test]
    fn data_steps_refuse_what_their_direct_calls_refuse() {
        let (mut s, _dir, layer) = session_with_layer();
        let Err(ChangeSetError::Invalid(problems)) = s.begin_change_set(spec(
            "op-no",
            vec![(
                "data.column.remove",
                json!({"layer_id": layer, "name": "name"}),
            )],
        )) else {
            panic!("data.column.remove was accepted as a step");
        };
        assert_eq!(problems[0].path, "/steps/0/operation");
        assert_eq!(problems[0].code, "enum");
        let Err(ChangeSetError::Invalid(problems)) = s.begin_change_set(spec(
            "op-sql",
            vec![(
                "data.column.add",
                json!({"layer_id": layer, "name": "x", "expression": "1); DROP TABLE square; SELECT (1"}),
            )],
        )) else {
            panic!("a smuggled statement was accepted");
        };
        assert_eq!(problems[0].path, "/steps/0/arguments/expression");
        assert_eq!(problems[0].code, "format");
        assert!(problems[0].message.contains("Multiple statements provided"));
        assert!(s.set_layer_locked(&layer, true).unwrap());
        let locked = s.begin_change_set(spec(
            "op-locked",
            vec![(
                "data.column.add",
                json!({"layer_id": layer, "name": "x", "expression": "1"}),
            )],
        ));
        assert!(
            matches!(
                locked,
                Err(ChangeSetError::Session(SessionError::Locked(_)))
            ),
            "{locked:?}"
        );
        // Locked with a bad expression: the lock is reported, as invoke does.
        let locked = s.begin_change_set(spec(
            "op-locked-sql",
            vec![(
                "data.column.add",
                json!({"layer_id": layer, "name": "x", "expression": "1; SELECT 2"}),
            )],
        ));
        assert!(
            matches!(
                locked,
                Err(ChangeSetError::Session(SessionError::Locked(_)))
            ),
            "{locked:?}"
        );
        assert_eq!(columns(&s, &layer), ["geom", "name"]);
    }

    /// A join step pins the file columns it takes at `begin`: a column the
    /// file gains while the change-set waits for approval is not joined,
    /// so the revert takes back everything the commit added.
    #[test]
    fn a_join_step_commits_the_columns_it_was_begun_with() {
        let (mut s, dir, layer) = session_with_layer();
        let csv = dir.path().join("stats.csv");
        std::fs::write(&csv, "code,score\na,7\n").unwrap();
        let join = spec(
            "op-pinned",
            vec![(
                "data.join.apply",
                json!({"layer_id": layer, "path": csv, "key": "name", "other_key": "code"}),
            )],
        );
        let record = s.begin_change_set(join).unwrap();
        assert_eq!(record.steps[0].path, "/columns");
        assert_eq!(record.steps[0].arguments["columns"], json!(["score"]));
        // The file gains a column before the user approves.
        std::fs::write(&csv, "code,score,rank\na,7,1\n").unwrap();
        let ChangeSetOutcome::Committed(record) = s.commit_change_set("op-pinned").unwrap() else {
            panic!("not committed");
        };
        assert_eq!(columns(&s, &layer), ["geom", "name", "score"]);
        assert_eq!(record.steps[0].after.as_ref().unwrap()[0]["name"], "score");
        let ChangeSetOutcome::Committed(_) = s.revert_change_set("op-pinned").unwrap() else {
            panic!("not reverted");
        };
        assert_eq!(columns(&s, &layer), ["geom", "name"], "nothing left behind");

        // A pinned column the file lost by then fails the commit and
        // applies nothing.
        std::fs::write(&csv, "code,score\na,7\n").unwrap();
        let join = spec(
            "op-lost",
            vec![(
                "data.join.apply",
                json!({"layer_id": layer, "path": csv, "key": "name", "other_key": "code",
                       "prefix": "x_"}),
            )],
        );
        s.begin_change_set(join).unwrap();
        std::fs::write(&csv, "code,rank\na,1\n").unwrap();
        let revision = s.revision();
        assert!(s.commit_change_set("op-lost").is_err());
        assert_eq!(s.revision(), revision);
        assert_eq!(columns(&s, &layer), ["geom", "name"]);
    }

    /// A step whose column would get another name at commit than the one
    /// its record names (and its revert would remove) is a conflict: here
    /// the value check finds the user's column at the step's path first;
    /// the pinned-target check at commit is the backstop for any change that leaves
    /// the recorded value alone.
    #[test]
    fn a_step_whose_column_targets_moved_since_begin_is_a_conflict() {
        let (mut s, dir, layer) = session_with_layer();
        let csv = dir.path().join("stats.csv");
        std::fs::write(&csv, "code,score\na,7\n").unwrap();
        let join = spec(
            "op-moved",
            vec![(
                "data.join.apply",
                json!({"layer_id": layer, "path": csv, "key": "name", "other_key": "code"}),
            )],
        );
        s.begin_change_set(join).unwrap();
        // A user column named like the joined one: the join would now
        // name its column `stats_score`.
        s.add_column(&layer, "score", None, "1").unwrap();
        let ChangeSetOutcome::Conflict(record) = s.commit_change_set("op-moved").unwrap() else {
            panic!("committed under another name");
        };
        assert_eq!(record.conflicts[0].path.as_deref(), Some("/columns"));
        assert_eq!(columns(&s, &layer), ["geom", "name", "score"]);
    }

    #[test]
    fn a_join_step_refuses_changed_target_names_with_the_same_public_path() {
        let (mut s, dir, layer) = session_with_layer();
        let csv = dir.path().join("stats.csv");
        std::fs::write(&csv, "code,score\na,7\n").unwrap();
        s.begin_change_set(spec(
            "op-target-names",
            vec![(
                "data.join.apply",
                json!({"layer_id": layer, "path": csv, "key": "name", "other_key": "code"}),
            )],
        ))
        .unwrap();
        // File columns resolve case-insensitively, but the resulting
        // column's spelling is part of the approved destination names.
        // Neither the public /columns path nor its empty before value
        // changes, so this exercises the separate pinned-target check.
        std::fs::write(&csv, "code,SCORE\na,7\n").unwrap();
        let revision = s.revision();
        let ChangeSetOutcome::Conflict(record) = s.commit_change_set("op-target-names").unwrap()
        else {
            panic!("committed with changed destination names");
        };
        assert_eq!(record.conflicts[0].path.as_deref(), Some("/columns"));
        assert_eq!(
            record.conflicts[0].expected.as_ref().unwrap()["columns"],
            json!(["score"])
        );
        assert_eq!(
            record.conflicts[0].actual.as_ref().unwrap()["columns"],
            json!(["SCORE"])
        );
        assert_eq!(s.revision(), revision);
        assert_eq!(columns(&s, &layer), ["geom", "name"]);
        assert_eq!(snapshots(&s), 0);
    }

    /// A join step's file keys are checked at `begin`, as `join_table`
    /// checks them: duplicates (also after conversion) are refused before
    /// the user is asked, and the file is not imported.
    #[test]
    fn a_join_step_with_duplicate_file_keys_is_refused_at_begin() {
        let (mut s, dir, layer) = session_with_layer();
        for (file, body) in [
            ("dup.csv", "code,score\na,7\na,8\n"),
            // "01" and "1" collide once converted to the layer key's type.
            ("conv.csv", "code,score\n01,7\n1,8\n"),
        ] {
            let csv = dir.path().join(file);
            std::fs::write(&csv, body).unwrap();
            let key = if file == "dup.csv" { "name" } else { "n" };
            if key == "n" && !columns(&s, &layer).contains(&"n".to_string()) {
                s.add_column(&layer, "n", Some("BIGINT"), "1").unwrap();
            }
            let direct = s.join_table(&layer, &csv, key, "code", None, None);
            let direct = direct.expect_err("the direct call joined").to_string();
            assert!(direct.contains("duplicate values"), "{direct}");
            let begun = s.begin_change_set(spec(
                &format!("op-{file}"),
                vec![(
                    "data.join.apply",
                    json!({"layer_id": layer, "path": csv, "key": key, "other_key": "code"}),
                )],
            ));
            let Err(ChangeSetError::Session(e)) = begun else {
                panic!("{file}: {begun:?}");
            };
            assert_eq!(e.to_string(), direct, "{file}");
            assert_eq!(snapshots(&s), 0, "{file}: nothing imported");
        }
    }

    /// A change-set rolled back after its join applied leaves no join
    /// snapshot behind, as a failed `join_table` leaves none.
    #[test]
    fn a_rolled_back_join_step_leaves_no_snapshot() {
        let (mut s, dir, layer) = session_with_layer();
        let csv = dir.path().join("extra.csv");
        std::fs::write(&csv, "code,score\na,7\n").unwrap();
        s.begin_change_set(add_and_join(&layer, &csv)).unwrap();
        // The column add (step 0) and the join (step 1, which imports its
        // snapshot) apply, then step 2 fails and the set is rolled back.
        let mut three = add_and_join(&layer, &csv);
        three.operation_id = "op-three".into();
        three.steps.push(ChangeStep {
            operation: "layer.opacity.set".into(),
            arguments: json!({"layer_id": layer, "opacity": 0.5}),
        });
        s.begin_change_set(three).unwrap();
        s.inject_change_set_failure("op-three", 2, FailWhen::Apply);
        let revision = s.revision();
        let ChangeSetOutcome::Failed(_) = s.commit_change_set("op-three").unwrap() else {
            panic!("not failed");
        };
        assert_eq!(s.revision(), revision);
        assert_eq!(columns(&s, &layer), ["geom", "name"]);
        assert_eq!(snapshots(&s), 0, "the rolled-back join left its snapshot");
        // A committed join keeps its snapshot, for redo.
        let ChangeSetOutcome::Committed(_) = s.commit_change_set("op-data").unwrap() else {
            panic!("not committed");
        };
        assert_eq!(snapshots(&s), 1);
        s.undo().unwrap();
        assert_eq!(snapshots(&s), 1, "undo keeps it");
        s.redo().unwrap();
        assert_eq!(columns(&s, &layer), ["geom", "name", "score", "twice"]);
    }
}

#[cfg(test)]
mod column_snapshot_tests {
    use super::*;
    use crate::capabilities::conformance::session_with_layer;

    fn spec(operation_id: &str, layer: &str, expression: &str) -> ChangeSetSpec {
        ChangeSetSpec {
            operation_id: operation_id.into(),
            label: "Update column".into(),
            expected_revision: None,
            reads: Vec::new(),
            steps: vec![ChangeStep {
                operation: "data.column.set".into(),
                arguments: json!({"layer_id": layer, "name": "name", "expression": expression}),
            }],
        }
    }

    fn values(s: &Session) -> Vec<String> {
        s.database()
            .unwrap()
            .query_json("SELECT rowid AS fid, name FROM square ORDER BY rowid")
            .unwrap()
    }

    fn table_exists(s: &Session, name: &str) -> bool {
        s.database()
            .unwrap()
            .list_tables()
            .unwrap()
            .iter()
            .any(|table| table.name == name)
    }

    fn snapshots(s: &Session) -> usize {
        s.database()
            .unwrap()
            .list_tables()
            .unwrap()
            .iter()
            .filter(|table| table.name.starts_with("__carto_undo_changeset_"))
            .count()
    }

    fn evict(s: &mut Session, layer: &str) {
        for i in 0..LEDGER_CAPACITY {
            let mut pending = spec(&format!("pending-{i}"), layer, "'pending'");
            pending.steps = vec![ChangeStep {
                operation: "layer.opacity.set".into(),
                arguments: json!({"layer_id": layer, "opacity": 0.5}),
            }];
            s.begin_change_set(pending).unwrap();
        }
    }

    #[test]
    fn column_set_step_restores_exact_values_through_undo_and_redo() {
        let (mut s, _dir, layer) = session_with_layer();
        let before = values(&s);
        let revision = s.revision();
        let begun = s.begin_change_set(spec("set", &layer, "NULL")).unwrap();
        assert_eq!(s.revision(), revision);
        assert!(begun.steps[0].column_snapshot.is_none());
        assert_eq!(snapshots(&s), 0, "begin writes no snapshot");
        assert_eq!(begun.steps[0].path, "/columns/name");
        let ChangeSetOutcome::Committed(record) = s.commit_change_set("set").unwrap() else {
            panic!("not committed");
        };
        assert_eq!(s.revision(), revision + 1);
        assert_eq!(s.undo_label(), Some("Update column"));
        let snapshot = record.steps[0].column_snapshot.as_deref().unwrap();
        assert!(table_exists(&s, snapshot));
        let after = values(&s);
        assert_ne!(before, after);
        assert!(after[0].contains("null"));
        s.undo().unwrap();
        assert_eq!(values(&s), before);
        assert!(
            table_exists(&s, snapshot),
            "History undo does not consume the ledger snapshot"
        );
        s.redo().unwrap();
        assert_eq!(values(&s), after);
        assert!(matches!(
            s.revert_change_set("set").unwrap(),
            ChangeSetOutcome::Committed(_)
        ));
        assert_eq!(values(&s), before);
        s.undo().unwrap();
        assert_eq!(values(&s), after);
        s.redo().unwrap();
        assert_eq!(values(&s), before);
        s.undo().unwrap();
        assert!(matches!(
            s.revert_change_set("set").unwrap(),
            ChangeSetOutcome::Committed(_)
        ));
        assert_eq!(values(&s), before);
        assert!(table_exists(&s, snapshot));
    }

    #[test]
    fn a_column_snapshot_restores_distinct_rows_and_original_null_values() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("square.geojson");
        std::fs::write(&path, r#"{"type":"FeatureCollection","features":[
            {"type":"Feature","properties":{"name":"first"},"geometry":{"type":"Point","coordinates":[0,0]}},
            {"type":"Feature","properties":{"name":null},"geometry":{"type":"Point","coordinates":[1,0]}},
            {"type":"Feature","properties":{"name":"third — café"},"geometry":{"type":"Point","coordinates":[2,0]}}
        ]}"#).unwrap();
        let mut s = Session::new("Column snapshots");
        let layer = s.import_vector(&path, None).unwrap().id;
        let before = values(&s);
        assert_eq!(
            before,
            [
                r#"{"fid":0,"name":"first"}"#,
                r#"{"fid":1,"name":null}"#,
                r#"{"fid":2,"name":"third — café"}"#,
            ]
        );
        s.begin_change_set(spec("set-rows", &layer, "'replacement'"))
            .unwrap();
        s.commit_change_set("set-rows").unwrap();
        let after = values(&s);
        assert_eq!(after.len(), 3);
        assert!(after.iter().all(|row| row.contains("replacement")));
        assert!(matches!(
            s.revert_change_set("set-rows").unwrap(),
            ChangeSetOutcome::Committed(_)
        ));
        assert_eq!(
            values(&s),
            before,
            "original null and distinct values retain their row ids"
        );
        s.undo().unwrap();
        assert_eq!(values(&s), after);
        s.redo().unwrap();
        assert_eq!(values(&s), before);
        s.undo().unwrap();
        assert!(matches!(
            s.revert_change_set("set-rows").unwrap(),
            ChangeSetOutcome::Committed(_)
        ));
        assert_eq!(values(&s), before);
    }

    #[test]
    fn column_set_revert_preserves_other_columns_and_refuses_manual_edits() {
        let (mut s, _dir, layer) = session_with_layer();
        let before = values(&s);
        s.begin_change_set(spec("set", &layer, "'agent'")).unwrap();
        s.commit_change_set("set").unwrap();
        s.add_column(&layer, "mine", None, "42").unwrap();
        s.set_column(&layer, "name", "'user'").unwrap();
        let manual = values(&s);
        let revision = s.revision();
        let ChangeSetOutcome::Conflict(record) = s.revert_change_set("set").unwrap() else {
            panic!("manual values were replaced");
        };
        assert_eq!(record.conflicts[0].kind, ConflictKind::ValueChanged);
        assert_eq!(record.conflicts[0].path.as_deref(), Some("/columns/name"));
        assert_eq!(s.revision(), revision);
        assert_eq!(values(&s), manual);
        s.undo().unwrap();
        assert!(matches!(
            s.revert_change_set("set").unwrap(),
            ChangeSetOutcome::Committed(_)
        ));
        assert_eq!(values(&s), before);
        assert_eq!(
            s.database()
                .unwrap()
                .query_json("SELECT mine FROM square")
                .unwrap(),
            [r#"{"mine":42}"#]
        );
    }

    #[test]
    fn eviction_drops_the_ledger_snapshot_without_breaking_history() {
        for compensated in [false, true] {
            let (mut s, _dir, layer) = session_with_layer();
            let before = values(&s);
            s.begin_change_set(spec("set", &layer, "'agent'")).unwrap();
            let record = s.commit_change_set("set").unwrap().record().clone();
            let snapshot = record.steps[0].column_snapshot.as_ref().unwrap();
            let after = values(&s);
            if compensated {
                s.revert_change_set("set").unwrap();
            }
            evict(&mut s, &layer);
            assert!(s.change_set("set").is_none());
            assert!(!table_exists(&s, snapshot));
            assert_eq!(snapshots(&s), 0);
            s.undo().unwrap();
            assert_eq!(&values(&s), if compensated { &after } else { &before });
            s.redo().unwrap();
            assert_eq!(&values(&s), if compensated { &before } else { &after });
        }
    }

    #[test]
    fn column_snapshot_is_dropped_on_close_and_stale_package_open() {
        let (mut s, dir, layer) = session_with_layer();
        s.begin_change_set(spec("set", &layer, "'agent'")).unwrap();
        let record = s.commit_change_set("set").unwrap().record().clone();
        let snapshot = record.steps[0].column_snapshot.as_ref().unwrap();
        let db = s.database().unwrap().try_clone().unwrap();
        let package = dir.path().join("copy.bcarto");
        s.save_package(&package).unwrap();
        drop(s);
        assert!(
            !db.list_tables()
                .unwrap()
                .iter()
                .any(|table| &table.name == snapshot)
        );
        let reopened = Session::open_package(&package).unwrap();
        assert_eq!(snapshots(&reopened), 0);
        assert!(reopened.change_sets().is_empty());
        assert_eq!(values(&reopened), [r#"{"fid":0,"name":"agent"}"#]);
    }

    #[test]
    fn save_as_keeps_the_column_snapshot_and_compensation_revertible() {
        let (mut s, dir, layer) = session_with_layer();
        let before = values(&s);
        s.begin_change_set(spec("set", &layer, "'agent'")).unwrap();
        s.commit_change_set("set").unwrap();
        s.save_package(&dir.path().join("original.bcarto")).unwrap();
        let copy = s.fork_document_identity();
        let package = dir.path().join("copy.bcarto");
        s.save_package(&package).unwrap();
        assert_eq!(s.change_set("set").unwrap().document_id, copy.to_string());
        assert!(matches!(
            s.revert_change_set("set").unwrap(),
            ChangeSetOutcome::Committed(_)
        ));
        assert_eq!(values(&s), before);
        s.save_package(&package).unwrap();
        assert_eq!(values(&Session::open_package(&package).unwrap()), before);
    }

    #[test]
    fn rolled_back_column_sets_drop_the_snapshot_and_restore_the_values() {
        let (mut s, _dir, layer) = session_with_layer();
        let before = values(&s);
        let mut set = spec("failed", &layer, "'agent'");
        set.steps.push(ChangeStep {
            operation: "layer.opacity.set".into(),
            arguments: json!({"layer_id": layer, "opacity": 0.5}),
        });
        s.begin_change_set(set).unwrap();
        s.inject_change_set_failure("failed", 1, FailWhen::Apply);
        let revision = s.revision();
        let ChangeSetOutcome::Failed(record) = s.commit_change_set("failed").unwrap() else {
            panic!("not rolled back");
        };
        assert!(record.steps[0].column_snapshot.is_none());
        assert_eq!(snapshots(&s), 0);
        assert_eq!(s.revision(), revision);
        assert_eq!(values(&s), before);
    }

    #[test]
    fn column_set_steps_share_sql_lock_and_canonical_target_checks() {
        let (mut s, _dir, layer) = session_with_layer();
        let bad_sql = spec("sql", &layer, "1; SELECT 2");
        let Err(ChangeSetError::Invalid(problems)) = s.begin_change_set(bad_sql.clone()) else {
            panic!("SQL escape allowed");
        };
        assert_eq!(problems[0].path, "/steps/0/arguments/expression");
        assert_eq!(problems[0].code, "format");
        let mut duplicate = spec("duplicate", &layer, "'agent'");
        let mut alias = duplicate.steps[0].clone();
        alias.arguments["name"] = json!(" NAME ");
        duplicate.steps.push(alias);
        let Err(ChangeSetError::Invalid(problems)) = s.begin_change_set(duplicate) else {
            panic!("same column written twice");
        };
        assert_eq!(problems[0].code, "duplicate_target");
        s.begin_change_set(spec("locked-after", &layer, "'agent'"))
            .unwrap();
        s.set_layer_locked(&layer, true).unwrap();
        assert!(matches!(
            s.begin_change_set(bad_sql),
            Err(ChangeSetError::Session(SessionError::Locked(_)))
        ));
        assert!(matches!(
            s.commit_change_set("locked-after"),
            Err(SessionError::Locked(_))
        ));
        assert_eq!(snapshots(&s), 0);
    }
}
