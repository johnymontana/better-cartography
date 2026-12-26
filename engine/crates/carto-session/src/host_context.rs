//! Shared document context (#323, ADR 0012 "Host context"): what the user
//! is looking at, what they told the agent to respect, and what changed,
//! as engine state every caller reads the same way.
//!
//! - **Host context** ([`HostContext`]) is pushed into the session by its
//!   host: the app on every selection, view or revision change
//!   (`HostContextSync`), `carto capability invoke --host-context`, and
//!   #331's runner from a task's `host_context` turn. The engine never
//!   infers a selection; it only keeps the last one pushed and marks the
//!   parts of it whose layer a later commit removed ([`StaleRef`]).
//! - **The context snapshot** ([`ContextSnapshot`]) and the compact
//!   **project card** ([`ProjectCard`]) are built on demand from engine
//!   state plus that record, so they are never stale themselves; a host
//!   context read at another revision is reported (`host_is_stale`), not
//!   refused. [`Session::context_page`] pages what the card leaves out.
//! - **Reference resolution** ([`Session::resolve_reference`]) turns "this
//!   layer", "these rivers", "only this valley" or "the previous variant"
//!   into one [`ReferenceTarget`] scoped to `(document_id, revision)`, or one
//!   focused question; it never guesses.
//! - **User constraints** ([`ConstraintRecord`]) are structured records
//!   with scope, provenance and lifetime. Only the user states them: the
//!   provenance source has no agent value. They are session state, not
//!   document state: nothing here is written to `project.json`, and the
//!   agent runtime restores them on reopen from its conversation store
//!   (#324, `docs/m3/323-host-context-constraints.md`).
//!
//! None of this commits, bumps the revision, records undo or emits change
//! events. The recent-changes ring is fed by
//! [`Session::take_change_events`]: each drained event is copied into it
//! (at most [`RECENT_CHANGES`]) and stale selections and constraint scopes
//! are marked then. The FFI drains after every call, the CLI when it saves
//! a package and tests explicitly, so a session that has not drained (a
//! package the CLI just opened) has an empty ring.

use std::collections::{BTreeMap, VecDeque};

use carto_core::art::ArtId;
use carto_core::{Bbox, LayerId, Project};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{CellValue, ChangeEvent, Session, SessionError, TableQuery};

// The Layout workspace's page, selected artwork and frames (#911).
mod page_cards;
pub use page_cards::{ArtSelectionCard, FrameCard, FrameLink, MAX_CARD_ART, PageCard};
use page_cards::{page_exists, text_range_fits, text_range_problem};

/// The project card's target in tokens (#323).
pub const CARD_TOKENS: usize = 1500;
/// The project card's default budget in characters: [`CARD_TOKENS`] at
/// [`CHARS_PER_TOKEN`].
pub const DEFAULT_CARD_CHARS: usize = 2175;
/// The smallest and largest budgets `agent.context.get` accepts.
pub const MIN_CARD_CHARS: usize = 200;
pub const MAX_CARD_CHARS: usize = 65536;
/// Characters per token of the project card's text, measured with the
/// Qwen3-4B-Instruct-2507 tokenizer (the MLX text profile) in
/// `ProjectCardTokenBudgetTests`: 1.81 to 1.86 over the whole twelve-layer
/// card, 1.62 over a sixty-layer card cut to the default budget, and 1.52
/// over layer lines alone, whose UUIDs cost about 31 tokens each. It is set
/// below all of them, so that the estimate never undercounts and a card cut
/// to the default budget stays within [`CARD_TOKENS`]; see
/// `docs/m3/323-host-context-constraints.md`. The system model's tokenizer
/// is not public: its count is approximated at this ratio, never measured.
pub const CHARS_PER_TOKEN: f64 = 1.45;
/// Change events kept for `document.changes.observe` and the card.
pub const RECENT_CHANGES: usize = 64;
/// The newest change events the project card shows; the rest are paged.
pub const CARD_CHANGES: usize = 8;
/// Items per page of `agent.context.list`, by default and at most.
pub const DEFAULT_PAGE_SIZE: u32 = 50;
pub const MAX_PAGE_SIZE: u32 = 200;
/// Stale selection entries kept, newest last.
const MAX_STALE: usize = 16;

/// What the host shows the user, pushed by the app, the CLI or #331.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HostContext {
    /// Must equal the session's document id.
    pub document_id: String,
    /// The project revision the host read its state at.
    pub revision: u64,
    pub selected_layer_ids: Vec<String>,
    /// `[layer_id, feature_id]` pairs: attribute-table rows.
    pub selected_feature_ids: Vec<(String, i64)>,
    /// `[layer_id, feature_id]` pairs: the label the Labels tool holds.
    pub selected_label_ids: Vec<(String, i64)>,
    /// The page artwork selected on the Layout canvas (#849), as art ids.
    /// Absent is none, and none is not written, so a context without
    /// artwork reads and prints as before; ids whose node no longer exists
    /// are dropped.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub selected_art_ids: Vec<String>,
    /// The page the Layout workspace shows (#911), as a page id. Absent is
    /// none and is not written; an id whose page no longer exists is
    /// dropped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_page_id: Option<String>,
    /// The characters selected in a text node (#911). Absent is none and is
    /// not written; dropped when its node is gone or no longer holds the
    /// range.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_text_range: Option<TextRangeRef>,
    /// The visible extent, in map CRS units.
    pub view_extent: Bbox,
    /// `[width, height]` of the canvas, in points.
    #[schemars(with = "[u32; 2]")]
    pub canvas_size: (u32, u32),
}

/// A range of a text node's content (#911): `[start, end)` in Unicode
/// scalar values, `start <= end <= ` the content's length.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TextRangeRef {
    pub art_id: String,
    pub start: usize,
    pub end: usize,
}

/// What a reference names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RefKind {
    Layer,
    Feature,
    Label,
    Region,
    Variant,
}

/// A selected layer, feature or label whose layer a commit removed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct StaleRef {
    pub kind: RefKind,
    pub layer_id: String,
    pub feature_id: Option<i64>,
    /// The layer's name when it was last seen.
    pub last_name: Option<String>,
    /// The revision at which the removal was observed.
    pub removed_at_revision: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ViewCard {
    pub extent: Bbox,
    /// From the host context; `None` before any push.
    pub canvas_size: Option<(u32, u32)>,
    /// 1 : N at `canvas_size`; `None` without a canvas size.
    pub scale_denominator: Option<f64>,
    pub rotation_deg: f64,
}

/// One layer of the tree, as the context reports it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct LayerCard {
    pub id: String,
    pub parent_id: Option<String>,
    pub name: String,
    pub kind: String,
    pub depth: u32,
    pub visible: bool,
    /// Locked itself; a layer in a locked group is listed under `locks`.
    pub locked: bool,
    /// The assistant asks the user before changing it. Effective: itself or
    /// a group it is in.
    pub assistant_protected: bool,
    pub opacity: f32,
    /// The revision of the last commit that touched it.
    pub revision: u64,
    /// The id of the layer whose scale range hides it at the host's canvas
    /// size (itself or a group it is in).
    pub hidden_by: Option<String>,
    /// In the host's selection.
    pub selected: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SelectionCard {
    pub layers: Vec<LayerCard>,
    pub features: Vec<(String, i64)>,
    pub labels: Vec<(String, i64)>,
    pub stale: Vec<StaleRef>,
    /// The selected page artwork (#911), in the host's order; none is not
    /// written.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub art: Vec<ArtSelectionCard>,
}

/// A layer the engine refuses to edit, and the layer whose lock holds it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct LockCard {
    pub id: String,
    pub name: String,
    pub holder_id: String,
}

/// A job of the session's registry (#497): its id, kind (`export`,
/// `terrain_render`, `import`), the row that started it, its state and
/// progress in counts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct JobCard {
    pub job_id: String,
    pub kind: String,
    pub operation_id: Option<String>,
    pub state: String,
    pub stage: Option<String>,
    pub done: Option<u64>,
    pub total: Option<u64>,
}

impl JobCard {
    /// In a terminal state: completed, failed, cancelled or unknown effect.
    pub fn finished(&self) -> bool {
        matches!(
            self.state.as_str(),
            "completed" | "failed" | "cancelled" | "unknown_effect"
        )
    }
}

/// Everything the agent may ground on, from engine state plus the host
/// context.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ContextSnapshot {
    pub document_id: String,
    pub parent_document_id: Option<String>,
    pub revision: u64,
    pub name: String,
    pub crs: String,
    pub schema_version: u32,
    pub view: ViewCard,
    pub host: Option<HostContext>,
    /// The host context was read at another revision than the project's.
    pub host_is_stale: bool,
    pub selection: SelectionCard,
    /// Drawing order, as `layer.tree.list`.
    pub layers: Vec<LayerCard>,
    pub locks: Vec<LockCard>,
    /// The warnings of the last scene drawn.
    pub warnings: Vec<String>,
    pub jobs: Vec<JobCard>,
    pub constraints: Vec<ConstraintRecord>,
    /// Newest last, at most [`RECENT_CHANGES`].
    pub recent_changes: Vec<ChangeEvent>,
    /// The page the host shows, else the selection's, else the first
    /// (#911); none, and not written, in a document without pages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<PageCard>,
    /// The map frames on `page`, in `art.tree.list` order, with what is
    /// linked to them (#911); none is not written.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub frames: Vec<FrameCard>,
}

/// A section the card shortened, and the call that pages the rest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Omitted {
    pub section: String,
    pub shown: usize,
    pub total: usize,
    /// E.g. `agent.context.list section=layers page=2 page_size=7`.
    pub next: String,
}

/// The compact project card: deterministic text within a character budget.
/// Selection, locks, constraints, pending approvals, warnings and jobs are never shortened;
/// layers, then recent changes, are, each recorded in `omitted`. In a
/// document with pages, the page section (#911) is never shortened either,
/// but lists at most [`MAX_CARD_ART`] selected items and frames, the rest
/// recorded in `omitted`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ProjectCard {
    pub document_id: String,
    pub revision: u64,
    pub text: String,
    /// Characters (Unicode scalar values) of `text`.
    pub chars: usize,
    /// `ceil(chars / chars_per_token)`: an estimate, not a tokenizer count.
    pub estimated_tokens: usize,
    pub chars_per_token: f64,
    /// The sections that are never shortened exceed the budget alone.
    pub over_budget: bool,
    pub omitted: Vec<Omitted>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ContextSection {
    Layers,
    Features,
    Labels,
    Warnings,
    Changes,
    Constraints,
    Jobs,
    Locks,
    /// The selected page artwork (#911), optionally of one page.
    Art,
    /// The map frames of a page (#911): `page_id`, else the card's page.
    Frames,
}

