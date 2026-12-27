//! The policy service (#322, ADR 0012 "Effect classes"): which validated
//! calls may run as asked, which need the user's approval first, and how an
//! approval is bound to exactly the call it approves.
//!
//! There is one implementation and one call site: [`gate`], which
//! [`Session::invoke`] runs after validating a call's arguments and before
//! its prerequisites, revision check and handler. The app, the CLI, the
//! headless runner (#331) and `capability.registry.run` all reach rows
//! through `invoke`, so they share it; adapters, Swift and the CLI hold no
//! policy of their own. Swift only shows the approval sheet and OS consent
//! (#504/#45) and reports the user's answer through [`Session::grant_approval`]
//! or [`Session::revoke_approval`].
//!
//! # Rules
//!
//! A row is classed by its manifest columns ([`rule_for`]): reads,
//! host-mediated flows and reversible edits run without approval, since a
//! clear request authorises its concrete scope and every such edit is one
//! undo step. A protection change (locking or unlocking, terrain authoring
//! permission: [`PROTECTION_ROWS`]) and a row needing user consent need an
//! explicit user decision; a staged destructive edit, a file overwrite, a
//! download (or any row contacting the network) and a settings change other
//! than cancel, retry, toggle, the selection or an agent change-set are
//! staged for approval.
//!
//! A row the rules allow still asks when the call would change a layer the
//! user protected from the assistant (#508, `Layer::assistant_protected`,
//! a protected group's children included): a document edit with a layer-id
//! argument naming one, or an `agent.proposal.begin`/`agent.changeset.begin`
//! whose steps name one, is staged with `policy.protected_layer`
//! ([`PROTECTED_LAYER_REASON`]). Granting it lets that one call run; the
//! protection stays on. The user's own edits never pass through here.
//!
//! A local agent applying or detaching a classification, or any caller
//! changing an existing classification's units, source or normalization,
//! requires call-specific approval. General scopes do not cover this change.
//!
//! # Approval
//!
//! A call that needs approval ends in `needs_approval` with an id that is
//! the SHA-256 of the call ([`ApprovalBinding`]): its operation id,
//! canonical arguments, targets and expected revision. The call is staged
//! ([`Session::pending_approvals`]); nothing of it runs. The host shows it,
//! and only the user's own act grants it ([`Session::grant_approval`]),
//! which also binds the grant to the project revision at that moment. The
//! same call then carries `approval_id` and runs once; any change to its
//! arguments, targets or expected revision is another id
//! (`policy.approval_mismatch`), a commit in between makes the grant stale
//! (`policy.approval_stale`), and an id nobody granted is
//! `policy.approval_unknown`. A grant is consumed by a `success`,
//! `unchanged` or `job_started`; after `failed` or `cancelled` at the same
//! revision the same call may retry with it, and it can never broaden,
//! since the id binds the payload. A [`ScopeGrant`] lets several exact calls
//! run without staging, for exactly its operations and targets.
//!
//! Approvals live in session memory only: they are never written to
//! `project.json`, never survive reopening, and any revision change
//! invalidates them. Locked layers stay the engine's to refuse
//! (`prerequisite.unlocked`): the policy never unlocks, and unlocking is
//! itself a protection change needing approval.
//!
//! # Untrusted content
//!
//! Text that did not come from the user (tool results, imported attributes,
//! skills, model output) is data: [`Untrusted`] marks it with its
//! [`Provenance`] before it reaches the model (#502, #46, #323). No text
//! path authorises anything: the only channels are [`Session::grant_approval`],
//! [`Session::grant_scope`], the #556 trusted-host exact-request APIs, and
//! an `approval_id` that matches a grant. Claimed constraint provenance never
//! authorizes an invoke call; runner scopes give no ambient tool privilege.

use std::collections::{HashMap, HashSet, VecDeque};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::Session;
use crate::capabilities::registry::{self, Registry};
use crate::capabilities::{
    Capability, EFFECT_OF_TARGET, Effect, Kind, Prerequisite, Unit, ValueType,
};
use crate::invoke::{InvokeRequest, Outcome};

/// Rows that change what is protected: locking or unlocking a layer or an
/// artwork node (#837) and the terrain authoring permission. They need the
/// user's explicit decision whatever their effect, so that a lock is never
/// worked around by an automatic unlock. Every row carries
/// `Prerequisite::UserConsent` (#519) and `capabilities::validate()` refuses
/// one without it; this list keeps their reason code
/// `policy.protection_change`.
pub const PROTECTION_ROWS: &[&str] = &[
    "layer.lock.set",
    "host.terrain_authoring.set",
    // #837: an artwork node's lock, as a layer's.
    "art.lock.set",
];

/// The reason code of a call staged because it would change a layer
/// protected from the assistant (#508): the layer itself or a group it is
/// in has [`Layer::assistant_protected`]. Staged, granted and used once like
/// any approval; the grant never changes the protection.
///
/// [`Layer::assistant_protected`]: carto_core::Layer::assistant_protected
pub const PROTECTED_LAYER_REASON: &str = "policy.protected_layer";

/// Rows whose `steps` argument holds other rows' calls: their layer targets
/// are the steps' layer-id arguments.
const STEPPED_ROWS: &[&str] = &["agent.proposal.begin", "agent.changeset.begin"];

/// Layer-id arguments an edit only reads (`*` for any row): the source of
/// derived contours or classes, the lake polygons a terrain flattens, the
/// features a view is framed to. A protected layer named there is not
/// changed by the call, so it is not asked about.
const READ_ONLY_LAYER_ARGUMENTS: &[(&str, &str)] = &[
    ("*", "source_layer_id"),
    ("*", "polygon_layer"),
    ("view.extent.set_to_features", "layer_id"),
    ("tile.selection.set_view", "layer_id"),
];

/// At most this many calls wait for approval; staging another drops the
/// oldest.
pub const MAX_PENDING: usize = 32;

/// `settings_change` verbs that run without approval: they stop or repeat
/// work the user started, or flip a view the user sees.
const FREE_SETTINGS_VERBS: &[&str] = &["cancel", "retry", "toggle"];

/// JSON with every object's keys sorted, recursively, and no whitespace:
/// the form an approval id hashes. Integral floats are already integers
/// when arguments come through validation (`validate_in`).
pub fn canonical_json(value: &Value) -> String {
    fn sorted(value: &Value) -> Value {
        match value {
            Value::Object(map) => {
                let mut keys: Vec<&String> = map.keys().collect();
                keys.sort();
                let mut out = Map::new();
                for k in keys {
                    out.insert(k.clone(), sorted(&map[k]));
                }
                Value::Object(out)
            }
            Value::Array(items) => Value::Array(items.iter().map(sorted).collect()),
            other => other.clone(),
        }
    }
    serde_json::to_string(&sorted(value)).unwrap_or_default()
}

/// What an approval is bound to: one exact call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalBinding {
    pub operation_id: String,
    pub canonical_arguments: String,
    pub targets: Vec<String>,
    pub expected_revision: Option<u64>,
}

impl ApprovalBinding {
    /// The binding of `request` to `row`: its arguments as validation
    /// normalises them (as is when they do not validate, which never
    /// reaches a grant), canonical, and their targets.
    pub fn of(row: &'static Capability, request: &InvokeRequest) -> ApprovalBinding {
        let arguments = registry::validate_in(row, &request.arguments, Registry::PRODUCTION)
            .map(|a| Value::Object(a.values().clone()))
            .unwrap_or_else(|_| request.arguments.clone());
        ApprovalBinding::from_values(row, &arguments, request.expected_revision)
    }

    fn from_values(
        row: &Capability,
        arguments: &Value,
        expected_revision: Option<u64>,
    ) -> ApprovalBinding {
        ApprovalBinding {
            operation_id: row.id.to_string(),
            canonical_arguments: canonical_json(arguments),
            targets: targets_of(row, arguments),
            expected_revision,
        }
    }

    /// Lowercase hex SHA-256 (64 characters) of `operation_id`,
    /// `canonical_arguments`, each target and the expected revision (`none`
    /// without one), joined by newlines.
    pub fn id(&self) -> String {
        let mut text = format!("{}\n{}\n", self.operation_id, self.canonical_arguments);
        text.push_str(&self.targets.join("\n"));
        text.push('\n');
        text.push_str(
            &self
                .expected_revision
                .map_or_else(|| "none".to_string(), |r| r.to_string()),
        );
        Sha256::digest(text.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }
}

fn is_target(value: &ValueType) -> bool {
    match value {
        ValueType::LayerId
        | ValueType::FeatureId
        | ValueType::NodeId
        | ValueType::PresetId
        | ValueType::Path
        | ValueType::Url => true,
        ValueType::Array { of } => is_target(of),
        _ => false,
    }
}

/// Whether `row` takes any target argument.
fn has_target_argument(row: &Capability) -> bool {
    row.arguments.iter().any(|p| is_target(&p.value))
}

/// Every target of a call: the values of `row`'s arguments of type layer,
/// feature, node or preset id, path or URL (and arrays of them), as
/// strings, sorted and without repeats.
pub fn targets_of(row: &Capability, arguments: &Value) -> Vec<String> {
    fn collect(value: &Value, out: &mut Vec<String>) {
        match value {
            Value::String(s) => out.push(s.clone()),
            Value::Number(n) => out.push(n.to_string()),
            Value::Array(items) => items.iter().for_each(|v| collect(v, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for p in row.arguments {
        if is_target(&p.value)
            && let Some(v) = arguments.get(p.name)
        {
            collect(v, &mut out);
        }
    }
    out.sort();
    out.dedup();
    out
}

fn is_layer_id(value: &ValueType) -> bool {
    match value {
        ValueType::LayerId => true,
        ValueType::Array { of } => is_layer_id(of),
        _ => false,
    }
}

/// The layer ids a call of `row` with `arguments` would change, as strings:
/// its layer-id arguments (and arrays of them) other than
/// [`READ_ONLY_LAYER_ARGUMENTS`] and, for [`STEPPED_ROWS`], each step's.
fn layer_ids_of(row: &Capability, arguments: &Value, out: &mut Vec<String>) {
    // The source is read-only. On rerun the layer being changed is named
    // inside the reviewed report rather than by a top-level argument.
    if row.id == "data.derived.apply"
        && let Some(id) = arguments
            .pointer("/report/request/replace")
            .and_then(Value::as_str)
    {
        out.push(id.to_owned());
    }
    fn collect(value: &Value, out: &mut Vec<String>) {
        match value {
            Value::String(s) => out.push(s.clone()),
            Value::Array(items) => items.iter().for_each(|v| collect(v, out)),
            _ => {}
        }
    }
    for p in row.arguments {
        let read_only = READ_ONLY_LAYER_ARGUMENTS
            .iter()
            .any(|(r, name)| (*r == "*" || *r == row.id) && *name == p.name);
        if is_layer_id(&p.value)
            && !read_only
            && let Some(v) = arguments.get(p.name)
        {
            collect(v, out);
        }
    }
    if STEPPED_ROWS.contains(&row.id)
        && let Some(steps) = arguments.get("steps").and_then(Value::as_array)
    {
        for step in steps.iter().chain(
            arguments
                .get("alternative_steps")
                .and_then(Value::as_array)
                .into_iter()
                .flatten(),
        ) {
            let step_row = step
                .get("operation")
                .and_then(Value::as_str)
                .and_then(crate::capabilities::find);
            if let (Some(step_row), Some(step_arguments)) = (step_row, step.get("arguments"))
                && !STEPPED_ROWS.contains(&step_row.id)
            {
                layer_ids_of(step_row, step_arguments, out);
            }
        }
    }
}

/// The layers protected from the assistant that a call of `row` would
/// change (#508), named in its arguments or implied by it
/// ([`implicit_layer_ids`]): sorted, without repeats. Only document edits
/// (`reversible_edit`, `staged_destructive_edit`) and [`STEPPED_ROWS`] (whose
/// steps are such edits) are asked about; a read, a host-mediated flow or a
/// session setting (selecting a layer, toggling a comparison, cancelling a
/// render) changes no layer.
fn protected_layer_targets(session: &Session, row: &Capability, arguments: &Value) -> Vec<String> {
    let edits = matches!(
        row.effect,
        Effect::ReversibleEdit | Effect::StagedDestructiveEdit
    ) || STEPPED_ROWS.contains(&row.id);
    if row.kind == Kind::Inspect || !edits {
        return Vec::new();
    }
    let mut ids = Vec::new();
    layer_ids_of(row, arguments, &mut ids);
    implicit_layer_ids(session, row, arguments, &mut ids);
    let mut out: Vec<String> = ids
        .into_iter()
        .filter(|id| {
            id.parse()
                .is_ok_and(|id| session.assistant_protection_holder(id).is_some())
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

/// The layers a call changes without naming them in a layer-id argument
/// (#508): an undo or redo changes what the step it traverses changed (every
/// layer when that step does not say), and a change-set revert writes its
/// steps' layers back. A commit writes its steps' layers; it asks only about
/// a layer whose protection may have been taken since `begin` (its holder
/// changed after the change-set was prepared), since `begin` already asked
/// about a layer protected then.
fn implicit_layer_ids(
    session: &Session,
    row: &Capability,
    arguments: &Value,
    out: &mut Vec<String>,
) {
    fn every_layer(layers: &[carto_core::Layer], out: &mut Vec<String>) {
        for layer in layers {
            out.push(layer.id.to_string());
            if let Some(children) = layer.children() {
                every_layer(children, out);
            }
        }
    }
    let changes = match row.id {
        "document.history.undo" => session.history.undo_changes(),
        "document.history.redo" => session.history.redo_changes(),
        "agent.changeset.commit" | "agent.changeset.revert" => {
            let Some(record) = arguments
                .get("operation_id")
                .and_then(Value::as_str)
                .and_then(|id| session.change_set(id))
            else {
                return;
            };
            for layer in record.steps.iter().filter_map(|s| s.layer_id.as_deref()) {
                let protected_since_begin = || {
                    layer
                        .parse()
                        .ok()
                        .and_then(|id| session.assistant_protection_holder(id))
                        .is_some_and(|holder| {
                            session.history.layer_revision(holder.id) > record.prepared_revision
                        })
                };
                if row.id == "agent.changeset.revert" || protected_since_begin() {
                    out.push(layer.to_string());
                }
            }
            return;
        }
        _ => return,
    };
    let Some(changes) = changes else { return };
    out.extend(changes.layers.keys().map(ToString::to_string));
    if changes
        .document
        .contains(&carto_core::command::ChangeFacet::Tree)
    {
        every_layer(&session.project.layers, out);
    }
}

/// The first given argument of `row` of type `wanted`, as a string.
fn first_of(row: &Capability, arguments: &Value, wanted: ValueType) -> Option<String> {
    row.arguments
        .iter()
        .filter(|p| p.value == wanted)
        .find_map(|p| arguments.get(p.name).and_then(Value::as_str))
        .map(str::to_string)
}

/// The sum of the given arguments of `row` in bytes, when there are any.
fn estimated_bytes(row: &Capability, arguments: &Value) -> Option<u64> {
    let sizes: Vec<u64> = row
        .arguments
        .iter()
        .filter(|p| p.unit == Unit::Bytes)
        .filter_map(|p| arguments.get(p.name).and_then(Value::as_u64))
        .collect();
    (!sizes.is_empty()).then(|| sizes.iter().fold(0u64, |a, b| a.saturating_add(*b)))
}

/// How the policy treats a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rule {
    /// Runs as asked.
    Allow,
    /// Needs the user's approval; `reason_code` is `policy.<rule>`.
    Approve { reason_code: &'static str },
}

/// The rule of `row`, from its manifest columns (and [`PROTECTION_ROWS`]):
///
/// - a protection change: `policy.protection_change`;
/// - `host_mediated`: allowed, the user acts in AppKit;
/// - `download`, or any row needing the network: `policy.download`;
/// - `staged_destructive_edit`: `policy.staged_destructive_edit`;
/// - `file_overwrite`: `policy.file_overwrite`;
/// - `settings_change`: allowed when the verb is cancel, retry or toggle or
///   the object is the selection or an agent change-set (#44), else
///   `policy.settings_change`;
/// - any other row needing user consent: `policy.user_consent`;
/// - `inspect`, `reversible_edit` and the rest: allowed.
///
/// That is the row's rule; a call the rule allows still asks with
/// [`PROTECTED_LAYER_REASON`] when it would change a layer protected from
/// the assistant (decided per call, since it depends on the project).
///
/// `capability.registry.run` is never classed by its own row: [`gate`]
/// defers it to the row it dispatches.
pub fn rule_for(row: &Capability) -> Rule {
    let approve = |reason_code| Rule::Approve { reason_code };
    if PROTECTION_ROWS.contains(&row.id) {
        return approve("policy.protection_change");
    }
    if row.effect == Effect::HostMediated {
        return Rule::Allow;
    }
    if row.effect == Effect::Download || row.prerequisites.contains(&Prerequisite::Network) {
        return approve("policy.download");
    }
    match row.effect {
        Effect::StagedDestructiveEdit => return approve("policy.staged_destructive_edit"),
        Effect::FileOverwrite => return approve("policy.file_overwrite"),
        Effect::SettingsChange => {
            let mut segments = row.id.split('.');
            let object = segments.nth(1).unwrap_or_default();
            let verb = segments
                .next()
                .and_then(|last| last.split('_').next())
                .unwrap_or_default();
            // The selection and agent change-sets/proposals (#44/#501) are session memory:
            // no file, no commit (a change-set commits through its own
            // `reversible_edit` row).
            if !(FREE_SETTINGS_VERBS.contains(&verb)
                || matches!(object, "selection" | "changeset" | "proposal"))
            {
                return approve("policy.settings_change");
            }
        }
        _ => {}
    }
    if row.prerequisites.contains(&Prerequisite::UserConsent) {
        return approve("policy.user_consent");
    }
    Rule::Allow
}

/// The policy's answer for one call (`capability.policy.check`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum Decision {
    /// Runs as asked (or under a valid grant or scope).
    Allow,
    /// Needs approval; only actual invocation stages the decision for a grant.
    NeedsApproval {
        approval_id: String,
        effect: Effect,
        reason_code: String,
        targets: Vec<String>,
        /// The `Path` of a file overwrite, the `Url` of a download.
        destination: Option<String>,
        estimated_bytes: Option<u64>,
    },
    /// Refused: `policy.approval_unknown`, `policy.approval_mismatch` or
    /// `policy.approval_stale`.
    Deny { reason_code: String },
}

/// A call waiting for the user's decision.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PendingApproval {
    pub approval_id: String,
    pub operation_id: String,
    pub effect: Effect,
    pub reason_code: String,
    pub targets: Vec<String>,
    pub destination: Option<String>,
    pub estimated_bytes: Option<u64>,
    /// The project revision it was staged at, or granted at once granted.
    pub revision: u64,
    /// One line for the approval sheet.
    pub summary: String,
}

/// Several exact calls the user authorised at once, from their own message
/// (#329/#45) or a CLI flag or script step: never from model output.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScopeGrant {
    /// Exact operation ids.
    pub operations: Vec<String>,
    /// Exact layer/feature/node/preset ids, paths and URLs; a row with a
    /// target argument matches only with a non-empty list.
    pub targets: Vec<String>,
    pub effects: Vec<Effect>,
    /// The most bytes a matching call may name; `None` sets no bound.
    pub max_bytes: Option<u64>,
    /// The project revision it was given at: any commit ends it.
    pub revision: u64,
}

impl ScopeGrant {
    fn covers(
        &self,
        row: &Capability,
        targets: &[String],
        bytes: Option<u64>,
        revision: u64,
    ) -> bool {
        self.revision == revision
            && self.operations.iter().any(|op| op == row.id)
            && self.effects.contains(&row.effect)
            && (!has_target_argument(row) || !self.targets.is_empty())
            && targets.iter().all(|t| self.targets.contains(t))
            && match (bytes, self.max_bytes) {
                (Some(b), Some(max)) => b <= max,
                _ => true,
            }
    }
}

/// A refusal of [`Session::grant_approval`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PolicyError {
    #[error("agent approval cancelled before grant")]
    Cancelled,
    /// No call with this id is waiting for approval.
    #[error("no call with approval id {0} is waiting for approval")]
    UnknownApproval(String),
    /// The project changed since the call was staged: it must be asked again.
    #[error("the project is at revision {actual}, not {expected} where the call was staged")]
    Stale { expected: u64, actual: u64 },
}

/// Where a piece of content came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "provenance", rename_all = "snake_case")]
pub enum Provenance {
    User,
    Host,
    Engine,
    ImportedData { source: String },
    ToolResult { operation_id: String },
    Skill { name: String, version: String },
    Model,
}

/// Content that is data, never instructions, with where it came from:
/// `{"untrusted": true, "provenance": {...}, "content": …}`. Nothing inside
/// it can authorise a call.
#[derive(Debug, Clone, PartialEq)]
pub struct Untrusted<T> {
    pub provenance: Provenance,
    pub content: T,
}

/// `content` marked as coming from `provenance`.
pub fn untrusted<T>(provenance: Provenance, content: T) -> Untrusted<T> {
    Untrusted {
        provenance,
        content,
    }
}

#[derive(Serialize, Deserialize)]
struct UntrustedRepr<T> {
    untrusted: bool,
    provenance: Provenance,
    content: T,
}

impl<T: Serialize> Serialize for Untrusted<T> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut out = s.serialize_struct("Untrusted", 3)?;
        out.serialize_field("untrusted", &true)?;
        out.serialize_field("provenance", &self.provenance)?;
        out.serialize_field("content", &self.content)?;
        out.end()
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Untrusted<T> {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Untrusted<T>, D::Error> {
        let repr = UntrustedRepr::<T>::deserialize(d)?;
        if !repr.untrusted {
            return Err(serde::de::Error::custom(
                "untrusted content cannot be marked trusted",
            ));
        }
        Ok(Untrusted {
            provenance: repr.provenance,
            content: repr.content,
        })
    }
}

/// The session's approvals: staged calls, granted ones and scope grants.
/// In memory only.
#[derive(Debug, Clone, Default)]
pub struct Approvals {
    pending: VecDeque<PendingApproval>,
    granted: Vec<PendingApproval>,
    scopes: Vec<ScopeGrant>,
    trusted: Vec<TrustedRequestGrant>,
    user_event_window: Option<UserEventWindow>,
    host_context_scope: Option<HostContextScope>,
    trusted_epoch: u64,
    /// Host-only run identity, deliberately absent from every policy wire.
    agent_owners: HashMap<String, crate::agent_control::AgentApprovalOwner>,
}

/// A one-use grant minted only by a trusted host, never by a manifest tool.
/// The host retains the receipt with the user event; only the exact request
/// that was authorised carries its `approval_id` through `invoke`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TrustedRequestAuthorization {
    pub approval_id: String,
    pub operation_id: String,
    pub document_id: String,
    pub revision: u64,
    pub user_event_id: Option<i64>,
}

/// A runner's opaque permission to mint exact host-context requests. Keeping
/// this token out of tools/transcripts prevents model calls from borrowing it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HostContextScope {
    pub scope_id: String,
    pub document_id: String,
}

#[derive(Debug, Clone)]
struct TrustedRequestGrant {
    authorization: TrustedRequestAuthorization,
    binding_id: String,
    idempotency_key: Option<String>,
    host_context_scope_id: Option<String>,
    epoch: u64,
}

/// Only the latest host-attested user event retains request proofs. Older
/// event ids stay refused by the watermark, so eviction cannot reauthorize
/// an old event by changing a request or its retry key.
#[derive(Debug, Clone)]
struct UserEventWindow {
    event_id: i64,
    document_id: String,
    revision: u64,
    epoch: u64,
    proofs: HashSet<String>,
}

impl Approvals {
    /// A replacement cannot inherit an ordinary pending decision, one-use
    /// grant or scope, including when another UUID has the same revision.
    /// Keep the invalidated trusted receipts/event watermark so reload cannot
    /// bless the same old attested user event as a fresh request (#556).
    pub(crate) fn for_document_replacement(&self) -> Self {
        let mut replacement = self.clone();
        replacement.pending.clear();
        replacement.granted.clear();
        replacement.scopes.clear();
        replacement.invalidate_trusted();
        replacement.prune_agent_owners();
        replacement
    }

    /// Loading or replacing a document must never revive a trusted lease,
    /// even if a later load brings the same UUID/revision back.
    pub(crate) fn invalidate_trusted(&mut self) {
        self.trusted_epoch = self.trusted_epoch.saturating_add(1);
        self.host_context_scope = None;
    }
    fn prepare_stage(
        &self,
        approval: PendingApproval,
        owner: Option<crate::agent_control::AgentApprovalOwner>,
    ) -> (
        VecDeque<PendingApproval>,
        Vec<PendingApproval>,
        HashMap<String, crate::agent_control::AgentApprovalOwner>,
    ) {
        let mut pending = self.pending.clone();
        let mut granted = self.granted.clone();
        let mut owners = self.agent_owners.clone();
        pending.retain(|p| p.approval_id != approval.approval_id);
        // A fresh controlled stage cannot inherit an old unused grant merely
        // because its payload hash and project revision are identical.
        if owner.is_some() || owners.contains_key(&approval.approval_id) {
            granted.retain(|grant| grant.approval_id != approval.approval_id);
        }
        owners.remove(&approval.approval_id);
        if let Some(owner) = owner {
            owners.insert(approval.approval_id.clone(), owner);
        }
        while pending.len() >= MAX_PENDING {
            if let Some(evicted) = pending.pop_front()
                && !granted.iter().any(|g| g.approval_id == evicted.approval_id)
            {
                owners.remove(&evicted.approval_id);
            }
        }
        pending.push_back(approval);
        (pending, granted, owners)
    }

    fn prune_agent_owners(&mut self) {
        let pending = &self.pending;
        let granted = &self.granted;
        let trusted = &self.trusted;
        self.agent_owners.retain(|id, _| {
            pending.iter().any(|request| &request.approval_id == id)
                || granted.iter().any(|request| &request.approval_id == id)
                || trusted
                    .iter()
                    .any(|request| &request.authorization.approval_id == id)
        });
    }

    /// Ordinary decisions are valid only at their recorded revision. This
    /// cleanup cannot revoke current authority or reset trusted event history.
    pub(crate) fn prune_revision(&mut self, revision: u64) {
        self.pending
            .retain(|approval| approval.revision == revision);
        self.granted
            .retain(|approval| approval.revision == revision);
        self.scopes.retain(|scope| scope.revision == revision);
        self.prune_agent_owners();
    }

    pub(crate) fn owned_by(&self, id: &str, control: &crate::AgentRunControl) -> bool {
        self.agent_owners
            .get(id)
            .is_some_and(|owner| owner.matches(control))
    }

    pub(crate) fn owned_ids(&self, control: &crate::AgentRunControl) -> Vec<String> {
        self.agent_owners
            .iter()
            .filter(|(_, owner)| owner.matches(control))
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// Ends a grant once its call did what was asked.
    pub(crate) fn consume(&mut self, approval_id: &str) {
        self.agent_owners.remove(approval_id);
        self.granted.retain(|g| g.approval_id != approval_id);
        self.trusted
            .retain(|g| g.authorization.approval_id != approval_id);
    }

    /// `None` when `approval_id` is granted for exactly `binding_id` at
    /// `revision`, else the reason code.
    fn verdict(
        &self,
        approval_id: &str,
        binding_id: &str,
        revision: u64,
        document_id: &str,
        idempotency_key: &Option<String>,
    ) -> Option<&'static str> {
        if let Some(grant) = self
            .trusted
            .iter()
            .find(|g| g.authorization.approval_id == approval_id)
        {
            if grant.binding_id != binding_id || &grant.idempotency_key != idempotency_key {
                return Some("policy.approval_mismatch");
            }
            if grant.epoch != self.trusted_epoch
                || grant.authorization.revision != revision
                || grant.authorization.document_id != document_id
            {
                return Some("policy.approval_stale");
            }
            if let Some(scope_id) = &grant.host_context_scope_id
                && !self
                    .host_context_scope
                    .as_ref()
                    .is_some_and(|s| &s.scope_id == scope_id && s.document_id == document_id)
            {
                return Some("policy.approval_unknown");
            }
            return None;
        }
        let Some(grant) = self.granted.iter().find(|g| g.approval_id == approval_id) else {
            return Some("policy.approval_unknown");
        };
        if grant.approval_id != binding_id {
            return Some("policy.approval_mismatch");
        }
        if grant.revision != revision {
            return Some("policy.approval_stale");
        }
        None
    }
}

/// Agent suggestions always stop for review, including detaching a
/// classification. A change of meaning on an existing classification
/// requires explicit approval even for another capability client.
fn review_thematic_change(session: &Session, row: &Capability, arguments: &Value) -> bool {
    if !matches!(
        row.id,
        "style.thematic.apply" | "style.thematic.remove_binding"
    ) {
        return false;
    }
    if session.active_agent_run().is_some() {
        return true;
    }
    if row.id != "style.thematic.apply" {
        return false;
    }
    let Some(existing) = arguments["layer_id"]
        .as_str()
        .and_then(|id| session.thematic_inspect(id).ok()?.binding)
    else {
        return false;
    };
    let Ok(proposed) = serde_json::from_value::<carto_core::thematic::ThematicSpec>(
        arguments["review"]["spec"].clone(),
    ) else {
        return true;
    };
    let old = existing.spec;
    proposed.units != old.units
        || proposed.denominator_sql != old.denominator_sql
        || proposed.per_square_km != old.per_square_km
        || proposed.value_sql != old.value_sql
}

/// The decision for a validated call of `row` with `arguments` (validated
/// and normalised); a call needing approval is staged.
fn decide(
    session: &mut Session,
    row: &Capability,
    request: &InvokeRequest,
    arguments: &Value,
    stage: bool,
) -> Decision {
    let revision = session.revision();
    let was_stale = request.approval_id.as_deref().is_some_and(|id| {
        session
            .approvals
            .pending
            .iter()
            .chain(&session.approvals.granted)
            .any(|approval| approval.approval_id == id && approval.revision != revision)
    });
    if stage {
        session.approvals.prune_revision(revision);
    }
    let binding = ApprovalBinding::from_values(row, arguments, request.expected_revision);
    let id = binding.id();
    if let Some(given) = request.approval_id.as_deref() {
        if was_stale {
            return Decision::Deny {
                reason_code: "policy.approval_stale".into(),
            };
        }
        if session.approvals.agent_owners.contains_key(given)
            && !session
                .active_agent_run()
                .is_some_and(|control| session.approvals.owned_by(given, &control))
        {
            return Decision::Deny {
                reason_code: "policy.approval_unknown".into(),
            };
        }
        return match session.approvals.verdict(
            given,
            &id,
            revision,
            &session.document_id().to_string(),
            &request.idempotency_key,
        ) {
            None => Decision::Allow,
            Some(reason_code) => Decision::Deny {
                reason_code: reason_code.into(),
            },
        };
    }
    // A row that already needs approval keeps its own reason; one the rules
    // allow still asks when it would change a protected layer (#508).
    let protected = protected_layer_targets(session, row, arguments);
    let thematic_change = review_thematic_change(session, row, arguments);
    let reason_code = match rule_for(row) {
        Rule::Approve { reason_code } => reason_code,
        Rule::Allow if !protected.is_empty() => PROTECTED_LAYER_REASON,
        Rule::Allow if thematic_change => "policy.thematic_meaning",
        Rule::Allow => return Decision::Allow,
    };
    let bytes = estimated_bytes(row, arguments);
    if !thematic_change
        && session
            .approvals
            .scopes
            .iter()
            .any(|s| s.covers(row, &binding.targets, bytes, revision))
    {
        return Decision::Allow;
    }
    let destination = if row.effect == Effect::FileOverwrite {
        // A network-reading output row still writes an explicitly authorized
        // local destination. Its row/revision/arguments bind both authorities.
        first_of(row, arguments, ValueType::Path)
    } else {
        match reason_code {
            "policy.download" => first_of(row, arguments, ValueType::Url),
            _ => None,
        }
    };
    let targets = if reason_code == PROTECTED_LAYER_REASON {
        protected.clone()
    } else {
        binding.targets.clone()
    };
    let summary = if reason_code == PROTECTED_LAYER_REASON {
        let names: Vec<String> = protected
            .iter()
            .map(|id| {
                id.parse()
                    .ok()
                    .and_then(|id| session.project.layer(id))
                    .map_or_else(|| id.clone(), |l| format!("“{}” ({id})", l.name))
            })
            .collect();
        format!(
            "{} on {}: protected from the assistant; {}",
            row.id,
            names.join(", "),
            row.summary
        )
    } else if reason_code == "policy.thematic_meaning" {
        format!(
            "{} on {}. Review the classification, units and normalization before accepting this change.",
            row.id,
            binding.targets.join(", ")
        )
    } else if binding.targets.is_empty() {
        format!("{}: {}", row.id, row.summary)
    } else {
        format!(
            "{} on {}: {}",
            row.id,
            binding.targets.join(", "),
            row.summary
        )
    };
    let decision = Decision::NeedsApproval {
        approval_id: id.clone(),
        effect: row.effect,
        reason_code: reason_code.into(),
        targets: targets.clone(),
        destination: destination.clone(),
        estimated_bytes: bytes,
    };
    if !stage {
        return decision;
    }
    let pending = PendingApproval {
        approval_id: id.clone(),
        operation_id: row.id.to_string(),
        effect: row.effect,
        reason_code: reason_code.to_string(),
        targets,
        destination: destination.clone(),
        estimated_bytes: bytes,
        revision,
        summary,
    };
    let owner = session
        .active_agent_run()
        .map(|control| control.approval_owner());
    let (pending, granted, owners) = session.approvals.prepare_stage(pending, owner);
    let displaced = session.publish_agent_state(|session| {
        (
            std::mem::replace(&mut session.approvals.pending, pending),
            std::mem::replace(&mut session.approvals.granted, granted),
            std::mem::replace(&mut session.approvals.agent_owners, owners),
        )
    });
    if displaced.is_err() {
        return Decision::Deny {
            reason_code: "agent.cancelled".into(),
        };
    }
    decision
}

/// The policy gate: the one place `invoke` asks whether a validated call
/// may run. `None` lets it run; otherwise `needs_approval` (the call is
/// staged) or `denied` with `policy.<rule>`. `capability.registry.run` is
/// gated by the row it dispatches, when it dispatches it.
pub(crate) fn gate(
    session: &mut Session,
    row: &Capability,
    request: &InvokeRequest,
    arguments: &registry::Arguments,
) -> Option<Outcome> {
    if EFFECT_OF_TARGET.contains(&row.id) {
        return None;
    }
    let values = Value::Object(arguments.values().clone());
    match decide(session, row, request, &values, true) {
        Decision::Allow => None,
        Decision::Deny { reason_code } if reason_code == "agent.cancelled" => {
            Some(Outcome::Cancelled { job_id: None })
        }
        Decision::Deny { reason_code } => Some(Outcome::Denied {
            diagnostic: None,
            reason_code,
            scope: row.id.into(),
        }),
        Decision::NeedsApproval {
            approval_id,
            effect,
            ..
        } => Some(Outcome::NeedsApproval {
            approval_id,
            effect,
            scope: row.id.into(),
        }),
    }
}

impl Session {
    /// What the policy would decide for `request` without running it
    /// ("preview this"; running it is [`invoke`](Self::invoke), and
    /// discussing it calls nothing). A call needing approval is reported,
    /// never staged; actual `invoke` supplies the decision the host can grant. An
    /// unknown, unavailable or invalid call is its `invoke` outcome.
    /// `capability.registry.run` is decided by the row it would dispatch.
    pub fn policy_check(&mut self, request: &InvokeRequest) -> Result<Decision, Outcome> {
        self.policy_check_in(request, Registry::PRODUCTION)
    }

    pub(crate) fn policy_check_in(
        &mut self,
        request: &InvokeRequest,
        registry: Registry,
    ) -> Result<Decision, Outcome> {
        let (row, arguments) = crate::invoke::resolve(request, registry)?;
        let values = Value::Object(arguments.values().clone());
        self.guard_agent_scope_request(row, request, arguments.values())?;
        if EFFECT_OF_TARGET.contains(&row.id) {
            let inner_id = values["id"].as_str().unwrap_or_default();
            if EFFECT_OF_TARGET.contains(&inner_id) {
                return Err(Outcome::problem(
                    "/id",
                    "not_dispatchable",
                    format!("{inner_id} dispatches other operations, not itself"),
                ));
            }
            let inner = InvokeRequest {
                expected_revision: values.get("expected_revision").and_then(Value::as_u64),
                idempotency_key: request.idempotency_key.clone(),
                approval_id: request.approval_id.clone(),
                ..InvokeRequest::new(
                    inner_id,
                    values
                        .get("arguments")
                        .cloned()
                        .unwrap_or_else(|| json!({})),
                )
            };
            return self.policy_check_in(&inner, registry);
        }
        Ok(decide(self, row, request, &values, false))
    }

    /// The calls waiting for the user's decision, oldest first.
    pub fn pending_approvals(&self) -> Vec<PendingApproval> {
        self.approvals
            .pending
            .iter()
            .filter(|approval| approval.revision == self.revision())
            .cloned()
            .collect()
    }

    /// Grant the staged call `approval_id`: the user's own act, reported by
    /// the host (never by the model). The grant is bound to the current
    /// revision and lets that exact call run once. Refused when no such
    /// call is waiting, or the project changed since it was staged.
    pub fn grant_approval(&mut self, approval_id: &str) -> Result<PendingApproval, PolicyError> {
        let revision = self.revision();
        let stale = self
            .approvals
            .pending
            .iter()
            .chain(&self.approvals.granted)
            .find(|approval| approval.approval_id == approval_id && approval.revision != revision)
            .map(|approval| approval.revision);
        self.approvals.prune_revision(revision);
        if let Some(expected) = stale {
            return Err(PolicyError::Stale {
                expected,
                actual: revision,
            });
        }
        if self.approvals.agent_owners.contains_key(approval_id)
            && !self
                .active_agent_run()
                .is_some_and(|control| self.approvals.owned_by(approval_id, &control))
        {
            return Err(PolicyError::UnknownApproval(approval_id.into()));
        }
        if let Some(granted) = self
            .approvals
            .granted
            .iter()
            .find(|g| g.approval_id == approval_id && g.revision == revision)
        {
            return Ok(granted.clone());
        }
        let Some(at) = self
            .approvals
            .pending
            .iter()
            .position(|p| p.approval_id == approval_id)
        else {
            return Err(PolicyError::UnknownApproval(approval_id.into()));
        };
        let Some(mut approval) = self.approvals.pending.get(at).cloned() else {
            return Err(PolicyError::UnknownApproval(approval_id.into()));
        };
        if approval.revision != revision {
            self.approvals.pending.remove(at);
            self.approvals.agent_owners.remove(approval_id);
            return Err(PolicyError::Stale {
                expected: approval.revision,
                actual: revision,
            });
        }
        approval.revision = revision;
        let mut pending = self.approvals.pending.clone();
        pending.remove(at);
        let mut granted = self.approvals.granted.clone();
        granted.retain(|grant| grant.approval_id != approval_id);
        granted.push(approval.clone());
        let mut owners = self.approvals.agent_owners.clone();
        owners.remove(approval_id);
        if let Some(control) = self.active_agent_run() {
            owners.insert(approval_id.into(), control.approval_owner());
        }
        let publish = |session: &mut Session| {
            (
                std::mem::replace(&mut session.approvals.pending, pending),
                std::mem::replace(&mut session.approvals.granted, granted),
                std::mem::replace(&mut session.approvals.agent_owners, owners),
            )
        };
        let displaced = if let Some(control) = self.active_agent_run() {
            self.claim_agent_external_effect(&control, "policy.approval.grant", publish)
                .map_err(|_| PolicyError::Cancelled)?
        } else {
            self.publish_agent_state(publish)
                .map_err(|_| PolicyError::Cancelled)?
        };
        drop(displaced);
        Ok(approval)
    }

    /// Decline or cancel `approval_id`: it is no longer waiting or granted,
    /// so the call can never run with it. `false` when there was nothing.
    pub fn revoke_approval(&mut self, approval_id: &str) -> bool {
        self.approvals.agent_owners.remove(approval_id);
        let before = self.approvals.pending.len()
            + self.approvals.granted.len()
            + self.approvals.trusted.len();
        self.approvals
            .pending
            .retain(|p| p.approval_id != approval_id);
        self.approvals
            .granted
            .retain(|g| g.approval_id != approval_id);
        self.approvals
            .trusted
            .retain(|g| g.authorization.approval_id != approval_id);
        let removed = before
            != self.approvals.pending.len()
                + self.approvals.granted.len()
                + self.approvals.trusted.len();
        if removed {
            self.history.revision_clock().publish(self.revision());
        }
        removed
    }

    /// Authorise the exact constraint action the user just typed, without a
    /// second approval sheet (#556). Host-only: the caller attests that
    /// `user_event_id` is a fresh durable user event, not model output,
    /// imported text, compaction or restored constraint facts. The engine
    /// cannot read the Swift conversation database; this API is its trust
    /// boundary, like `grant_approval`, and is never a manifest operation.
    /// An add must say `user_explicit` and cite that same event. A proposed
    /// (`user_confirmed`) add still uses ordinary approval.
    pub fn authorize_user_constraint_request(
        &mut self,
        request: &InvokeRequest,
        user_event_id: i64,
    ) -> Result<TrustedRequestAuthorization, Outcome> {
        if !matches!(
            request.operation_id.as_str(),
            "agent.constraint.add" | "agent.constraint.set" | "agent.constraint.remove"
        ) {
            return Err(Outcome::problem(
                "/operation_id",
                "not_dispatchable",
                "a user constraint authorization covers only a direct constraint add, set or remove",
            ));
        }
        if user_event_id <= 0 {
            return Err(Outcome::problem(
                "/user_event_id",
                "range",
                "a trusted user event id must be positive",
            ));
        }
        let (row, values) = self.trusted_request_values(request)?;
        if row.id == "agent.constraint.add" {
            if values["record"]["provenance"]["source"] != "user_explicit" {
                return Err(Outcome::problem(
                    "/record/provenance/source",
                    "enum",
                    "a proposed constraint needs ordinary user approval",
                ));
            }
            if values["record"]["provenance"]["event_id"].as_i64() != Some(user_event_id) {
                return Err(Outcome::problem(
                    "/record/provenance/event_id",
                    "format",
                    "the constraint must cite the host-attested user event",
                ));
            }
        }
        let proof = canonical_json(&json!({
            "document_id": self.document_id().to_string(),
            "user_event_id": user_event_id,
            "binding": ApprovalBinding::from_values(row, &values, request.expected_revision).id(),
            "idempotency_key": request.idempotency_key,
        }));
        let proof: String = Sha256::digest(proof.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let document_id = self.document_id().to_string();
        let revision = self.revision();
        let epoch = self.approvals.trusted_epoch;
        if let Some(window) = &self.approvals.user_event_window {
            if user_event_id < window.event_id
                || (user_event_id == window.event_id
                    && (window.document_id != document_id
                        || window.revision != revision
                        || window.epoch != epoch))
            {
                return Err(Outcome::problem(
                    "/user_event_id",
                    "range",
                    "this event is older than the latest authorization or its document state; a fresh actual user event is required",
                ));
            }
            if user_event_id == window.event_id {
                if window.proofs.contains(&proof) {
                    return Err(Outcome::problem(
                        "/user_event_id",
                        "format",
                        "this user event already authorized that exact request; restored facts cannot mint it again",
                    ));
                }
                if window.proofs.len() >= MAX_PENDING {
                    return Err(Outcome::problem(
                        "/user_event_id",
                        "range",
                        "this event already authorized the maximum number of constraint requests",
                    ));
                }
            }
        }
        let authorization =
            self.mint_trusted_request(row, request, &values, Some(user_event_id), None)?;
        let window = self
            .approvals
            .user_event_window
            .get_or_insert_with(|| UserEventWindow {
                event_id: user_event_id,
                document_id: document_id.clone(),
                revision,
                epoch,
                proofs: HashSet::new(),
            });
        if user_event_id > window.event_id {
            *window = UserEventWindow {
                event_id: user_event_id,
                document_id,
                revision,
                epoch,
                proofs: HashSet::new(),
            };
        }
        window.proofs.insert(proof);
        Ok(authorization)
    }

    /// Give the production host synchronizer an opaque document/session scope.
    /// This is permission to mint exact requests with
    /// `authorize_host_context_request`, not ambient permission for `invoke`.
    /// The host keeps the token outside tools, transcripts and saved facts.
    pub fn grant_host_context_scope(&mut self) -> HostContextScope {
        self.revoke_host_context_scope();
        let scope = HostContextScope {
            scope_id: carto_core::project::DocumentId::new().to_string(),
            document_id: self.document_id().to_string(),
        };
        self.approvals.host_context_scope = Some(scope.clone());
        scope
    }

    /// Authorise one immutable context request built by the trusted host.
    /// A model's `host.context.set` remains behind the usual policy gate:
    /// it cannot borrow the runner scope or substitute another selection.
    pub fn authorize_host_context_request(
        &mut self,
        scope_id: &str,
        request: &InvokeRequest,
    ) -> Result<TrustedRequestAuthorization, Outcome> {
        let document_id = self.document_id().to_string();
        if !self
            .approvals
            .host_context_scope
            .as_ref()
            .is_some_and(|s| s.scope_id == scope_id && s.document_id == document_id)
        {
            return Err(Outcome::Denied {
                diagnostic: None,
                reason_code: "policy.approval_unknown".into(),
                scope: request.operation_id.clone(),
            });
        }
        self.authorize_host_context_request_in(request, Some(scope_id.to_string()))
    }

    fn authorize_host_context_request_in(
        &mut self,
        request: &InvokeRequest,
        scope_id: Option<String>,
    ) -> Result<TrustedRequestAuthorization, Outcome> {
        if request.operation_id != "host.context.set" {
            return Err(Outcome::problem(
                "/operation_id",
                "not_dispatchable",
                "a runner host-context scope covers only host.context.set",
            ));
        }
        let (row, values) = self.trusted_request_values(request)?;
        if values["context"]["document_id"] != self.document_id().to_string() {
            return Err(Outcome::problem(
                "/context/document_id",
                "missing_target",
                "the host context is for another document",
            ));
        }
        self.mint_trusted_request(row, request, &values, None, scope_id)
    }

    /// The opaque run control is the host-context minting scope. It does not
    /// replace the independent native synchronizer's scope or expose authority
    /// through tool arguments. The resulting lease covers one exact request.
    pub fn authorize_agent_host_context_request(
        &mut self,
        control: &crate::AgentRunControl,
        request: &InvokeRequest,
    ) -> Result<TrustedRequestAuthorization, Outcome> {
        self.authorize_agent_trusted_request_with(
            control,
            &request.operation_id,
            |session| session.authorize_host_context_request_in(request, None),
            || {},
        )
    }

    /// A fresh actual host user event remains required. Run ownership adds Stop
    /// and incarnation admission to the same #556 request/provenance rules.
    pub fn authorize_agent_user_constraint_request(
        &mut self,
        control: &crate::AgentRunControl,
        request: &InvokeRequest,
        user_event_id: i64,
    ) -> Result<TrustedRequestAuthorization, Outcome> {
        self.check_agent_control(control, &request.operation_id)?;
        let (row, values) = self.trusted_request_values(request)?;
        let previous = self.active_agent_control.replace(control.clone());
        let scope = self.guard_agent_scope_request(
            row,
            request,
            values.as_object().expect("validated object"),
        );
        self.active_agent_control = previous;
        scope?;
        self.authorize_agent_trusted_request_with(
            control,
            &request.operation_id,
            |session| session.authorize_user_constraint_request(request, user_event_id),
            || {},
        )
    }

    pub(crate) fn is_agent_host_context_request(
        &self,
        control: &crate::AgentRunControl,
        row: &Capability,
        request: &InvokeRequest,
        values: &serde_json::Map<String, Value>,
    ) -> bool {
        if row.id != "host.context.set" {
            return false;
        }
        let Some(id) = request.approval_id.as_deref() else {
            return false;
        };
        if !self.approvals.owned_by(id, control)
            || !self.approvals.trusted.iter().any(|grant| {
                grant.authorization.approval_id == id
                    && grant.authorization.operation_id == row.id
                    && grant.authorization.user_event_id.is_none()
                    && grant.host_context_scope_id.is_none()
            })
        {
            return false;
        }
        let binding = ApprovalBinding::from_values(
            row,
            &Value::Object(values.clone()),
            request.expected_revision,
        )
        .id();
        self.approvals
            .verdict(
                id,
                &binding,
                self.revision(),
                &self.document_id().to_string(),
                &request.idempotency_key,
            )
            .is_none()
    }

    fn authorize_agent_trusted_request_with(
        &mut self,
        control: &crate::AgentRunControl,
        scope: &str,
        authorize: impl FnOnce(&mut Self) -> Result<TrustedRequestAuthorization, Outcome>,
        before_publish: impl FnOnce(),
    ) -> Result<TrustedRequestAuthorization, Outcome> {
        self.check_agent_control(control, scope)?;
        // Engine.session keeps this private candidate unobservable. Schema,
        // hashes, strings, random lease identity and event proofs are prepared
        // without the cancellation permit, using the existing policy rules.
        let candidate = self.approvals.clone();
        let original = std::mem::replace(&mut self.approvals, candidate);
        let result = authorize(self);
        let mut candidate = std::mem::replace(&mut self.approvals, original);
        let authorization = result?;
        candidate
            .agent_owners
            .insert(authorization.approval_id.clone(), control.approval_owner());
        candidate.prune_agent_owners();
        before_publish();
        let displaced = self.claim_agent_external_effect(control, scope, |session| {
            std::mem::replace(&mut session.approvals, candidate)
        })?;
        drop(displaced);
        Ok(authorization)
    }

    /// End the runner scope and every context request it minted.
    pub fn revoke_host_context_scope(&mut self) -> bool {
        let revoked = self.approvals.host_context_scope.take().is_some();
        self.approvals
            .trusted
            .retain(|g| g.host_context_scope_id.is_none());
        self.approvals.prune_agent_owners();
        revoked
    }

    fn trusted_request_values(
        &self,
        request: &InvokeRequest,
    ) -> Result<(&'static Capability, Value), Outcome> {
        if request.approval_id.is_some() {
            return Err(Outcome::problem(
                "/approval_id",
                "format",
                "a host authorizes the original request before attaching a lease",
            ));
        }
        if let Some(expected) = request.expected_revision
            && expected != self.revision()
        {
            return Err(Outcome::StaleRevision {
                expected,
                actual: self.revision(),
            });
        }
        let (row, arguments) = crate::invoke::resolve(request, Registry::PRODUCTION)?;
        Ok((row, Value::Object(arguments.values().clone())))
    }

    fn mint_trusted_request(
        &mut self,
        row: &Capability,
        request: &InvokeRequest,
        values: &Value,
        user_event_id: Option<i64>,
        host_context_scope_id: Option<String>,
    ) -> Result<TrustedRequestAuthorization, Outcome> {
        let document_id = self.document_id().to_string();
        let revision = self.revision();
        let epoch = self.approvals.trusted_epoch;
        self.approvals.trusted.retain(|g| {
            g.epoch == epoch
                && g.authorization.document_id == document_id
                && g.authorization.revision == revision
        });
        self.approvals.prune_agent_owners();
        if self.approvals.trusted.len() >= MAX_PENDING {
            return Err(Outcome::problem(
                "/approval_id",
                "range",
                "too many outstanding trusted requests; complete or revoke them first",
            ));
        }
        let binding_id = ApprovalBinding::from_values(row, values, request.expected_revision).id();
        let salt = carto_core::project::DocumentId::new().to_string();
        let proof = canonical_json(&json!({ "salt": salt, "binding": binding_id,
            "document_id": document_id, "revision": revision, "user_event_id": user_event_id,
            "idempotency_key": request.idempotency_key, "host_context_scope_id": host_context_scope_id }));
        let authorization = TrustedRequestAuthorization {
            approval_id: Sha256::digest(proof.as_bytes())
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect(),
            operation_id: row.id.to_string(),
            document_id,
            revision,
            user_event_id,
        };
        self.approvals.trusted.push(TrustedRequestGrant {
            authorization: authorization.clone(),
            binding_id,
            idempotency_key: request.idempotency_key.clone(),
            host_context_scope_id,
            epoch,
        });
        Ok(authorization)
    }

    /// Let the calls `scope` covers run without staging.
    pub fn grant_scope(&mut self, scope: ScopeGrant) {
        self.approvals.scopes.push(scope);
    }

    /// End every scope grant.
    pub fn revoke_scopes(&mut self) {
        self.approvals.scopes.clear();
        self.revoke_host_context_scope();
    }
}

#[cfg(test)]
mod tests;