impl ContextSection {
    pub const NAMES: &[&str] = &[
        "layers",
        "features",
        "labels",
        "warnings",
        "changes",
        "constraints",
        "jobs",
        "locks",
        "art",
        "frames",
    ];
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ContextPageQuery {
    pub section: ContextSection,
    /// Required for `features` and `labels`.
    pub layer_id: Option<String>,
    /// For `art` and `frames` (#911): only that page's. Not `page`, which
    /// is the page number below.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_id: Option<String>,
    /// From 1.
    pub page: u32,
    /// 1 to [`MAX_PAGE_SIZE`].
    pub page_size: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ContextPage {
    pub section: ContextSection,
    pub page: u32,
    pub page_size: u32,
    pub total: u64,
    pub revision: u64,
    pub items: Vec<Value>,
}

/// What a constraint asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ConstraintKind {
    /// Keep the labels the user placed by hand (label overrides).
    PreserveManualLabels,
    /// Layout objects (one to 128 artwork UUIDs) that proposals must leave alone.
    PinArtwork,
    /// `value: {"unit": "metres"}`.
    Units,
    /// `value: ["#rrggbb", …]`.
    MaintainPalette,
    /// `value` (or `scope.region`): the bbox to stay within, map CRS units.
    RestrictRegion,
    FreeText,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ConstraintScope {
    pub document_id: String,
    /// Empty: the whole document.
    #[serde(default)]
    pub layer_ids: Vec<String>,
    #[serde(default)]
    pub region: Option<Bbox>,
    /// Ids of `layer_ids` a commit removed, moved here by the engine.
    #[serde(default)]
    pub stale_layer_ids: Vec<String>,
}

/// Who stated a constraint: `user_explicit` (the user said it in their
/// own message) or `user_confirmed` (the agent proposed it and the user
/// confirmed it). There is no agent value: a model's guess is never a
/// durable user preference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ConstraintSource {
    UserExplicit,
    UserConfirmed,
}

/// Where a constraint came from (named apart from #322's
/// `policy::Provenance` of untrusted content).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ConstraintProvenance {
    pub source: ConstraintSource,
    /// The conversation event (#324) that stated or confirmed it.
    #[serde(default)]
    pub event_id: Option<i64>,
    /// The project revision when it was stated; 0 on add is the current one.
    #[serde(default)]
    pub stated_at_revision: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LifetimeKind {
    /// Until the conversation ends (the runtime removes it).
    Conversation,
    /// While the document is open.
    Document,
    UntilRevoked,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Lifetime {
    pub kind: LifetimeKind,
    /// No longer in force after this project revision.
    #[serde(default)]
    pub expires_at_revision: Option<u64>,
}

/// An explicit user constraint.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ConstraintRecord {
    /// A UUID; empty on add, and the engine assigns one.
    #[serde(default)]
    pub id: String,
    pub kind: ConstraintKind,
    /// Engine-captured map CRS for regional enforcement, never caller authority.
    /// Legacy/restored records may lack it and then refuse regional writes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region_crs: Option<String>,
    /// The user's wording.
    pub text: String,
    #[serde(default)]
    pub value: Option<Value>,
    pub scope: ConstraintScope,
    pub provenance: ConstraintProvenance,
    pub lifetime: Lifetime,
    pub active: bool,
}

impl ConstraintRecord {
    /// Active and not expired at `revision`.
    pub fn is_live(&self, revision: u64) -> bool {
        self.active
            && self
                .lifetime
                .expires_at_revision
                .is_none_or(|r| revision <= r)
    }

    /// The region of a `restrict_region` constraint.
    pub fn region(&self) -> Option<Bbox> {
        self.scope.region.or_else(|| {
            self.value
                .as_ref()
                .and_then(|v| serde_json::from_value(v.clone()).ok())
        })
    }
}

/// Fields of a constraint to change; `None` keeps the field.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConstraintPatch {
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub value: Option<Value>,
    #[serde(default)]
    pub scope: Option<ConstraintScope>,
    #[serde(default)]
    pub lifetime: Option<Lifetime>,
    #[serde(default)]
    pub active: Option<bool>,
}

/// Something the conversation named earlier (a proposal variant, a layer
/// the agent made), supplied by the runtime from its history (#324, #330).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ConversationRef {
    pub label: String,
    pub kind: RefKind,
    pub document_id: String,
    pub revision: u64,
    #[serde(default)]
    pub layer_id: Option<String>,
    #[serde(default)]
    pub target: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ReferenceQuery {
    /// The user's words: "this layer", "these rivers", "only this valley".
    pub phrase: String,
    pub kind: RefKind,
    /// A name the phrase carries ("Rivers").
    #[serde(default)]
    pub name: Option<String>,
    /// The project revision the query was built at; stale is refused.
    #[serde(default)]
    pub expected_revision: Option<u64>,
    /// The resolved layer's revision the query expects; stale is refused.
    #[serde(default)]
    pub expected_layer_revision: Option<u64>,
    #[serde(default)]
    pub conversation_refs: Vec<ConversationRef>,
}

/// One object, scoped to the document and revision it was resolved at.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ReferenceTarget {
    pub kind: RefKind,
    pub document_id: String,
    pub revision: u64,
    pub layer_id: Option<String>,
    pub layer_revision: Option<u64>,
    pub feature_ids: Vec<i64>,
    pub region: Option<Bbox>,
    /// The layer's name.
    pub name: Option<String>,
    /// A conversation reference's or constraint's label.
    pub label: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "resolution", rename_all = "snake_case")]
pub enum ReferenceResolution {
    Resolved {
        target: ReferenceTarget,
    },
    Ambiguous {
        candidates: Vec<ReferenceTarget>,
        field: String,
        question: String,
    },
    Stale {
        removed: StaleRef,
        question: String,
    },
    Unresolved {
        field: String,
        question: String,
    },
}

/// The definitions of `schemas/context.schema.json`.
#[derive(JsonSchema)]
#[allow(dead_code)]
pub(crate) struct ContextSchemas {
    host_context: HostContext,
    snapshot: ContextSnapshot,
    card: ProjectCard,
    page_query: ContextPageQuery,
    page: ContextPage,
    constraint: ConstraintRecord,
    patch: ConstraintPatch,
    reference_query: ReferenceQuery,
    target: ReferenceTarget,
    resolution: ReferenceResolution,
    conversation_ref: ConversationRef,
    stale_ref: StaleRef,
    text_range: TextRangeRef,
}

/// A problem with a constraint record: a JSON pointer into the record, an
/// `invoke` validation code and a message.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RecordProblem {
    pub path: &'static str,
    pub code: &'static str,
    pub message: String,
}

impl From<RecordProblem> for SessionError {
    fn from(p: RecordProblem) -> Self {
        SessionError::Other(p.message)
    }
}

/// The session's context state.
#[derive(Debug, Clone, Default)]
pub(crate) struct ContextState {
    host: Option<HostContext>,
    constraints: Vec<ConstraintRecord>,
    recent: VecDeque<ChangeEvent>,
    stale: Vec<StaleRef>,
    /// The last name seen of every layer a selection or constraint names.
    names: BTreeMap<String, String>,
}

fn layer_exists(project: &Project, id: &str) -> bool {
    id.parse::<LayerId>()
        .ok()
        .and_then(|id| project.layer(id))
        .is_some()
}

fn art_exists(project: &Project, id: &str) -> bool {
    id.parse::<ArtId>()
        .ok()
        .and_then(|id| project.art(id))
        .is_some()
}

fn layer_name(project: &Project, id: &str) -> Option<String> {
    id.parse::<LayerId>()
        .ok()
        .and_then(|id| project.layer(id))
        .map(|l| l.name.clone())
}

impl ContextState {
    /// Keep confirmed facts and their history when the same document is
    /// reverted. Selection and constraint scopes must be checked against the
    /// replacement contents; their old revision remains visibly stale.
    pub(crate) fn for_replacement(&self, project: &Project, revision: u64) -> Self {
        let mut context = self.clone();
        context.mark_removed(project, revision);
        context
    }

    /// Copies drained events into the ring and marks what they removed.
    pub(crate) fn observe<'a>(
        &mut self,
        events: impl IntoIterator<Item = &'a ChangeEvent>,
        project: &Project,
    ) {
        let mut last_revision = None;
        for event in events {
            last_revision = Some(event.revision);
            self.recent.push_back(event.clone());
            while self.recent.len() > RECENT_CHANGES {
                self.recent.pop_front();
            }
        }
        if let Some(revision) = last_revision {
            self.mark_removed(project, revision);
        }
    }

    fn remember_names(&mut self, project: &Project) {
        let mut ids: Vec<String> = Vec::new();
        if let Some(h) = &self.host {
            ids.extend(h.selected_layer_ids.iter().cloned());
            ids.extend(h.selected_feature_ids.iter().map(|(l, _)| l.clone()));
            ids.extend(h.selected_label_ids.iter().map(|(l, _)| l.clone()));
        }
        for c in &self.constraints {
            ids.extend(c.scope.layer_ids.iter().cloned());
        }
        for id in ids {
            if let Some(name) = layer_name(project, &id) {
                self.names.insert(id, name);
            }
        }
    }

    fn push_stale(&mut self, r: StaleRef) {
        self.stale.retain(|s| {
            !(s.kind == r.kind && s.layer_id == r.layer_id && s.feature_id == r.feature_id)
        });
        self.stale.push(r);
        if self.stale.len() > MAX_STALE {
            self.stale.remove(0);
        }
    }

    /// Moves selected ids whose layer is gone to the stale list and
    /// constraint scopes' ones to `stale_layer_ids` (and back when an undo
    /// restores the layer).
    fn mark_removed(&mut self, project: &Project, revision: u64) {
        let mut removed: Vec<StaleRef> = Vec::new();
        let names = &self.names;
        let stale_of = |kind: RefKind, layer_id: &str, feature_id: Option<i64>| StaleRef {
            kind,
            layer_id: layer_id.to_string(),
            feature_id,
            last_name: names.get(layer_id).cloned(),
            removed_at_revision: revision,
        };
        if let Some(h) = &mut self.host {
            h.selected_layer_ids.retain(|id| {
                let keep = layer_exists(project, id);
                if !keep {
                    removed.push(stale_of(RefKind::Layer, id, None));
                }
                keep
            });
            for (kind, list) in [
                (RefKind::Feature, &mut h.selected_feature_ids),
                (RefKind::Label, &mut h.selected_label_ids),
            ] {
                list.retain(|(layer, feature)| {
                    let keep = layer_exists(project, layer);
                    if !keep {
                        removed.push(stale_of(kind, layer, Some(*feature)));
                    }
                    keep
                });
            }
            // Page artwork has no stale list: a removed node simply leaves
            // the selection, as it leaves the Layout canvas's.
            h.selected_art_ids.retain(|id| art_exists(project, id));
            // So do the active page and a text range whose page or node is
            // gone (#911).
            if h.active_page_id
                .as_deref()
                .is_some_and(|id| !page_exists(project, id))
            {
                h.active_page_id = None;
            }
            if h.selected_text_range
                .as_ref()
                .is_some_and(|r| !text_range_fits(project, r))
            {
                h.selected_text_range = None;
            }
        }
        for r in removed {
            self.push_stale(r);
        }
        // An undo that restores a layer makes its stale entries moot.
        self.stale.retain(|s| !layer_exists(project, &s.layer_id));
        for c in &mut self.constraints {
            let (gone, kept): (Vec<String>, Vec<String>) = c
                .scope
                .layer_ids
                .drain(..)
                .partition(|id| !layer_exists(project, id));
            c.scope.layer_ids = kept;
            c.scope.stale_layer_ids.extend(gone);
            let (back, still): (Vec<String>, Vec<String>) = c
                .scope
                .stale_layer_ids
                .drain(..)
                .partition(|id| layer_exists(project, id));
            c.scope.stale_layer_ids = still;
            c.scope.layer_ids.extend(back);
        }
        self.remember_names(project);
    }
}

/// Words that point at what the user has selected or is looking at.
fn is_deictic(phrase: &str) -> bool {
    const WORDS: &[&str] = &[
        "this",
        "these",
        "that",
        "those",
        "selected",
        "selection",
        "current",
        "highlighted",
        "here",
    ];
    phrase
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .any(|w| WORDS.contains(&w))
}

fn same_name(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

/// A bbox for the card: whole units once any side is 100 or more (map
/// metres), else three decimals (degrees). Digits cost a token each.
fn bbox_text(b: &Bbox) -> String {
    let large = [b.min_x, b.min_y, b.max_x, b.max_y]
        .iter()
        .any(|v| v.abs() >= 100.0);
    let n = |v: f64| {
        if large {
            format!("{}", v.round())
        } else {
            short(v)
        }
    };
    format!(
        "[{}, {}, {}, {}]",
        n(b.min_x),
        n(b.min_y),
        n(b.max_x),
        n(b.max_y)
    )
}

/// A number with at most three decimals, without trailing zeros.
fn short(x: f64) -> String {
    let s = format!("{x:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.into() }
}

fn union(a: Option<Bbox>, b: Bbox) -> Bbox {
    match a {
        None => b,
        Some(a) => Bbox::new(
            a.min_x.min(b.min_x),
            a.min_y.min(b.min_y),
            a.max_x.max(b.max_x),
            a.max_y.max(b.max_y),
        ),
    }
}

fn cell_json(cell: &CellValue) -> Value {
    match cell {
        CellValue::Null => Value::Null,
        CellValue::Boolean(b) => json!(b),
        CellValue::Integer(i) => json!(i),
        CellValue::Real(r) => json!(r),
        CellValue::Text(s) | CellValue::Other(s) => json!(s),
    }
}

fn names_list(candidates: &[ReferenceTarget]) -> String {
    let items: Vec<String> = candidates
        .iter()
        .map(|c| {
            let name = c.name.as_deref().unwrap_or("unnamed");
            let id = c.layer_id.as_deref().unwrap_or("?");
            if c.feature_ids.is_empty() {
                format!("{name} ({id})")
            } else {
                format!("{name} ({id}) features {:?}", c.feature_ids)
            }
        })
        .collect();
    match items.len() {
        0 => String::new(),
        1 => items[0].clone(),
        n => format!("{} or {}", items[..n - 1].join(", "), items[n - 1]),
    }
}

impl Session {
    /// Store what the host shows the user. Refused when it is for another
    /// document. Selected ids whose layer no longer exists are kept as
    /// stale references, and a new selection of a kind supersedes that
    /// kind's stale ones. Commits nothing.
    pub(crate) fn prepare_host_context(
        &self,
        context: HostContext,
    ) -> Result<ContextState, SessionError> {
        let document = self.document_id().to_string();
        if context.document_id != document {
            return Err(SessionError::Other(format!(
                "host context is for document {}; this session is document {document}",
                context.document_id
            )));
        }
        if let Some(problem) = context
            .selected_text_range
            .as_ref()
            .and_then(|r| text_range_problem(&self.project, r))
        {
            return Err(SessionError::Validation(vec![crate::ValidationProblem {
                path: "/context/selected_text_range".into(),
                code: "range".into(),
                message: problem,
            }]));
        }
        let mut prepared = self.context.clone();
        let state = &mut prepared;
        if !context.selected_layer_ids.is_empty() {
            state.stale.retain(|s| s.kind != RefKind::Layer);
        }
        if !context.selected_feature_ids.is_empty() {
            state.stale.retain(|s| s.kind != RefKind::Feature);
        }
        if !context.selected_label_ids.is_empty() {
            state.stale.retain(|s| s.kind != RefKind::Label);
        }
        state.host = Some(context);
        let revision = self.project.revision;
        prepared.mark_removed(&self.project, revision);
        Ok(prepared)
    }
    pub fn set_host_context(&mut self, context: HostContext) -> Result<(), SessionError> {
        let prepared = self.prepare_host_context(context)?;
        let displaced =
            self.publish_agent_state(|session| std::mem::replace(&mut session.context, prepared))?;
        drop(displaced);
        Ok(())
    }

    /// The host context last pushed, stale ids removed.
    pub fn host_context(&self) -> Option<&HostContext> {
        self.context.host.as_ref()
    }

    /// Forget the host context and its stale references.
    pub fn clear_host_context(&mut self) {
        self.context.host = None;
        self.context.stale.clear();
    }

    /// Selected layers, features and labels whose layer was removed.
    pub(crate) fn stale_selection(&self) -> &[StaleRef] {
        &self.context.stale
    }

    fn layer_cards(&self) -> Vec<LayerCard> {
        let host = self.context.host.as_ref();
        let hidden: BTreeMap<String, String> = match host {
            Some(h) => self
                .layers_hidden_by_scale(h.canvas_size.0.max(1), h.canvas_size.1.max(1))
                .into_iter()
                .map(|l| (l.id, l.hidden_by))
                .collect(),
            None => BTreeMap::new(),
        };
        self.list_layers()
            .into_iter()
            .map(|l| LayerCard {
                revision: self.layer_revision(&l.id).unwrap_or(self.project.revision),
                assistant_protected: l
                    .id
                    .parse()
                    .is_ok_and(|id| self.project.assistant_protection_holder(id).is_some()),
                hidden_by: hidden.get(&l.id).cloned(),
                selected: host.is_some_and(|h| h.selected_layer_ids.contains(&l.id)),
                id: l.id,
                parent_id: l.parent_id,
                name: l.name,
                kind: l.kind,
                depth: l.depth,
                visible: l.visible,
                locked: l.locked,
                opacity: l.opacity,
            })
            .collect()
    }

    /// The session's jobs (#497) plus other processes' live jobs of the
    /// document (#538, #563). Other processes' history (their terminal and
    /// `unknown_effect` records) stays in `job.registry.list`, so a card is
    /// never filled with up to 64 foreign outcomes.
    fn job_cards(&self) -> Vec<JobCard> {
        let name = |v: Result<Value, serde_json::Error>| {
            v.ok()
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_default()
        };
        self.job_list_in(crate::jobs::JobListScope::ForeignLive)
            .into_iter()
            .map(|j| JobCard {
                job_id: j.id.to_string(),
                kind: name(serde_json::to_value(j.kind)),
                operation_id: j.operation_id,
                state: name(serde_json::to_value(j.state)),
                stage: j.progress.as_ref().map(|p| p.stage.clone()),
                done: j.progress.as_ref().map(|p| p.done),
                total: j.progress.as_ref().and_then(|p| p.total),
            })
            .collect()
    }

    fn lock_cards(&self) -> Vec<LockCard> {
        self.list_layers()
            .into_iter()
            .filter_map(|l| {
                let id: LayerId = l.id.parse().ok()?;
                let holder = self.project.lock_holder(id)?;
                Some(LockCard {
                    id: l.id,
                    name: l.name,
                    holder_id: holder.id.to_string(),
                })
            })
            .collect()
    }

    /// Everything the agent may ground on: engine state plus the host
    /// context. Built on demand, so never stale itself.
    pub fn context_snapshot(&self) -> ContextSnapshot {
        let info = self.document_info();
        let host = self.context.host.clone();
        let layers = self.layer_cards();
        let view = ViewCard {
            extent: self.view_extent(),
            canvas_size: host.as_ref().map(|h| h.canvas_size),
            scale_denominator: host.as_ref().map(|h| {
                self.view_scale_denominator(h.canvas_size.0.max(1), h.canvas_size.1.max(1))
            }),
            rotation_deg: self.project.view.rotation_deg,
        };
        let selection = SelectionCard {
            layers: layers.iter().filter(|l| l.selected).cloned().collect(),
            features: host
                .as_ref()
                .map(|h| h.selected_feature_ids.clone())
                .unwrap_or_default(),
            labels: host
                .as_ref()
                .map(|h| h.selected_label_ids.clone())
                .unwrap_or_default(),
            stale: self.stale_selection().to_vec(),
            art: self.art_selection_cards(host.as_ref(), None),
        };
        let page = self.page_card(host.as_ref());
        let frames = page
            .as_ref()
            .and_then(|p| p.id.parse().ok())
            .map(|p| self.frame_cards(p))
            .unwrap_or_default();
        ContextSnapshot {
            document_id: info.document_id.to_string(),
            parent_document_id: info.parent_document_id.map(|p| p.to_string()),
            revision: info.revision,
            name: info.name,
            crs: info.crs,
            schema_version: info.schema_version,
            view,
            host_is_stale: host.as_ref().is_some_and(|h| h.revision != info.revision),
            host,
            selection,
            layers,
            locks: self.lock_cards(),
            warnings: self.last_render_warnings(),
            jobs: self.job_cards(),
            constraints: self.context.constraints.clone(),
            recent_changes: self.context.recent.iter().cloned().collect(),
            page,
            frames,
        }
    }

    /// The compact project card within `max_chars` characters; see
    /// [`ProjectCard`]. Deterministic for one state.
    pub fn project_card(&self, max_chars: usize) -> ProjectCard {
        let snap = self.context_snapshot();
        let names: BTreeMap<&str, &str> = snap
            .layers
            .iter()
            .map(|l| (l.id.as_str(), l.name.as_str()))
            .collect();
        let named = |id: &str| match names.get(id) {
            Some(name) => format!("{name} ({id})"),
            None => format!("({id})"),
        };
        let mut req: Vec<String> = Vec::new();
        req.push(format!(
            "# Document {} ({}) revision {} crs {}",
            snap.name, snap.document_id, snap.revision, snap.crs
        ));
        let mut view = format!("## View\nextent {}", bbox_text(&snap.view.extent));
        if let Some((w, h)) = snap.view.canvas_size {
            view.push_str(&format!("; canvas {w}x{h} pt"));
        }
        if let Some(scale) = snap.view.scale_denominator {
            view.push_str(&format!("; scale 1:{}", scale.round()));
        }
        if snap.view.rotation_deg != 0.0 {
            view.push_str(&format!("; rotation {} deg", short(snap.view.rotation_deg)));
        }
        req.push(view);
        let mut sel = vec!["## Selection".to_string()];
        match &snap.host {
            None => sel.push("no host context".into()),
            Some(h) => {
                if snap.host_is_stale {
                    sel.push(format!(
                        "host context read at revision {} (now {})",
                        h.revision, snap.revision
                    ));
                }
                let layers: Vec<String> = h.selected_layer_ids.iter().map(|id| named(id)).collect();
                sel.push(format!(
                    "layers: {}",
                    if layers.is_empty() {
                        "none".into()
                    } else {
                        layers.join(", ")
                    }
                ));
                let pairs = |list: &[(String, i64)]| {
                    let mut by_layer: BTreeMap<&str, Vec<i64>> = BTreeMap::new();
                    for (l, f) in list {
                        by_layer.entry(l.as_str()).or_default().push(*f);
                    }
                    if by_layer.is_empty() {
                        return "none".to_string();
                    }
                    by_layer
                        .iter()
                        .map(|(l, ids)| format!("{} {:?}", named(l), ids))
                        .collect::<Vec<_>>()
                        .join("; ")
                };
                sel.push(format!("features: {}", pairs(&h.selected_feature_ids)));
                sel.push(format!("labels: {}", pairs(&h.selected_label_ids)));
                let art: Vec<String> = h
                    .selected_art_ids
                    .iter()
                    .map(|id| {
                        let name = id
                            .parse::<ArtId>()
                            .ok()
                            .and_then(|a| self.project.art(a))
                            .map(|n| n.name.as_str())
                            .unwrap_or("");
                        if name.is_empty() {
                            format!("({id})")
                        } else {
                            format!("{name} ({id})")
                        }
                    })
                    .collect();
                sel.push(format!(
                    "art: {}",
                    if art.is_empty() {
                        "none".into()
                    } else {
                        art.join(", ")
                    }
                ));
            }
        }
        for s in &snap.selection.stale {
            let kind = match s.kind {
                RefKind::Feature => "feature",
                RefKind::Label => "label",
                _ => "layer",
            };
            sel.push(format!(
                "stale {kind}: {} ({}){} removed at revision {}",
                s.last_name.as_deref().unwrap_or("unnamed"),
                s.layer_id,
                s.feature_id
                    .map(|f| format!(" feature {f}"))
                    .unwrap_or_default(),
                s.removed_at_revision
            ));
        }
        req.push(sel.join("\n"));
        // The Layout page, its selected artwork and frames (#911): only in
        // a document with pages, so a page-less card prints as before.
        let mut omitted = Vec::new();
        if let Some((section, shortened)) = self.page_section(&snap) {
            req.push(section);
            omitted.extend(shortened);
        }
        let mut locks = vec![format!("## Locks ({})", snap.locks.len())];
        for l in &snap.locks {
            if l.holder_id == l.id {
                locks.push(format!("- {} ({}) locked", l.name, l.id));
            } else {
                // The holder is listed above (or under layers) with its id.
                let holder = names.get(l.holder_id.as_str()).copied().unwrap_or("?");
                locks.push(format!("- {} ({}) locked by group {holder}", l.name, l.id));
            }
        }
        req.push(locks.join("\n"));
        let live: Vec<&ConstraintRecord> = snap
            .constraints
            .iter()
            .filter(|c| c.is_live(snap.revision))
            .collect();
        let mut cons = vec![format!("## Constraints ({})", live.len())];
        for c in &live {
            let kind = serde_json::to_value(c.kind)
                .ok()
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_default();
            let mut line = format!("- [{kind}] \"{}\" ({})", c.text, c.id);
            if let Some(v) = &c.value {
                line.push_str(&format!(" value {v}"));
            }
            if !c.scope.layer_ids.is_empty() {
                let layers: Vec<String> = c.scope.layer_ids.iter().map(|id| named(id)).collect();
                line.push_str(&format!(" layers {}", layers.join(", ")));
            }
            if let Some(r) = &c.scope.region {
                line.push_str(&format!(" region {}", bbox_text(r)));
            }
            if !c.scope.stale_layer_ids.is_empty() {
                line.push_str(&format!(" removed layers {:?}", c.scope.stale_layer_ids));
            }
            cons.push(line);
        }
        let inactive = snap.constraints.len() - live.len();
        if inactive > 0 {
            cons.push(format!(
                "{inactive} inactive: agent.constraint.list active_only=false"
            ));
        }
        req.push(cons.join("\n"));
        // Pending decisions are required context, never expendable transcript
        // history. A stale revision cannot still be approved (#555 separately
        // owns pruning the policy store itself).
        let pending: Vec<_> = self
            .pending_approvals()
            .into_iter()
            .filter(|approval| approval.revision == snap.revision)
            .collect();
        let mut approvals = vec![format!("## Pending approvals ({})", pending.len())];
        approvals.extend(pending.iter().map(|approval| {
            format!(
                "- {} at revision {}: {}",
                approval.operation_id, approval.revision, approval.summary
            )
        }));
        req.push(approvals.join("\n"));
        let mut warn = vec![format!("## Warnings ({})", snap.warnings.len())];
        warn.extend(snap.warnings.iter().map(|w| format!("- {w}")));
        req.push(warn.join("\n"));
        // Live jobs one by one; finished ones are counted and paged.
        let live_jobs: Vec<&JobCard> = snap.jobs.iter().filter(|j| !j.finished()).collect();
        let mut jobs = vec![format!("## Jobs ({} running)", live_jobs.len())];
        jobs.extend(live_jobs.iter().map(|j| {
            format!(
                "- {} {} {}{}{}",
                j.job_id,
                j.operation_id.as_deref().unwrap_or(&j.kind),
                j.state,
                j.stage
                    .as_deref()
                    .map(|s| format!(" {s}"))
                    .unwrap_or_default(),
                match (j.done, j.total) {
                    (Some(d), Some(t)) => format!(" {d}/{t}"),
                    (Some(d), None) => format!(" {d}"),
                    _ => String::new(),
                }
            )
        }));
        let finished = snap.jobs.len() - live_jobs.len();
        if finished > 0 {
            jobs.push(format!(
                "{finished} finished: agent.context.list section=jobs"
            ));
        }
        req.push(jobs.join("\n"));

        let len = |parts: &[String]| -> usize {
            parts.iter().map(|p| p.chars().count()).sum::<usize>() + parts.len().saturating_sub(1)
        };
        let required = len(&req);
        let over_budget = required > max_chars;
        let mut parts = req;

        // Layers, then recent changes, within what is left. Each section
        // reserves room for its "more" line.
        let layer_lines: Vec<String> = snap
            .layers
            .iter()
            .map(|l| {
                let mut flags: Vec<String> = Vec::new();
                if !l.visible {
                    flags.push("hidden".into());
                }
                if l.locked {
                    flags.push("locked".into());
                }
                if l.assistant_protected {
                    flags.push("protected from assistant".into());
                }
                if (l.opacity - 1.0).abs() > f32::EPSILON {
                    flags.push(format!("opacity {}", short(f64::from(l.opacity))));
                }
                if let Some(by) = &l.hidden_by {
                    flags.push(if by == &l.id {
                        "out of scale range".into()
                    } else {
                        format!("out of scale range by {by}")
                    });
                }
                if l.selected {
                    flags.push("selected".into());
                }
                format!(
                    "{}- {} ({}) {} r{}{}",
                    "  ".repeat(l.depth as usize),
                    l.name,
                    l.id,
                    l.kind,
                    l.revision,
                    if flags.is_empty() {
                        String::new()
                    } else {
                        format!(", {}", flags.join(", "))
                    }
                )
            })
            .collect();
        let change_lines: Vec<String> = snap
            .recent_changes
            .iter()
            .map(|e| {
                let origin = serde_json::to_value(e.origin)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_string))
                    .unwrap_or_default();
                let kind = serde_json::to_value(e.kind)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_string))
                    .unwrap_or_default();
                // By name: the ids are under layers (an id only for a
                // layer that is gone).
                let layers: Vec<String> = e
                    .layers
                    .iter()
                    .map(|l| {
                        let id = l.id.to_string();
                        names.get(id.as_str()).map_or(id, |n| (*n).to_string())
                    })
                    .collect();
                format!(
                    "- r{} {origin} {kind} \"{}\"{}",
                    e.revision,
                    e.label,
                    if layers.is_empty() {
                        String::new()
                    } else {
                        format!(": {}", layers.join(", "))
                    }
                )
            })
            .collect();
        let sections: [(&str, &str, Vec<String>, bool); 2] = [
            ("layers", "Layers", layer_lines, false),
            ("changes", "Recent changes", change_lines, true),
        ];
        for (section, title, lines, newest_last) in sections {
            let total = lines.len();
            if total == 0 && section == "changes" {
                continue;
            }
            let header = format!("## {title} ({total})");
            // Room for "\n" and the section's block.
            let avail = max_chars.saturating_sub(len(&parts) + 1);
            // The card shows the newest changes only; the rest are paged.
            let cap = if newest_last {
                CARD_CHANGES
            } else {
                usize::MAX
            };
            let more = |shown: usize| {
                let (page, size) = if newest_last {
                    // The older ones: the first page, oldest first.
                    (1, total - shown)
                } else if shown == 0 {
                    (1, DEFAULT_PAGE_SIZE as usize)
                } else {
                    (2, shown)
                };
                let next =
                    format!("agent.context.list section={section} page={page} page_size={size}");
                (format!("... {} more: {next}", total - shown), next)
            };
            let block_len = |shown: &[&String], more_line: Option<&str>| {
                header.chars().count()
                    + shown.iter().map(|l| l.chars().count() + 1).sum::<usize>()
                    + more_line.map_or(0, |m| m.chars().count() + 1)
            };
            let all: Vec<&String> = lines.iter().collect();
            if total <= cap && block_len(&all, None) <= avail {
                let mut block = vec![header];
                block.extend(lines);
                parts.push(block.join("\n"));
                continue;
            }
            // Changes keep the newest, layers the bottom of the drawing
            // order first, as the tree lists them.
            let ordered: Vec<&String> = if newest_last {
                lines.iter().rev().collect()
            } else {
                lines.iter().collect()
            };
            let mut shown: Vec<&String> = Vec::new();
            for line in ordered.into_iter().take(cap) {
                shown.push(line);
                if block_len(&shown, Some(&more(shown.len()).0)) > avail {
                    shown.pop();
                    break;
                }
            }
            let (more_line, next) = more(shown.len());
            omitted.push(Omitted {
                section: section.into(),
                shown: shown.len(),
                total,
                next,
            });
            if block_len(&shown, Some(&more_line)) > avail {
                // Not even the header and its "more" line fit.
                continue;
            }
            if newest_last {
                shown.reverse();
            }
            let mut block = vec![header];
            if newest_last {
                block.push(more_line);
                block.extend(shown.into_iter().cloned());
            } else {
                block.extend(shown.into_iter().cloned());
                block.push(more_line);
            }
            parts.push(block.join("\n"));
        }
        let text = parts.join("\n");
        let chars = text.chars().count();
        ProjectCard {
            document_id: snap.document_id,
            revision: snap.revision,
            chars,
            estimated_tokens: (chars as f64 / CHARS_PER_TOKEN).ceil() as usize,
            chars_per_token: CHARS_PER_TOKEN,
            over_budget,
            omitted,
            text,
        }
    }

    /// One page of a context section, in a fixed order: layers in drawing
    /// order, features by feature id, labels in drawing order, changes
    /// oldest first, constraints as added.
    pub fn context_page(&self, query: ContextPageQuery) -> Result<ContextPage, SessionError> {
        if query.page == 0 || query.page_size == 0 || query.page_size > MAX_PAGE_SIZE {
            return Err(SessionError::Other(format!(
                "page must be at least 1 and page_size 1 to {MAX_PAGE_SIZE}"
            )));
        }
        let offset = u64::from(query.page - 1) * u64::from(query.page_size);
        let size = query.page_size as usize;
        let layer = || {
            query.layer_id.clone().ok_or_else(|| {
                SessionError::Other("layer_id is required for features and labels".into())
            })
        };
        let page_of = |all: Vec<Value>| {
            let total = all.len() as u64;
            let items = all
                .into_iter()
                .skip(usize::try_from(offset).unwrap_or(usize::MAX))
                .take(size)
                .collect();
            (total, items)
        };
        let (total, items) = match query.section {
            ContextSection::Layers => page_of(
                self.layer_cards()
                    .iter()
                    .map(crate::capabilities::registry::result_json)
                    .collect::<Result<_, _>>()?,
            ),
            ContextSection::Locks => page_of(
                self.lock_cards()
                    .iter()
                    .map(serde_json::to_value)
                    .collect::<Result<_, _>>()?,
            ),
            ContextSection::Warnings => page_of(
                self.last_render_warnings()
                    .into_iter()
                    .map(Value::String)
                    .collect(),
            ),
            ContextSection::Changes => page_of(
                self.context
                    .recent
                    .iter()
                    .map(serde_json::to_value)
                    .collect::<Result<_, _>>()?,
            ),
            ContextSection::Constraints => page_of(
                self.context
                    .constraints
                    .iter()
                    .map(serde_json::to_value)
                    .collect::<Result<_, _>>()?,
            ),
            ContextSection::Jobs => page_of(
                self.job_cards()
                    .iter()
                    .map(serde_json::to_value)
                    .collect::<Result<_, _>>()?,
            ),
            ContextSection::Art => {
                let page = query
                    .page_id
                    .as_deref()
                    .map(|id| self.existing_page(id))
                    .transpose()?;
                page_of(
                    self.art_selection_cards(self.context.host.as_ref(), page)
                        .iter()
                        .map(crate::capabilities::registry::result_json)
                        .collect::<Result<_, _>>()?,
                )
            }
            ContextSection::Frames => {
                page_of(match self.context_page_id(query.page_id.as_deref())? {
                    Some(page) => self
                        .frame_cards(page)
                        .iter()
                        .map(crate::capabilities::registry::result_json)
                        .collect::<Result<_, _>>()?,
                    None => Vec::new(),
                })
            }
            ContextSection::Labels => {
                let id = layer()?;
                self.existing_layer_id(&id)?;
                page_of(
                    self.placed_labels()
                        .into_iter()
                        .filter(|l| l.layer_id == id)
                        .map(|l| crate::capabilities::registry::result_json(&l))
                        .collect::<Result<_, _>>()?,
                )
            }
            ContextSection::Features => {
                let id = layer()?;
                let page = self.query_table(
                    &id,
                    &TableQuery {
                        offset,
                        limit: query.page_size,
                        sort: None,
                        filter: None,
                    },
                )?;
                // Attribute values are imported data: wrapped as untrusted
                // content (#322's shape) so the model reads them as data.
                let items = page
                    .rows
                    .iter()
                    .map(|row| {
                        let content: serde_json::Map<String, Value> = page
                            .columns
                            .iter()
                            .zip(&row.cells)
                            .map(|(c, v)| (c.name.clone(), cell_json(v)))
                            .collect();
                        json!({
                            "feature_id": row.feature_id,
                            "untrusted": true,
                            "provenance": {"provenance": "imported_data", "source": format!("layer {id}")},
                            "content": content,
                        })
                    })
                    .collect();
                (u64::try_from(page.total).unwrap_or(0), items)
            }
        };
        Ok(ContextPage {
            section: query.section,
            page: query.page,
            page_size: query.page_size,
            total,
            revision: self.project.revision,
            items,
        })
    }

    fn existing_layer_id(&self, id: &str) -> Result<(), SessionError> {
        self.layer_revision(id).map(|_| ())
    }

    /// The delivered change events kept in the ring with a revision above
    /// `since_revision`, oldest first. Does not drain: the FFI's change
    /// observer still receives each event once.
    pub fn recent_changes(&self, since_revision: Option<u64>) -> Vec<ChangeEvent> {
        self.context
            .recent
            .iter()
            .filter(|e| since_revision.is_none_or(|r| e.revision > r))
            .cloned()
            .collect()
    }

    fn layer_target(&self, kind: RefKind, id: &str, feature_ids: Vec<i64>) -> ReferenceTarget {
        ReferenceTarget {
            kind,
            document_id: self.document_id().to_string(),
            revision: self.project.revision,
            layer_id: Some(id.to_string()),
            layer_revision: self.layer_revision(id).ok(),
            feature_ids,
            region: None,
            name: layer_name(&self.project, id),
            label: None,
        }
    }

    fn stale_question(&self, removed: &StaleRef, phrase: &str) -> String {
        let what = match removed.kind {
            RefKind::Feature => "features of the layer",
            RefKind::Label => "label of the layer",
            _ => "layer",
        };
        format!(
            "The {what} \"{}\" ({}) you selected was removed at revision {}; the document is now at revision {}. Which layer do you mean by \"{phrase}\"?",
            removed.last_name.as_deref().unwrap_or("unnamed"),
            removed.layer_id,
            removed.removed_at_revision,
            self.project.revision
        )
    }

    /// Resolve the user's words to one object of this document at this
    /// revision, or to one focused question: duplicate names are
    /// `Ambiguous`, a removed selection `Stale`, nothing `Unresolved`. A
    /// stale `expected_revision` or `expected_layer_revision` is
    /// [`SessionError::StaleRevision`].
    pub fn resolve_reference(
        &self,
        query: &ReferenceQuery,
    ) -> Result<ReferenceResolution, SessionError> {
        self.check_revision(query.expected_revision)?;
        let phrase = query.phrase.trim();
        let deictic = is_deictic(phrase);
        let host = self.context.host.as_ref();
        let name_matches = |id: &str| {
            query.name.as_deref().is_none_or(|n| {
                layer_name(&self.project, id).is_some_and(|actual| same_name(&actual, n))
            })
        };
        let stale_of = |kinds: &[RefKind]| {
            self.context
                .stale
                .iter()
                .rev()
                .find(|s| {
                    kinds.contains(&s.kind)
                        && query
                            .name
                            .as_deref()
                            .is_none_or(|n| s.last_name.as_deref().is_some_and(|l| same_name(l, n)))
                })
                .cloned()
        };
        let resolution = match query.kind {
            RefKind::Layer => {
                let selected: Vec<String> = host
                    .map(|h| h.selected_layer_ids.clone())
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|id| layer_exists(&self.project, id))
                    .collect();
                let by_name = |n: &str| -> Vec<String> {
                    self.list_layers()
                        .into_iter()
                        .filter(|l| same_name(&l.name, n))
                        .map(|l| l.id)
                        .collect()
                };
                let candidates: Vec<String> =
                    if (deictic || query.name.is_none()) && !selected.is_empty() {
                        let filtered: Vec<String> = selected
                            .iter()
                            .filter(|id| name_matches(id))
                            .cloned()
                            .collect();
                        match (&query.name, filtered.is_empty()) {
                            (Some(n), true) => by_name(n),
                            _ => filtered,
                        }
                    } else if let Some(n) = &query.name {
                        by_name(n)
                    } else {
                        Vec::new()
                    };
                let targets: Vec<ReferenceTarget> = candidates
                    .iter()
                    .map(|id| self.layer_target(RefKind::Layer, id, Vec::new()))
                    .collect();
                match targets.len() {
                    1 => ReferenceResolution::Resolved {
                        target: targets.into_iter().next().expect("one target"),
                    },
                    0 => match stale_of(&[RefKind::Layer]) {
                        Some(removed) if deictic || query.name.is_some() => {
                            ReferenceResolution::Stale {
                                question: self.stale_question(&removed, phrase),
                                removed,
                            }
                        }
                        _ => ReferenceResolution::Unresolved {
                            field: "layer_id".into(),
                            question: match &query.name {
                                Some(n) => format!(
                                    "No layer is named \"{n}\". Which layer do you mean by \"{phrase}\"? layer.tree.list lists them."
                                ),
                                None => format!(
                                    "Which layer do you mean by \"{phrase}\"? Nothing is selected: select it in the sidebar or name it."
                                ),
                            },
                        },
                    },
                    _ => ReferenceResolution::Ambiguous {
                        question: format!(
                            "Several layers match \"{phrase}\": {}. Which one do you mean?",
                            names_list(&targets)
                        ),
                        candidates: targets,
                        field: "layer_id".into(),
                    },
                }
            }
            RefKind::Feature | RefKind::Label => {
                let pairs: Vec<(String, i64)> = host
                    .map(|h| {
                        if query.kind == RefKind::Feature {
                            h.selected_feature_ids.clone()
                        } else {
                            h.selected_label_ids.clone()
                        }
                    })
                    .unwrap_or_default();
                let mut by_layer: BTreeMap<String, Vec<i64>> = BTreeMap::new();
                for (l, f) in pairs {
                    if layer_exists(&self.project, &l) && name_matches(&l) {
                        by_layer.entry(l).or_default().push(f);
                    }
                }
                let targets: Vec<ReferenceTarget> = by_layer
                    .into_iter()
                    .map(|(l, mut ids)| {
                        ids.sort_unstable();
                        ids.dedup();
                        self.layer_target(query.kind, &l, ids)
                    })
                    .collect();
                let noun = if query.kind == RefKind::Feature {
                    "features"
                } else {
                    "label"
                };
                match targets.len() {
                    1 => ReferenceResolution::Resolved {
                        target: targets.into_iter().next().expect("one target"),
                    },
                    0 => match stale_of(&[query.kind]) {
                        Some(removed) => ReferenceResolution::Stale {
                            question: self.stale_question(&removed, phrase),
                            removed,
                        },
                        None => ReferenceResolution::Unresolved {
                            field: "feature_ids".into(),
                            question: if query.kind == RefKind::Feature {
                                format!(
                                    "Which features do you mean by \"{phrase}\"? None are selected: select their rows in the attribute table."
                                )
                            } else {
                                format!(
                                    "Which label do you mean by \"{phrase}\"? None is selected: click it with the Labels tool."
                                )
                            },
                        },
                    },
                    _ => ReferenceResolution::Ambiguous {
                        question: format!(
                            "Selected {noun} are in several layers: {}. Which layer's do you mean by \"{phrase}\"?",
                            names_list(&targets)
                        ),
                        candidates: targets,
                        field: "feature_ids".into(),
                    },
                }
            }
            RefKind::Region => self.resolve_region(phrase)?,
            RefKind::Variant => {
                let document = self.document_id().to_string();
                let variants: Vec<&ConversationRef> = query
                    .conversation_refs
                    .iter()
                    .filter(|r| r.kind == RefKind::Variant)
                    .filter(|r| query.name.as_deref().is_none_or(|n| same_name(&r.label, n)))
                    .collect();
                let here: Vec<&&ConversationRef> = variants
                    .iter()
                    .filter(|r| r.document_id == document)
                    .collect();
                // The newest: the highest revision, the last given on a tie.
                let newest = here
                    .iter()
                    .enumerate()
                    .max_by_key(|(i, r)| (r.revision, *i))
                    .map(|(_, r)| **r);
                match newest {
                    Some(r) => ReferenceResolution::Resolved {
                        target: ReferenceTarget {
                            kind: RefKind::Variant,
                            document_id: document,
                            revision: r.revision,
                            layer_id: r.layer_id.clone(),
                            layer_revision: r
                                .layer_id
                                .as_deref()
                                .and_then(|id| self.layer_revision(id).ok()),
                            feature_ids: Vec::new(),
                            region: r
                                .target
                                .as_ref()
                                .and_then(|t| serde_json::from_value(t.clone()).ok()),
                            name: r
                                .layer_id
                                .as_deref()
                                .and_then(|id| layer_name(&self.project, id)),
                            label: Some(r.label.clone()),
                        },
                    },
                    None => ReferenceResolution::Unresolved {
                        field: "variant".into(),
                        question: if variants.is_empty() {
                            format!(
                                "Which variant do you mean by \"{phrase}\"? None was proposed in this conversation."
                            )
                        } else {
                            format!(
                                "Which variant do you mean by \"{phrase}\"? The variants proposed earlier belong to another document."
                            )
                        },
                    },
                }
            }
        };
        if let ReferenceResolution::Resolved { target } = &resolution
            && let Some(id) = &target.layer_id
            && query.expected_layer_revision.is_some()
        {
            self.check_layer_revision(id, query.expected_layer_revision)?;
        }
        Ok(resolution)
    }

    /// The selected features' extent, else the active `restrict_region`
    /// constraint's region, else a question: never the whole view.
    fn resolve_region(&self, phrase: &str) -> Result<ReferenceResolution, SessionError> {
        let document = self.document_id().to_string();
        let revision = self.project.revision;
        let pairs = self
            .context
            .host
            .as_ref()
            .map(|h| h.selected_feature_ids.clone())
            .unwrap_or_default();
        let mut by_layer: BTreeMap<String, Vec<i64>> = BTreeMap::new();
        for (l, f) in pairs {
            if layer_exists(&self.project, &l) {
                by_layer.entry(l).or_default().push(f);
            }
        }
        let mut extent = None;
        for (layer, ids) in &by_layer {
            if let Some(b) = self.features_extent(layer, ids)? {
                extent = Some(union(extent, b));
            }
        }
        if let Some(region) = extent {
            let single = by_layer.len() == 1;
            let (layer, ids) = by_layer.into_iter().next().expect("a selected layer");
            return Ok(ReferenceResolution::Resolved {
                target: ReferenceTarget {
                    kind: RefKind::Region,
                    document_id: document,
                    revision,
                    layer_revision: if single {
                        self.layer_revision(&layer).ok()
                    } else {
                        None
                    },
                    name: if single {
                        layer_name(&self.project, &layer)
                    } else {
                        None
                    },
                    layer_id: single.then_some(layer),
                    feature_ids: if single { ids } else { Vec::new() },
                    region: Some(region),
                    label: Some("the selected features".into()),
                },
            });
        }
        let constraint = self
            .context
            .constraints
            .iter()
            .rev()
            .find(|c| c.kind == ConstraintKind::RestrictRegion && c.is_live(revision));
        if let Some(c) = constraint
            && let Some(region) = c.region()
        {
            return Ok(ReferenceResolution::Resolved {
                target: ReferenceTarget {
                    kind: RefKind::Region,
                    document_id: document,
                    revision,
                    layer_id: None,
                    layer_revision: None,
                    feature_ids: Vec::new(),
                    region: Some(region),
                    name: None,
                    label: Some(c.text.clone()),
                },
            });
        }
        Ok(ReferenceResolution::Unresolved {
            field: "region".into(),
            question: format!(
                "Which area do you mean by \"{phrase}\"? Select its features in the attribute table, or tell me the region to restrict to."
            ),
        })
    }

    /// The constraints, as added (inactive ones included).
    pub fn constraints(&self) -> &[ConstraintRecord] {
        &self.context.constraints
    }

    /// Why `record` cannot be stored, as a pointer into it.
    pub(crate) fn constraint_problem(&self, record: &ConstraintRecord) -> Option<RecordProblem> {
        let document = self.document_id().to_string();
        if record.scope.document_id != document {
            return Some(RecordProblem {
                path: "/scope/document_id",
                code: "missing_target",
                message: format!(
                    "the constraint is for document {}; this is document {document}",
                    record.scope.document_id
                ),
            });
        }
        if record.text.trim().is_empty() {
            return Some(RecordProblem {
                path: "/text",
                code: "range",
                message: "a constraint keeps the user's wording; text is empty".into(),
            });
        }
        for id in &record.scope.layer_ids {
            if !layer_exists(&self.project, id) {
                return Some(RecordProblem {
                    path: "/scope/layer_ids",
                    code: "missing_target",
                    message: format!("no layer has the id {id}"),
                });
            }
        }
        if let Some(region) = record.region()
            && (![region.min_x, region.min_y, region.max_x, region.max_y]
                .iter()
                .all(|v| v.is_finite())
                || region.min_x > region.max_x
                || region.min_y > region.max_y)
        {
            return Some(RecordProblem {
                path: "/scope/region",
                code: "range",
                message: "a region needs finite ordered bounds".into(),
            });
        }
        let value_problem = |message: &str| {
            Some(RecordProblem {
                path: "/value",
                code: "type",
                message: message.into(),
            })
        };
        match record.kind {
            ConstraintKind::PinArtwork
                if !record
                    .value
                    .as_ref()
                    .and_then(Value::as_array)
                    .is_some_and(|ids| {
                        (1..=128).contains(&ids.len())
                            && ids.iter().all(|id| {
                                id.as_str()
                                    .is_some_and(|id| id.parse::<carto_core::art::ArtId>().is_ok())
                            })
                    }) =>
            {
                value_problem("pin_artwork needs one to 128 artwork IDs in value")
            }
            ConstraintKind::RestrictRegion if record.region().is_none() => {
                value_problem("restrict_region needs a region: value or scope.region as a bbox")
            }
            ConstraintKind::Units
                if !record
                    .value
                    .as_ref()
                    .is_some_and(|v| v.get("unit").is_some_and(Value::is_string)) =>
            {
                value_problem("units needs value {\"unit\": \"metres\"}")
            }
            ConstraintKind::MaintainPalette
                if !record.value.as_ref().is_some_and(|v| {
                    v.as_array().is_some_and(|a| {
                        !a.is_empty()
                            && a.iter().all(|c| {
                                c.as_str()
                                    .is_some_and(|s| carto_core::Color::from_hex(s).is_ok())
                            })
                    })
                }) =>
            {
                value_problem("maintain_palette needs value [\"#rrggbb\", …]")
            }
            _ => None,
        }
    }

    /// Store a user constraint: an empty id gets a new UUID, a zero
    /// `stated_at_revision` the current revision. Commits nothing.
    pub fn add_constraint(
        &mut self,
        mut record: ConstraintRecord,
    ) -> Result<ConstraintRecord, SessionError> {
        if let Some(p) = self.constraint_problem(&record) {
            return Err(p.into());
        }
        record.region_crs = record.region().map(|_| self.project.crs.to_auth_string());
        if record.id.is_empty() {
            record.id = uuid::Uuid::new_v4().to_string();
        } else if self.context.constraints.iter().any(|c| c.id == record.id) {
            return Err(SessionError::Other(format!(
                "a constraint with the id {} exists; agent.constraint.set changes it",
                record.id
            )));
        }
        if record.provenance.stated_at_revision == 0 {
            record.provenance.stated_at_revision = self.project.revision;
        }
        if record.kind == ConstraintKind::RestrictRegion && record.scope.region.is_none() {
            record.scope.region = record.region();
        }
        let mut prepared = self.context.clone();
        prepared.constraints.push(record.clone());
        prepared.remember_names(&self.project);
        let displaced =
            self.publish_agent_state(|session| std::mem::replace(&mut session.context, prepared))?;
        drop(displaced);
        Ok(record)
    }

    /// Constraint `id` with `patch` applied, unchecked; `None` when no
    /// constraint has the id.
    pub(crate) fn patched_constraint(
        &self,
        id: &str,
        patch: &ConstraintPatch,
    ) -> Option<ConstraintRecord> {
        let mut record = self
            .context
            .constraints
            .iter()
            .find(|c| c.id == id)?
            .clone();
        if let Some(text) = &patch.text {
            record.text = text.clone();
        }
        if let Some(value) = &patch.value {
            record.value = Some(value.clone());
            if record.kind == ConstraintKind::RestrictRegion && patch.scope.is_none() {
                record.scope.region = serde_json::from_value(value.clone()).ok();
            }
        }
        if let Some(scope) = &patch.scope {
            record.scope = scope.clone();
        }
        // Only an explicit regional payload rebinds coordinates. Text, active
        // and expiry changes never bless historical/mismatched coordinates.
        if patch.scope.is_some()
            || (record.kind == ConstraintKind::RestrictRegion && patch.value.is_some())
        {
            record.region_crs = record.region().map(|_| self.project.crs.to_auth_string());
        }
        if let Some(lifetime) = &patch.lifetime {
            record.lifetime = lifetime.clone();
        }
        if let Some(active) = patch.active {
            record.active = active;
        }
        Some(record)
    }

    /// Change a constraint's fields; the result is checked as on add.
    pub fn set_constraint(
        &mut self,
        id: &str,
        patch: ConstraintPatch,
    ) -> Result<ConstraintRecord, SessionError> {
        let (Some(i), Some(record)) = (
            self.context.constraints.iter().position(|c| c.id == id),
            self.patched_constraint(id, &patch),
        ) else {
            return Err(SessionError::Other(format!(
                "no constraint has the id {id}"
            )));
        };
        if let Some(p) = self.constraint_problem(&record) {
            return Err(p.into());
        }
        let mut prepared = self.context.clone();
        prepared.constraints[i] = record.clone();
        prepared.remember_names(&self.project);
        let displaced =
            self.publish_agent_state(|session| std::mem::replace(&mut session.context, prepared))?;
        drop(displaced);
        Ok(record)
    }

    /// Remove a constraint; `false` when no constraint has the id.
    pub fn remove_constraint(&mut self, id: &str) -> Result<bool, SessionError> {
        let before = self.context.constraints.len();
        let mut prepared = self.context.clone();
        prepared.constraints.retain(|c| c.id != id);
        let changed = prepared.constraints.len() != before;
        if changed {
            let displaced = self
                .publish_agent_state(|session| std::mem::replace(&mut session.context, prepared))?;
            drop(displaced);
        }
        Ok(changed)
    }

    /// Replace every constraint (the runtime restoring them on reopen):
    /// records of another document are dropped, empty ids assigned, and
    /// scope layers that no longer exist marked stale.
    pub fn replace_constraints(&mut self, records: Vec<ConstraintRecord>) {
        let document = self.document_id().to_string();
        self.context.constraints = records
            .into_iter()
            .filter(|r| r.scope.document_id == document)
            .map(|mut r| {
                if r.id.is_empty() {
                    r.id = uuid::Uuid::new_v4().to_string();
                }
                r
            })
            .collect();
        let revision = self.project.revision;
        self.context.mark_removed(&self.project, revision);
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::{
        Bbox, FrameSpec, HostContext, PageSpec, RectSpec, ScaleBarSpec, Session, TextRangeRef,
        TextSpec,
    };

    /// A session with one page and two named rectangles; their ids.
    fn page_with_two_rects() -> (Session, Vec<String>) {
        let mut s = Session::new("Art selection");
        let page = s
            .add_page(PageSpec {
                name: None,
                size_pt: [595.0, 842.0],
                margins_pt: None,
                bleed_pt: None,
                index: None,
            })
            .unwrap();
        let ids = ["Frame", "Panel"]
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let spec: RectSpec = serde_json::from_value(json!({
                    "name": name, "at_pt": [50.0 + 100.0 * i as f64, 50.0],
                    "size_pt": [80.0, 40.0], "fill": "#808080",
                }))
                .unwrap();
                s.add_rect(&page.id.to_string(), spec)
                    .unwrap()
                    .node
                    .id
                    .to_string()
            })
            .collect();
        s.take_change_events();
        (s, ids)
    }

    fn context(s: &Session, art: &[String]) -> HostContext {
        HostContext {
            document_id: s.document_id().to_string(),
            revision: s.revision(),
            selected_layer_ids: Vec::new(),
            selected_feature_ids: Vec::new(),
            selected_label_ids: Vec::new(),
            selected_art_ids: art.to_vec(),
            active_page_id: None,
            selected_text_range: None,
            view_extent: Bbox::new(0.0, 0.0, 1.0, 1.0),
            canvas_size: (800, 600),
        }
    }

    /// #849: the Layout canvas's selection round-trips as `selected_art_ids`,
    /// and a context without the key (an older host, an eval turn) reads as
    /// no artwork selected.
    #[test]
    fn host_context_round_trips_selected_art_ids() {
        let (mut s, ids) = page_with_two_rects();
        let ctx = context(&s, &ids);
        let text = serde_json::to_string(&ctx).unwrap();
        assert!(text.contains("\"selected_art_ids\""), "{text}");
        let none = serde_json::to_string(&context(&s, &[])).unwrap();
        assert!(!none.contains("selected_art_ids"), "{none}");
        assert_eq!(serde_json::from_str::<HostContext>(&text).unwrap(), ctx);
        s.set_host_context(ctx.clone()).unwrap();
        assert_eq!(s.host_context(), Some(&ctx));

        let mut older = serde_json::to_value(&ctx).unwrap();
        older.as_object_mut().unwrap().remove("selected_art_ids");
        let read: HostContext = serde_json::from_value(older).unwrap();
        assert!(read.selected_art_ids.is_empty());
        // Unknown keys are still refused.
        let mut extra = serde_json::to_value(&ctx).unwrap();
        extra["selected_art"] = json!([]);
        assert!(serde_json::from_value::<HostContext>(extra).is_err());
    }

    /// A removed node leaves the selection when the change is drained, and
    /// an id that names no node is dropped on push.
    #[test]
    fn removed_art_leaves_the_host_selection() {
        let (mut s, ids) = page_with_two_rects();
        let mut pushed = ids.clone();
        pushed.push(carto_core::art::ArtId::new().to_string());
        pushed.push("not-an-id".into());
        s.set_host_context(context(&s, &pushed)).unwrap();
        assert_eq!(s.host_context().unwrap().selected_art_ids, ids);

        s.remove_art(&[ids[0].as_str()]).unwrap();
        s.take_change_events();
        assert_eq!(
            s.host_context().unwrap().selected_art_ids,
            vec![ids[1].clone()]
        );
        // No stale entry: page artwork is not a layer reference.
        assert!(s.stale_selection().is_empty());
    }

    /// The card names the selected artwork beside the labels line.
    #[test]
    fn card_lists_selected_art() {
        let (mut s, ids) = page_with_two_rects();
        s.set_host_context(context(&s, &[])).unwrap();
        let text = s.project_card(crate::DEFAULT_CARD_CHARS).text;
        assert!(text.contains("labels: none\nart: none"), "{text}");

        s.set_host_context(context(&s, &ids)).unwrap();
        let text = s.project_card(crate::DEFAULT_CARD_CHARS).text;
        let line = format!("art: Frame ({}), Panel ({})", ids[0], ids[1]);
        assert!(text.contains(&line), "{line:?} missing:\n{text}");
    }

    /// #911: a page holding a title text, a frame with a scale bar, a
    /// group holding a panel and a locked stamp; their ids.
    struct Layout {
        s: Session,
        page: String,
        title: String,
        frame: String,
        bar: String,
        group: String,
        panel: String,
        stamp: String,
    }

    fn layout() -> Layout {
        let mut s = Session::new("Layout context");
        let page = s
            .add_page(PageSpec {
                name: Some("Poster".into()),
                size_pt: [842.0, 595.0],
                margins_pt: Some([20.0, 20.0, 20.0, 20.0]),
                bleed_pt: None,
                index: None,
            })
            .unwrap()
            .id
            .to_string();
        let rect = |s: &mut Session, name: &str, x: f64| -> String {
            let spec: RectSpec = serde_json::from_value(json!({
                "name": name, "at_pt": [x, 500.0], "size_pt": [40.0, 30.0], "fill": "#808080",
            }))
            .unwrap();
            s.add_rect(&page, spec).unwrap().node.id.to_string()
        };
        let title: TextSpec = serde_json::from_value(json!({
            "name": "Title", "at_pt": [40.0, 60.0], "content": "Larkspur Range",
            "font": {"family": "Helvetica", "size_pt": 24.0},
        }))
        .unwrap();
        let title = s.add_text(&page, title).unwrap().node.id.to_string();
        let frame: FrameSpec = serde_json::from_value(json!({
            "name": "Main map", "at_pt": [40.0, 100.0], "size_pt": [400.0, 300.0],
            "center": [0.0, 0.0], "scale_denominator": 25000.0,
        }))
        .unwrap();
        let frame = s.add_frame(&page, frame).unwrap().node.id.to_string();
        let bar: ScaleBarSpec = serde_json::from_value(json!({
            "name": "Scale", "frame": frame, "at_pt": [40.0, 420.0],
        }))
        .unwrap();
        let bar = s
            .add_scale_bar(&page, bar)
            .unwrap()
            .record
            .node
            .id
            .to_string();
        let panel = rect(&mut s, "Panel", 500.0);
        let group = s
            .art_group(std::slice::from_ref(&panel), Some("Panel group"))
            .unwrap()
            .node
            .id
            .to_string();
        let stamp = rect(&mut s, "Stamp", 600.0);
        s.set_art_locked(&stamp, true).unwrap();
        s.take_change_events();
        Layout {
            s,
            page,
            title,
            frame,
            bar,
            group,
            panel,
            stamp,
        }
    }

    fn layout_context(
        s: &Session,
        art: &[&String],
        page: Option<&str>,
        range: Option<(&str, usize, usize)>,
    ) -> HostContext {
        HostContext {
            active_page_id: page.map(str::to_string),
            selected_text_range: range.map(|(art_id, start, end)| TextRangeRef {
                art_id: art_id.to_string(),
                start,
                end,
            }),
            ..context(s, &art.iter().map(|a| (*a).clone()).collect::<Vec<_>>())
        }
    }

    /// A document without pages prints its snapshot and card exactly as
    /// before #911: no page, frames or art keys, no page section.
    #[test]
    fn a_page_less_card_is_byte_identical() {
        let mut s = Session::new("No pages");
        s.set_host_context(context(&s, &[])).unwrap();
        let snap = s.context_snapshot();
        let value = serde_json::to_value(&snap).unwrap();
        for key in ["page", "frames"] {
            assert!(value.get(key).is_none(), "{key} in {value}");
        }
        assert!(value["selection"].get("art").is_none(), "{value}");
        for key in ["active_page_id", "selected_text_range", "selected_art_ids"] {
            assert!(value["host"].get(key).is_none(), "{key} in {value}");
        }
        let card = s.project_card(crate::DEFAULT_CARD_CHARS);
        let expected = format!(
            "# Document No pages ({}) revision {} crs {}\n## View\nextent {}; canvas 800x600 pt; scale 1:{}\n\
             ## Selection\nlayers: none\nfeatures: none\nlabels: none\nart: none\n## Locks (0)\n\
             ## Constraints (0)\n## Pending approvals (0)\n## Warnings (0)\n## Jobs (0 running)\n## Layers (0)",
            snap.document_id,
            snap.revision,
            snap.crs,
            super::bbox_text(&snap.view.extent),
            snap.view.scale_denominator.unwrap().round(),
        );
        assert_eq!(card.text, expected);
        assert!(card.omitted.is_empty());
    }

    /// The selection card names the text by id with its range and content,
    /// the frame and the bar with the frame's scale, and the inherited
    /// lock; the page card is the active page.
    #[test]
    fn card_names_the_selected_text_range_and_frame_scale() {
        let mut l = layout();
        l.s.set_art_locked(&l.group, true).unwrap();
        l.s.take_change_events();
        let ctx = layout_context(
            &l.s,
            &[&l.title, &l.frame, &l.bar, &l.panel, &l.stamp],
            Some(&l.page),
            Some((&l.title, 0, 8)),
        );
        l.s.set_host_context(ctx).unwrap();
        let snap = l.s.context_snapshot();
        let page = snap.page.as_ref().unwrap();
        assert_eq!((page.id.as_str(), page.active), (l.page.as_str(), true));
        assert_eq!((page.index, page.page_count, page.item_count), (0, 1, 5));
        let title = &snap.selection.art[0];
        assert_eq!(
            (title.id.as_str(), title.kind.as_str()),
            (l.title.as_str(), "text")
        );
        assert_eq!(title.selected_text.as_deref(), Some("Larkspur"));
        assert_eq!(title.content_chars, Some(14));
        let panel = &snap.selection.art[3];
        assert!(panel.locked);
        assert_eq!(panel.lock_holder_id.as_deref(), Some(l.group.as_str()));
        assert_eq!(panel.parent_id.as_deref(), Some(l.group.as_str()));
        let stamp = &snap.selection.art[4];
        assert!(stamp.locked && stamp.lock_holder_id.is_none());
        assert_eq!(snap.frames.len(), 1);
        assert_eq!(snap.frames[0].links[0].id, l.bar);
        assert_eq!(snap.frames[0].scale_denominator, 25000.0);

        let text = l.s.project_card(crate::DEFAULT_CARD_CHARS).text;
        for line in [
            format!(
                "## Page\nactive page Poster ({}) 1 of 1; 842x595 pt; margins [20, 20, 20, 20] pt; bleed 0 pt; 5 items",
                l.page
            ),
            "selected art (5):".to_string(),
            format!(
                "- text Title ({}), text range 0..8 \"Larkspur\", content \"Larkspur Range\"",
                l.title
            ),
            format!("- map frame Main map ({}), scale 1:25000", l.frame),
            format!(
                "- scale bar Scale ({}), measures Main map ({}) scale 1:25000",
                l.bar, l.frame
            ),
            format!(
                "- rectangle Panel ({}), locked by group Panel group ({})",
                l.panel, l.group
            ),
            format!("- rectangle Stamp ({}), locked", l.stamp),
            format!(
                "frames (1):\n- Main map ({}) scale 1:25000, EPSG:3857; scale bar Scale ({})",
                l.frame, l.bar
            ),
        ] {
            assert!(text.contains(&line), "{line:?} missing:\n{text}");
        }
        // Without an active page the selection's page is shown, not active.
        let ctx = layout_context(&l.s, &[&l.title], None, None);
        l.s.set_host_context(ctx).unwrap();
        let text = l.s.project_card(crate::DEFAULT_CARD_CHARS).text;
        assert!(text.contains("\npage Poster ("), "{text}");
        assert!(!text.contains("text range"), "{text}");
    }

    /// A fit-extent frame's card carries the scale the fit resolves to,
    /// as `art.frame.get` does.
    #[test]
    fn the_frame_card_resolves_a_fit_extent_scale() {
        let mut l = layout();
        let patch: crate::FramePatch =
            serde_json::from_value(json!({"fit_extent": [0.0, 0.0, 200000.0, 100000.0]})).unwrap();
        l.s.set_frame(&l.frame, patch).unwrap();
        l.s.take_change_events();
        let resolved = l.s.frame_get(&l.frame).unwrap();
        assert_eq!(resolved.scale_policy, crate::FrameScalePolicy::FitExtent);
        let snap = l.s.context_snapshot();
        let card = &snap.frames[0];
        assert_eq!(card.scale_policy, crate::FrameScalePolicy::FitExtent);
        assert_eq!(card.scale_denominator, resolved.scale_denominator);
        assert_eq!(card.extent, resolved.extent);
        assert_ne!(card.scale_denominator, 25000.0);
        let text = l.s.project_card(crate::DEFAULT_CARD_CHARS).text;
        let line = format!(
            "- Main map ({}) scale 1:{} (fit extent), EPSG:3857",
            l.frame,
            resolved.scale_denominator.round()
        );
        assert!(text.contains(&line), "{line:?} missing:\n{text}");
    }

    /// A reversed range, one past its text's end or in a node that is not
    /// a text is refused on push; one whose node goes, or an active page
    /// that goes, is dropped when the change is drained, as an ungrouped
    /// group leaves the selection.
    #[test]
    fn a_text_range_is_validated_on_push_and_pruned_after() {
        let mut l = layout();
        for (art, start, end) in [(&l.title, 5, 2), (&l.title, 0, 15), (&l.panel, 0, 1)] {
            let ctx = layout_context(&l.s, &[art], None, Some((art, start, end)));
            let Err(crate::SessionError::Validation(problems)) = l.s.set_host_context(ctx) else {
                panic!("{start}..{end} in {art} was accepted");
            };
            assert_eq!(problems[0].path, "/context/selected_text_range");
        }
        assert!(l.s.host_context().is_none(), "a refused push keeps nothing");
        // The whole content is a range; a missing node's range is dropped.
        let missing = carto_core::art::ArtId::new().to_string();
        let ctx = layout_context(&l.s, &[&l.title], Some(&l.page), Some((&missing, 0, 1)));
        l.s.set_host_context(ctx).unwrap();
        assert!(l.s.host_context().unwrap().selected_text_range.is_none());
        let ctx = layout_context(
            &l.s,
            &[&l.title, &l.group],
            Some(&l.page),
            Some((&l.title, 0, 14)),
        );
        l.s.set_host_context(ctx.clone()).unwrap();
        assert_eq!(l.s.host_context(), Some(&ctx));

        // Ungrouping removes the group node: it leaves the selection.
        l.s.art_ungroup(&l.group).unwrap();
        l.s.take_change_events();
        let host = l.s.host_context().unwrap();
        assert_eq!(host.selected_art_ids, vec![l.title.clone()]);
        assert!(host.selected_text_range.is_some());
        // A shorter text no longer holds the range: it is dropped.
        let patch: crate::TextPatch = serde_json::from_value(json!({"content": "Lark"})).unwrap();
        l.s.set_text(&l.title, patch).unwrap();
        l.s.take_change_events();
        assert!(l.s.host_context().unwrap().selected_text_range.is_none());
        // Removing the text and then the page drops both.
        let ctx = layout_context(&l.s, &[&l.title], Some(&l.page), Some((&l.title, 1, 3)));
        l.s.set_host_context(ctx).unwrap();
        l.s.remove_art(&[l.title.as_str()]).unwrap();
        l.s.take_change_events();
        let host = l.s.host_context().unwrap();
        assert!(host.selected_art_ids.is_empty() && host.selected_text_range.is_none());
        assert_eq!(host.active_page_id.as_deref(), Some(l.page.as_str()));
        l.s.set_art_locked(&l.stamp, false).unwrap();
        l.s.remove_page(&l.page).unwrap();
        l.s.take_change_events();
        assert!(l.s.host_context().unwrap().active_page_id.is_none());
        assert!(l.s.context_snapshot().page.is_none());
    }

    /// More selected items than the card lists are paged, and recorded as
    /// omitted with the call that pages them.
    #[test]
    fn the_card_caps_selected_art_and_pages_the_rest() {
        let mut l = layout();
        let mut ids = Vec::new();
        for i in 0..crate::MAX_CARD_ART + 3 {
            let spec: RectSpec = serde_json::from_value(json!({
                "name": format!("Box {i}"), "at_pt": [10.0, 10.0], "size_pt": [5.0, 5.0],
            }))
            .unwrap();
            ids.push(l.s.add_rect(&l.page, spec).unwrap().node.id.to_string());
        }
        l.s.take_change_events();
        let refs: Vec<&String> = ids.iter().collect();
        let ctx = layout_context(&l.s, &refs, Some(&l.page), None);
        l.s.set_host_context(ctx).unwrap();
        let card = l.s.project_card(super::MAX_CARD_CHARS);
        let next = format!(
            "agent.context.list section=art page_id={} page=2 page_size={}",
            l.page,
            crate::MAX_CARD_ART
        );
        assert!(
            card.text.contains(&format!("... 3 more: {next}")),
            "{}",
            card.text
        );
        let omitted = card.omitted.iter().find(|o| o.section == "art").unwrap();
        assert_eq!(
            (omitted.shown, omitted.total),
            (crate::MAX_CARD_ART, ids.len())
        );
        assert_eq!(omitted.next, next);
        assert!(card.text.contains(&format!("Box 11 ({})", ids[11])));
        assert!(
            !card
                .text
                .contains(&format!("- rectangle Box 12 ({})", ids[12]))
        );
        let page =
            l.s.context_page(crate::ContextPageQuery {
                section: crate::ContextSection::Art,
                layer_id: None,
                page_id: Some(l.page.clone()),
                page: 2,
                page_size: crate::MAX_CARD_ART as u32,
            })
            .unwrap();
        let paged: Vec<&str> = page
            .items
            .iter()
            .map(|i| i["id"].as_str().unwrap())
            .collect();
        assert_eq!(
            paged,
            ids[crate::MAX_CARD_ART..]
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>()
        );
    }
}
