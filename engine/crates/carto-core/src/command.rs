//! Command/undo system. Every mutation of a [`Project`] goes through a
//! [`Command`] so the UI, the agent and the CLI share one undo stack.
//!
//! Grouping is closure-scoped: [`History::transaction`] records the commands
//! its closure executes as one undo step, or reverts them all when it
//! fails, and never joins another transaction (one cannot be open: the
//! closure gets the history and the project, never the session, and
//! nothing else opens one). The callers that rely on that grouping, and
//! whose single step the app mirrors with one `registerEngineUndo` per
//! engine call, are `Session::set_crs` (CRS and view), the imports
//! (`import_vector`, `import_prepared_raster`, terrain and tile layers:
//! the layer and its first view), `Session::remove_layers`, terrain edits
//! and preset renames, and derived-terrain publication (`PublishDerived`).
//! An agent's commits are short revision-checked change-sets (#44), not one
//! transaction held open across a turn: each committed change-set is one
//! [`History::transaction_for`] labelled for the Undo menu and tagged with
//! its operation id, prepared and checked before the transaction opens, so
//! no transaction spans inference or a user wait.
//!
//! Every commit point (a non-empty transaction, a command executed on its
//! own, an undo, a redo) bumps [`Project::revision`] by one, records which
//! layers and document facets it changed ([`Command::changes`]) and logs a
//! [`Committed`] entry the session turns into change events (#496). A no-op,
//! a read, a failed transaction and a rejected command change nothing.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::display_list::BlendMode;
use crate::project::{LabelOverride, Layer, LayerId, LayerKind, Project, View};
use crate::style::{RasterStyle, VectorStyle};

mod writes;
pub use writes::{WRITE_JOURNAL_LIMIT, WriteTarget};
mod control;
pub use control::{CommitControl, CommitPermit, RevisionClock, RevisionVersion};
mod native;
pub use native::{HistoryOrigin, NativeEditLease, NativeHistoryControl, NativeHistoryReceipt};
#[cfg(test)]
mod cancel_tests;
#[cfg(test)]
mod group_add_tests;
#[cfg(test)]
mod provenance_tests;

#[derive(Debug, Error)]
pub enum CommandError {
    #[error("agent commit cancelled")]
    Cancelled,
    #[error("native editing is active; retry after the native Undo group closes")]
    NativeEditActive,
    #[error("native document was closed or replaced")]
    NativeDocumentReplaced,
    #[error("layer not found: {0}")]
    LayerNotFound(LayerId),
    #[error("{0}")]
    Other(String),
}

/// What part of a layer or of the document a commit changed.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum ChangeFacet {
    /// The layer tree: a layer's existence, position, name, visibility,
    /// opacity, blend mode, lock or scale range.
    Tree,
    Style,
    /// Label overrides.
    Labels,
    /// A terrain layer's document.
    Terrain,
    /// The rows or columns a layer reads from the database.
    Data,
    /// The committed view.
    View,
    /// Document-wide state: the CRS, terrain presets, the identity.
    Document,
    /// A page's existence, setup or artwork (#837).
    Page,
}

impl ChangeFacet {
    pub const ALL: [ChangeFacet; 8] = [
        ChangeFacet::Tree,
        ChangeFacet::Style,
        ChangeFacet::Labels,
        ChangeFacet::Terrain,
        ChangeFacet::Data,
        ChangeFacet::View,
        ChangeFacet::Document,
        ChangeFacet::Page,
    ];
}

/// The layers and document facets a command (or a commit) changed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeSet {
    pub layers: BTreeMap<LayerId, BTreeSet<ChangeFacet>>,
    pub document: BTreeSet<ChangeFacet>,
}

impl ChangeSet {
    /// One facet of one layer.
    pub fn layer(id: LayerId, facet: ChangeFacet) -> Self {
        let mut set = Self::default();
        set.add_layer(id, facet);
        set
    }

    /// One document facet.
    pub fn document(facet: ChangeFacet) -> Self {
        let mut set = Self::default();
        set.document.insert(facet);
        set
    }

    /// Every document facet: the conservative answer of a command that
    /// does not say what it changed. Consumers treat it as "anything may
    /// have changed".
    pub fn whole_document() -> Self {
        ChangeSet {
            layers: BTreeMap::new(),
            document: ChangeFacet::ALL.into_iter().collect(),
        }
    }

    pub fn add_layer(&mut self, id: LayerId, facet: ChangeFacet) {
        self.layers.entry(id).or_default().insert(facet);
    }

    /// `layer` and every layer inside it.
    pub fn add_layer_tree(&mut self, layer: &Layer, facet: ChangeFacet) {
        self.add_layer(layer.id, facet);
        if let Some(children) = layer.children() {
            for child in children {
                self.add_layer_tree(child, facet);
            }
        }
    }

    /// The [`Tree`](ChangeFacet::Tree) facet of each group in `parents`
    /// (`None`, the top level, is no layer). A command that moves layers
    /// into or out of a group changes that group's contents, so a check of
    /// the group's revision sees it. Only the direct parent is marked, not
    /// the groups above it, and siblings whose index shifts are not marked
    /// (nothing of theirs changed): a check that covers a whole subtree
    /// checks each layer in it, or the document revision.
    pub fn add_parents(&mut self, parents: impl IntoIterator<Item = Option<LayerId>>) {
        for parent in parents.into_iter().flatten() {
            self.add_layer(parent, ChangeFacet::Tree);
        }
    }

    pub fn merge(&mut self, other: ChangeSet) {
        for (id, facets) in other.layers {
            self.layers.entry(id).or_default().extend(facets);
        }
        self.document.extend(other.document);
    }

    pub fn is_empty(&self) -> bool {
        self.layers.is_empty() && self.document.is_empty()
    }
}

pub trait Command: std::fmt::Debug + Send {
    /// Actual atomic writes, retained for Apply/Undo/Redo even for net-zero groups.
    /// Unknown commands conservatively cover the facets they report.
    fn write_targets(&self) -> Vec<WriteTarget> {
        WriteTarget::from_changes(&self.changes())
    }

    fn label(&self) -> String;
    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError>;
    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError>;
    /// Whether the command changes the project database (a table's columns
    /// or values) rather than only the [`Project`]: a renderer that caches
    /// what it read must read again after it runs, is undone or is redone
    /// ([`History::last_touched_data`]).
    fn touches_data(&self) -> bool {
        false
    }
    /// What the command changed, asked once right after a successful
    /// [`apply`](Self::apply); undo and redo of it report the same set. The
    /// default is the whole document, a conservative fallback for commands
    /// that do not say.
    fn changes(&self) -> ChangeSet {
        ChangeSet::whole_document()
    }
}

/// How a commit came about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CommitKind {
    Apply,
    Undo,
    Redo,
}

/// Actual history movement, for native Undo adapters. An integrity revision is
/// not automatically a newly-added undo step. This metadata is never a Command.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum HistoryStackChange {
    Added,
    Undone,
    Redone,
    RemovedUndo,
    RemovedRedo,
    #[default]
    Unchanged,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct HistoryStackEffect {
    pub change: HistoryStackChange,
    pub step_id: Option<uuid::Uuid>,
    pub undo_depth: usize,
    pub redo_depth: usize,
    pub integrity_failure: bool,
}

/// One commit: the project revision it produced and what it changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Committed {
    pub kind: CommitKind,
    pub label: String,
    pub revision: u64,
    pub changes: ChangeSet,
    /// The agent operation the commit belongs to
    /// ([`History::transaction_for`]); `None` for a manual edit. Undo and
    /// redo of a tagged transaction carry its id.
    pub operation_id: Option<String>,
    /// Prepared before final admission, reflecting the actual resulting stacks.
    pub history: HistoryStackEffect,
}

/// Variable-sized metadata and container growth are prepared before final Stop
/// admission. Publishing moves pointers and scalars; displaced owners drop later.
/// Prepared commandless commit metadata. The host prepares this outside its
/// lifecycle gate and publishes only owned metadata moves in the final section.
pub struct PreparedExternalChange(PreparedCommit);

#[derive(Debug, Clone)]
struct WriteCommit {
    revision: u64,
    writes: Vec<WriteTarget>,
    step_id: Option<uuid::Uuid>,
}

struct PreparedCommit {
    schema_version: u32,
    record: Committed,
    layer_revisions: BTreeMap<LayerId, u64>,
    native: Arc<native::PreparedNativeReceipt>,
    write_journal: VecDeque<WriteCommit>,
}

/// Displaced metadata owners. Keep this alive until the caller's publication
/// gate is released; its variable-sized contents are never destroyed in a gate.
pub struct RetiredHistoryMetadata {
    _layer_revisions: BTreeMap<LayerId, u64>,
    _write_journal: VecDeque<WriteCommit>,
}

#[derive(Debug)]
struct Transaction {
    id: uuid::Uuid,
    label: String,
    operation_id: Option<String>,
    commands: Vec<Box<dyn Command>>,
    /// The union of the commands' [`Command::changes`].
    changes: ChangeSet,
    writes: Vec<WriteTarget>,
}

impl Transaction {
    fn new(label: String, operation_id: Option<String>) -> Self {
        Transaction {
            id: uuid::Uuid::new_v4(),
            label,
            operation_id,
            commands: Vec::new(),
            changes: ChangeSet::default(),
            writes: Vec::new(),
        }
    }

    /// Validate the resulting page graph before publication. Transactions that
    /// only alter unrelated facets cannot change page links.
    fn validate_page_links(&self, project: &Project) -> Result<(), CommandError> {
        if self.changes.document.contains(&ChangeFacet::Page) {
            crate::art::page_links::validate_references(&project.pages)
                .map_err(CommandError::Other)?;
        }
        Ok(())
    }

    fn push(&mut self, cmd: Box<dyn Command>) {
        self.changes.merge(cmd.changes());
        self.writes.extend(cmd.write_targets());
        self.commands.push(cmd);
    }
}

#[derive(Debug, Default)]
pub struct History {
    undo: Vec<Transaction>,
    redo: Vec<Transaction>,
    open: Option<Transaction>,
    /// See [`last_touched_data`](Self::last_touched_data).
    touched_data: bool,
    /// The project revision when this history started: what an untouched
    /// layer reports.
    revision_baseline: u64,
    /// The revision of the last commit that touched each layer.
    layer_revisions: BTreeMap<LayerId, u64>,
    /// Commits not yet taken by [`take_committed`](Self::take_committed).
    committed: Vec<Committed>,
    write_journal: VecDeque<WriteCommit>,
    /// Installed only for one host-bound agent invocation. Native and CLI edits
    /// keep ordinary history behavior; this is never serialized into a project.
    commit_control: Option<CommitControl>,
    revision_clock: RevisionClock,
    native_history: NativeHistoryControl,
    origin: HistoryOrigin,
}

/// Data publication must be described by at least one model command. A job
/// may additionally own a cancellation gate independent of the Agent run.
#[derive(Clone, Copy)]
enum PublicationMode<'a> {
    Model,
    Data { job: Option<&'a CommitControl> },
}

impl History {
    /// Retain only native caller-group exclusion across a host document
    /// replacement. Receipt queues and Undo identities remain this History's.
    pub fn inherit_native_ordering(&mut self, previous: &NativeHistoryControl) {
        self.native_history = self.native_history.with_ordering_of(previous);
    }
    pub fn native_history_control(&self) -> NativeHistoryControl {
        self.native_history.clone()
    }
    fn native_ordering_origin(&self) -> HistoryOrigin {
        self.commit_control
            .as_ref()
            .map(|control| control.ordering_origin(self.origin))
            .unwrap_or(self.origin)
    }
    pub fn set_origin(&mut self, origin: HistoryOrigin) {
        self.origin = origin;
    }
    pub fn revision_clock(&self) -> RevisionClock {
        self.revision_clock.clone()
    }
    pub fn set_commit_control(&mut self, control: Option<CommitControl>) -> Option<CommitControl> {
        std::mem::replace(&mut self.commit_control, control)
    }

    fn check_commit_control(&self) -> Result<(), CommandError> {
        self.commit_control
            .as_ref()
            .map_or(Ok(()), CommitControl::check)
    }
    pub fn new() -> Self {
        Self::new_at(0)
    }

    /// A history for a project at `revision` (an opened document): its
    /// layers report that revision until a commit touches them.
    pub fn new_at(revision: u64) -> Self {
        History {
            revision_baseline: revision,
            revision_clock: RevisionClock::new(revision),
            ..Self::default()
        }
    }

    /// Start grouping subsequent commands into one undo step.
    fn begin(&mut self, label: impl Into<String>, operation_id: Option<String>) {
        if self.open.is_none() {
            self.open = Some(Transaction::new(label.into(), operation_id));
        }
    }

    /// Close the open transaction, if any. Empty transactions are dropped
    /// and commit nothing.
    fn end_with_publication<R>(
        &mut self,
        project: &mut Project,
        job: Option<&CommitControl>,
        publish: impl FnOnce() -> R,
    ) -> Result<R, CommandError> {
        if let Some(t) = &self.open {
            t.validate_page_links(project)?;
        }
        let record = self
            .open
            .as_ref()
            .filter(|t| !t.commands.is_empty())
            .map(|t| self.commit_record(project, CommitKind::Apply, t, false));
        let writes = self
            .open
            .as_ref()
            .map(|t| t.writes.clone())
            .unwrap_or_default();
        let prepared =
            record.map(|record| self.prepare_record_with_writes(project, record, writes));
        let control = self.commit_control.clone();
        let native_control = self.native_history.clone();
        let mut native = native_control.admit(self.native_ordering_origin())?;
        let mut permits = CommitControl::admit_publication(control.as_ref(), job)?;
        let published = publish();
        let transaction = self.open.take();
        let mut empty = None;
        let mut displaced_revisions = None;
        let mut discarded = None;
        if let Some(t) = transaction {
            if let Some(prepared) = prepared {
                displaced_revisions = Some(self.publish_record(project, prepared, &mut native));
                for permit in permits.iter_mut().flatten() {
                    permit.published();
                }
                self.undo.push(t);
                discarded = Some(std::mem::take(&mut self.redo));
            } else {
                empty = Some(t);
            }
        }
        drop(permits);
        drop(native);
        // Even an empty transaction can own caller-sized labels. Data redo
        // commands may delete backup tables in Drop. Neither drops under a permit.
        drop((empty, displaced_revisions, discarded));
        Ok(published)
    }

    /// Bump the project revision for one commit of `t`.
    fn commit(&mut self, project: &mut Project, kind: CommitKind, t: &Transaction) {
        // This helper is used only for actual integrity revisions. A failing
        // traverse has already removed its step; a failing Apply adds none.
        let record = self.commit_record(project, kind, t, true);
        let prepared = self.prepare_record_with_writes(project, record, t.writes.clone());
        let native_control = self.native_history.clone();
        let mut native = native_control.integrity_publication();
        let displaced = self.publish_record(project, prepared, &mut native);
        drop(native);
        drop(displaced);
    }

    fn commit_record(
        &self,
        project: &Project,
        kind: CommitKind,
        t: &Transaction,
        integrity_failure: bool,
    ) -> Committed {
        let change = match (kind, integrity_failure) {
            (CommitKind::Apply, false) => HistoryStackChange::Added,
            (CommitKind::Undo, false) => HistoryStackChange::Undone,
            (CommitKind::Redo, false) => HistoryStackChange::Redone,
            (CommitKind::Apply, true) => HistoryStackChange::Unchanged,
            (CommitKind::Undo, true) => HistoryStackChange::RemovedUndo,
            (CommitKind::Redo, true) => HistoryStackChange::RemovedRedo,
        };
        let (undo_depth, redo_depth) = match change {
            HistoryStackChange::Added => (self.undo.len() + 1, 0),
            HistoryStackChange::Undone => (self.undo.len(), self.redo.len() + 1),
            HistoryStackChange::Redone => (self.undo.len() + 1, self.redo.len()),
            HistoryStackChange::Unchanged if integrity_failure => (self.undo.len(), 0),
            _ => (self.undo.len(), self.redo.len()),
        };
        Committed {
            kind,
            label: t.label.clone(),
            revision: project.revision + 1,
            changes: t.changes.clone(),
            operation_id: t.operation_id.clone(),
            history: HistoryStackEffect {
                change,
                step_id: Some(t.id),
                undo_depth,
                redo_depth,
                integrity_failure,
            },
        }
    }

    fn prepare_record(&mut self, project: &Project, record: Committed) -> PreparedCommit {
        let writes = WriteTarget::from_changes(&record.changes);
        self.prepare_record_with_writes(project, record, writes)
    }

    fn prepare_record_with_writes(
        &mut self,
        project: &Project,
        record: Committed,
        writes: Vec<WriteTarget>,
    ) -> PreparedCommit {
        let mut write_journal = self.write_journal.clone();
        write_journal.push_back(WriteCommit {
            revision: record.revision,
            writes: WriteTarget::canonical(writes),
            step_id: record.history.step_id,
        });
        if write_journal.len() > WRITE_JOURNAL_LIMIT {
            write_journal.pop_front();
        }
        let mut layer_revisions = self.layer_revisions.clone();
        for id in record.changes.layers.keys() {
            layer_revisions.insert(*id, record.revision);
        }
        self.committed.reserve(1);
        self.undo.reserve(1);
        self.redo.reserve(1);
        let native = self.native_history.prepare_receipt(&record, self.origin);
        // Work proportional to document size belongs outside the native publication gate.
        let affects_representation =
            |facet: &ChangeFacet| matches!(facet, ChangeFacet::Style | ChangeFacet::Tree);
        let rescan = record.changes.document.contains(&ChangeFacet::Page)
            || record.changes.document.iter().any(affects_representation)
            || record
                .changes
                .layers
                .values()
                .any(|facets| facets.iter().any(affects_representation));
        let schema_version = if rescan {
            project.required_schema_version()
        } else {
            project.schema_version
        };
        PreparedCommit {
            schema_version,
            record,
            layer_revisions,
            native,
            write_journal,
        }
    }

    fn publish_record(
        &mut self,
        project: &mut Project,
        prepared: PreparedCommit,
        native: &mut native::NativePublication<'_>,
    ) -> RetiredHistoryMetadata {
        project.schema_version = prepared.schema_version;
        project.revision = prepared.record.revision;
        let displaced = RetiredHistoryMetadata {
            _layer_revisions: std::mem::replace(
                &mut self.layer_revisions,
                prepared.layer_revisions,
            ),
            _write_journal: std::mem::replace(&mut self.write_journal, prepared.write_journal),
        };
        self.committed.push(prepared.record);
        // This is the actual publication point, before observer delivery. Only
        // two integers move under the revision clock's own tiny metadata lock.
        self.revision_clock.publish(project.revision);
        native.publish(project.document_id, prepared.native);
        displaced
    }

    /// Revert and drop the commands of the open transaction, if any, so a
    /// transaction that failed part way leaves neither the project, its
    /// revision nor the undo stack changed.
    ///
    /// When a revert fails, the commands already applied may have left the
    /// project changed part way. That is then a commit, as an undo that
    /// fails part way is: the revision moves on and the change is logged
    /// with the transaction's change-set, though no undo step is kept.
    fn abort(&mut self, project: &mut Project) -> Result<(), CommandError> {
        self.touched_data = false;
        if let Some(mut t) = self.open.take() {
            self.touched_data = touches_data(&t);
            for cmd in t.commands.iter_mut().rev() {
                if let Err(error) = cmd.revert(project) {
                    self.commit(project, CommitKind::Apply, &t);
                    // The actual state diverged from the saved redo basis.
                    // The unused publication closure has already released its
                    // DataLink slot; destructors run outside any commit permit.
                    self.redo.clear();
                    return Err(error);
                }
            }
        }
        Ok(())
    }

    /// Whether a transaction is open. Only ever true inside the closure of
    /// [`transaction`](Self::transaction); the engine's FFI checks that it
    /// is false between calls.
    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// Run `f` as one undo step labelled `label`: its commands are recorded
    /// together, as one commit, when it succeeds, and reverted and dropped
    /// when it fails, so an error never leaves a transaction open or a
    /// half-applied step on the undo stack, and leaves the revision as it
    /// was unless reverting fails part way, which is a commit as well.
    ///
    /// The error returned is `f`'s; the transaction is closed even when
    /// reverting one of its commands fails.
    ///
    /// # Panics
    ///
    /// When a transaction is already open: transactions do not nest.
    pub fn transaction<T, E: From<CommandError> + std::fmt::Display>(
        &mut self,
        project: &mut Project,
        label: impl Into<String>,
        f: impl FnOnce(&mut History, &mut Project) -> Result<T, E>,
    ) -> Result<T, E> {
        self.transaction_for(project, label, None, f)
    }

    /// [`transaction`](Self::transaction) tagged with the agent operation
    /// it commits: its [`Committed`] entry (and those of its undo and
    /// redo) carry `operation_id`. An agent change-set (#44) is exactly one
    /// of these.
    ///
    /// # Panics
    ///
    /// When a transaction is already open: transactions do not nest.
    pub fn transaction_for<T, E: From<CommandError> + std::fmt::Display>(
        &mut self,
        project: &mut Project,
        label: impl Into<String>,
        operation_id: Option<String>,
        f: impl FnOnce(&mut History, &mut Project) -> Result<T, E>,
    ) -> Result<T, E> {
        self.transaction_with_publication(
            project,
            label,
            operation_id,
            PublicationMode::Model,
            f,
            || (),
        )
        .map(|(value, ())| value)
    }

    /// Publish prepared database/DataLink pointer moves in the exact final
    /// section that records this transaction's project revision, undo and event.
    /// Source I/O, SQL, validation, try_clone and any slot-lock acquisition must
    /// precede this call. `publish` is infallible bounded memory movement only;
    /// return displaced owners so their destructors run after permit release.
    /// Empty command groups are refused before publication: a database mutation
    /// must have an actual history command describing its changes.
    pub fn transaction_for_with_publication<T, E: From<CommandError> + std::fmt::Display, R>(
        &mut self,
        project: &mut Project,
        label: impl Into<String>,
        operation_id: Option<String>,
        apply: impl FnOnce(&mut History, &mut Project) -> Result<T, E>,
        publish: impl FnOnce() -> R,
    ) -> Result<(T, R), E> {
        self.transaction_for_with_job_publication(
            project,
            label,
            operation_id,
            None,
            apply,
            publish,
        )
    }

    /// As [`Self::transaction_for_with_publication`], with an independent
    /// per-job cancellation gate. The normal document/Agent permit remains
    /// authoritative for ordering and is acquired alongside this gate.
    pub fn transaction_for_with_job_publication<T, E: From<CommandError> + std::fmt::Display, R>(
        &mut self,
        project: &mut Project,
        label: impl Into<String>,
        operation_id: Option<String>,
        job: Option<&CommitControl>,
        apply: impl FnOnce(&mut History, &mut Project) -> Result<T, E>,
        publish: impl FnOnce() -> R,
    ) -> Result<(T, R), E> {
        self.transaction_with_publication(
            project,
            label,
            operation_id,
            PublicationMode::Data { job },
            apply,
            publish,
        )
    }

    fn transaction_with_publication<T, E: From<CommandError> + std::fmt::Display, R>(
        &mut self,
        project: &mut Project,
        label: impl Into<String>,
        operation_id: Option<String>,
        mode: PublicationMode<'_>,
        f: impl FnOnce(&mut History, &mut Project) -> Result<T, E>,
        publish: impl FnOnce() -> R,
    ) -> Result<(T, R), E> {
        assert!(!self.is_open(), "History transactions do not nest");
        self.check_commit_control().map_err(E::from)?;
        self.begin(label, operation_id);
        match f(self, project) {
            Ok(value) => {
                let publication = if matches!(mode, PublicationMode::Data { .. })
                    && self
                        .open
                        .as_ref()
                        .is_none_or(|transaction| transaction.commands.is_empty())
                {
                    // A prepared publisher may own a pre-acquired DataLink
                    // slot. Release it before compensation/command destruction.
                    drop(publish);
                    Err(CommandError::Other(
                        "prepared publication needs at least one actual history command".into(),
                    ))
                } else {
                    let job = match mode {
                        PublicationMode::Model => None,
                        PublicationMode::Data { job } => job,
                    };
                    self.end_with_publication(project, job, publish)
                };
                match publication {
                    Ok(published) => Ok((value, published)),
                    Err(cancelled) => {
                        // The cancellation mutex is already released. A failed
                        // compensation publishes integrity evidence through abort.
                        self.abort(project).map_err(E::from)?;
                        Err(E::from(cancelled))
                    }
                }
            }
            Err(error) => {
                // The unused publisher can own a metadata slot that data-command
                // revert/Drop must acquire. No permit is held on this path.
                drop(publish);
                // `abort` takes the transaction before reverting, so it is
                // closed even when a revert fails; `f`'s error is the cause.
                if let Err(rollback) = self.abort(project)
                    && self.commit_control.is_some()
                {
                    return Err(E::from(CommandError::Other(format!(
                        "agent rollback failed after {error}: {rollback}; effects may remain"
                    ))));
                }
                Err(error)
            }
        }
    }

    /// Apply a command and record it. Outside a transaction it becomes its
    /// own undo step and commit.
    pub fn execute(
        &mut self,
        project: &mut Project,
        mut cmd: Box<dyn Command>,
    ) -> Result<(), CommandError> {
        self.check_commit_control()?;
        self.touched_data = cmd.touches_data();
        cmd.apply(project)?;
        if let Some(t) = &mut self.open {
            t.push(cmd);
            // An outer transaction owns compensation for this applied command.
            self.check_commit_control()?;
        } else {
            let mut t = Transaction::new(cmd.label(), None);
            t.push(cmd);
            let record = self.commit_record(project, CommitKind::Apply, &t, false);
            let prepared = self.prepare_record_with_writes(project, record, t.writes.clone());
            let control = self.commit_control.clone();
            let native_control = self.native_history.clone();
            let admission = (|| {
                t.validate_page_links(project)?;
                let native = native_control.admit(self.native_ordering_origin())?;
                let admission = control.as_ref().map(CommitControl::admit).transpose()?;
                Ok((native, admission))
            })();
            let (mut native, mut admission) = match admission {
                Ok(admission) => admission,
                Err(cancelled) => {
                    if let Err(error) = t.commands[0].revert(project) {
                        // Actual effects survived Stop: retain their revision and
                        // event instead of reporting a clean cancellation.
                        self.commit(project, CommitKind::Apply, &t);
                        return Err(CommandError::Other(format!(
                            "agent cancellation rollback failed; effects may remain: {error}"
                        )));
                    }
                    return Err(cancelled);
                }
            };
            let displaced_revisions = self.publish_record(project, prepared, &mut native);
            if let Some(admission) = &mut admission {
                admission.published();
            }
            self.undo.push(t);
            let discarded = std::mem::take(&mut self.redo);
            drop(admission);
            drop(native);
            drop((discarded, displaced_revisions));
        }
        Ok(())
    }

    /// Revert the most recent transaction. Returns its label.
    ///
    /// The undo is a commit even when one of its commands fails to revert
    /// (the step is then dropped): the project may have changed part way.
    pub fn undo(&mut self, project: &mut Project) -> Result<Option<String>, CommandError> {
        self.traverse(project, CommitKind::Undo)
    }

    /// Apply the most recently undone transaction again. Returns its label.
    /// A commit even when it fails part way, as [`undo`](Self::undo).
    pub fn redo(&mut self, project: &mut Project) -> Result<Option<String>, CommandError> {
        self.traverse(project, CommitKind::Redo)
    }

    /// Undo/redo also apply before their short publication point. When Stop
    /// wins, compensate just the commands actually traversed and put the exact
    /// transaction back on its original stack. No cancellation lock is held
    /// while applying either direction, including the compensation.
    fn traverse(
        &mut self,
        project: &mut Project,
        kind: CommitKind,
    ) -> Result<Option<String>, CommandError> {
        self.touched_data = false;
        self.check_commit_control()?;
        let undo = kind == CommitKind::Undo;
        let transaction = if undo {
            self.undo.pop()
        } else {
            self.redo.pop()
        };
        let Some(mut t) = transaction else {
            return Ok(None);
        };
        self.touched_data = touches_data(&t);
        let indices: Vec<_> = if undo {
            (0..t.commands.len()).rev().collect()
        } else {
            (0..t.commands.len()).collect()
        };
        let mut completed = Vec::new();
        let mut result = Ok(());
        for i in indices {
            if let Err(cancelled) = self.check_commit_control() {
                result = Err(cancelled);
                break;
            }
            result = if undo {
                t.commands[i].revert(project)
            } else {
                t.commands[i].apply(project)
            };
            if result.is_err() {
                break;
            }
            completed.push(i);
        }
        // A real command failure may have changed state part way: preserve
        // the established integrity behavior, even if Stop happened as well.
        if let Err(ref error) = result
            && !matches!(error, CommandError::Cancelled)
        {
            self.commit(project, kind, &t);
            return result.map(|_| None);
        }
        let record = self.commit_record(project, kind, &t, false);
        let prepared = self.prepare_record_with_writes(project, record, t.writes.clone());
        let label = t.label.clone();
        let control = self.commit_control.clone();
        let native_control = self.native_history.clone();
        let admission = if result.is_err() {
            Err(CommandError::Cancelled)
        } else {
            (|| {
                t.validate_page_links(project)?;
                let native = native_control.admit(self.native_ordering_origin())?;
                let admission = control.as_ref().map(CommitControl::admit).transpose()?;
                Ok((native, admission))
            })()
        };
        let (mut native, mut admission) = match admission {
            Ok(admission) => admission,
            Err(refused) => {
                for i in completed.into_iter().rev() {
                    let restored = if undo {
                        t.commands[i].apply(project)
                    } else {
                        t.commands[i].revert(project)
                    };
                    if let Err(error) = restored {
                        self.commit(project, kind, &t);
                        return Err(CommandError::Other(format!(
                            "agent cancellation compensation failed; effects may remain: {error}"
                        )));
                    }
                }
                if undo {
                    self.undo.push(t);
                } else {
                    self.redo.push(t);
                }
                return Err(refused);
            }
        };
        let displaced_revisions = self.publish_record(project, prepared, &mut native);
        if let Some(admission) = &mut admission {
            admission.published();
        }
        if undo {
            self.redo.push(t);
        } else {
            self.undo.push(t);
        }
        drop(admission);
        drop(native);
        drop(displaced_revisions);
        Ok(Some(label))
    }

    /// Record a change made outside the undo stack (a new document
    /// identity on Save As): the revision is bumped and the change logged,
    /// with no undo step.
    pub fn note_external_change(&mut self, project: &mut Project, label: &str, changes: ChangeSet) {
        let prepared = self.prepare_external_change(project, label, changes);
        drop(self.publish_external_change(project, prepared));
    }

    pub fn prepare_external_change(
        &mut self,
        project: &Project,
        label: &str,
        changes: ChangeSet,
    ) -> PreparedExternalChange {
        debug_assert!(!self.is_open());
        PreparedExternalChange(self.prepare_record(
            project,
            Committed {
                kind: CommitKind::Apply,
                label: label.to_string(),
                revision: project.revision + 1,
                changes,
                operation_id: None,
                history: HistoryStackEffect {
                    change: HistoryStackChange::Unchanged,
                    step_id: None,
                    undo_depth: self.undo.len(),
                    redo_depth: self.redo.len(),
                    integrity_failure: false,
                },
            },
        ))
    }

    /// Only prepared metadata moves; retain returned owners until the caller's
    /// lifecycle/publication gate is released. No I/O or callbacks occur here.
    pub fn publish_external_change(
        &mut self,
        project: &mut Project,
        prepared: PreparedExternalChange,
    ) -> RetiredHistoryMetadata {
        let native_control = self.native_history.clone();
        let mut native = native_control.integrity_publication();
        self.publish_record(project, prepared.0, &mut native)
    }

    /// Union of actual later writes, including Undo/Redo and external changes.
    /// Missing bounded coverage is unknown; draining events never erases it.
    pub fn writes_since(&self, after_revision: u64) -> Option<Vec<WriteTarget>> {
        self.later_writes(after_revision, None)
    }

    /// Inspection of an owned compensating receipt may disregard that exact
    /// step's Undo/Redo. Mutation guards always use unfiltered writes_since.
    pub fn writes_since_except_step(
        &self,
        after_revision: u64,
        except_step_id: uuid::Uuid,
    ) -> Option<Vec<WriteTarget>> {
        self.later_writes(after_revision, Some(except_step_id))
    }
    fn later_writes(
        &self,
        after_revision: u64,
        except: Option<uuid::Uuid>,
    ) -> Option<Vec<WriteTarget>> {
        let latest = self
            .write_journal
            .back()
            .map_or(self.revision_baseline, |entry| entry.revision);
        if after_revision > latest || after_revision < self.revision_baseline {
            return None;
        }
        if after_revision == latest {
            return Some(Vec::new());
        }
        if self
            .write_journal
            .front()
            .is_none_or(|entry| entry.revision > after_revision.saturating_add(1))
        {
            return None;
        }
        let mut targets: Vec<_> = self
            .write_journal
            .iter()
            .filter(|entry| {
                entry.revision > after_revision && (except.is_none() || entry.step_id != except)
            })
            .flat_map(|entry| entry.writes.iter().cloned())
            .collect();
        targets.sort();
        targets.dedup();
        Some(targets)
    }
    /// A receipt UUID must still name this History's actual applied step.
    pub fn has_applied_step(&self, step_id: uuid::Uuid) -> bool {
        self.undo.iter().any(|step| step.id == step_id)
    }

    /// The commits since the last call, in commit order.
    pub fn take_committed(&mut self) -> Vec<Committed> {
        std::mem::take(&mut self.committed)
    }

    /// The project revision of the last commit that touched layer `id`, or
    /// the revision this history started at when none has.
    pub fn layer_revision(&self, id: LayerId) -> u64 {
        self.layer_revisions
            .get(&id)
            .copied()
            .unwrap_or(self.revision_baseline)
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn undo_step_id(&self) -> Option<uuid::Uuid> {
        self.undo.last().map(|step| step.id)
    }
    pub fn redo_step_id(&self) -> Option<uuid::Uuid> {
        self.redo.last().map(|step| step.id)
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo_label(&self) -> Option<&str> {
        self.undo.last().map(|t| t.label.as_str())
    }

    pub fn redo_label(&self) -> Option<&str> {
        self.redo.last().map(|t| t.label.as_str())
    }

    /// What [`undo`](Self::undo) would change: the last step's
    /// [`ChangeSet`]. The policy asks before an assistant undo reaches a
    /// layer the user protected (#508).
    pub fn undo_changes(&self) -> Option<&ChangeSet> {
        self.undo.last().map(|t| &t.changes)
    }

    /// What [`redo`](Self::redo) would change; see
    /// [`undo_changes`](Self::undo_changes).
    pub fn redo_changes(&self) -> Option<&ChangeSet> {
        self.redo.last().map(|t| &t.changes)
    }

    /// Whether the last [`execute`](Self::execute), [`undo`](Self::undo),
    /// [`redo`](Self::redo) or failed [`transaction`](Self::transaction)
    /// ran a command that [touches data](Command::touches_data), whether or
    /// not it succeeded: the caller then drops what it cached from the
    /// database. `false` before any of them, and after one that found
    /// nothing to do.
    pub fn last_touched_data(&self) -> bool {
        self.touched_data
    }
}

/// Whether any command of `t` touches data.
fn touches_data(t: &Transaction) -> bool {
    t.commands.iter().any(|c| c.touches_data())
}

/// Insert a top-level layer at `index` (or append).
#[derive(Debug)]
pub struct AddLayer {
    pub layer: Layer,
    pub index: Option<usize>,
}

impl Command for AddLayer {
    fn changes(&self) -> ChangeSet {
        // Always at the top level: no group's contents change.
        let mut set = ChangeSet::default();
        set.add_layer_tree(&self.layer, ChangeFacet::Tree);
        set
    }

    fn label(&self) -> String {
        format!("Add layer “{}”", self.layer.name)
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        self.layer
            .validate_terrain_storage()
            .map_err(CommandError::Other)?;
        let index = self
            .index
            .unwrap_or(project.layers.len())
            .min(project.layers.len());
        attach(project, None, index, self.layer.clone())?;
        self.index = Some(index);
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        project.check_scene_consumers(self.layer.id)?;
        project
            .detach(self.layer.id)
            .ok_or(CommandError::LayerNotFound(self.layer.id))?;
        Ok(())
    }
}

/// Remove a layer, at any depth; a group goes with its children.
#[derive(Debug)]
pub struct RemoveLayer {
    pub id: LayerId,
    /// Where the layer was (parent, index) and the layer itself.
    removed: Option<(Option<LayerId>, usize, Layer)>,
}

impl RemoveLayer {
    pub fn new(id: LayerId) -> Self {
        RemoveLayer { id, removed: None }
    }
}

impl Command for RemoveLayer {
    fn changes(&self) -> ChangeSet {
        let mut set = ChangeSet::layer(self.id, ChangeFacet::Tree);
        if let Some((parent, _, layer)) = &self.removed {
            set.add_layer_tree(layer, ChangeFacet::Tree);
            // The group it leaves.
            set.add_parents([*parent]);
        }
        set
    }

    fn label(&self) -> String {
        match &self.removed {
            Some((_, _, layer)) => format!("Remove layer “{}”", layer.name),
            None => "Remove layer".to_string(),
        }
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let (parent, index) = project
            .locate(self.id)
            .ok_or(CommandError::LayerNotFound(self.id))?;
        project.check_scene_consumers(self.id)?;
        let layer = project
            .detach(self.id)
            .ok_or(CommandError::LayerNotFound(self.id))?;
        self.removed = Some((parent, index, layer));
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let (parent, index, layer) = self
            .removed
            .take()
            .ok_or_else(|| CommandError::Other("nothing to restore".into()))?;
        attach(project, parent, index, layer)
    }
}

/// [`Project::attach`], failing with the missing parent. Commands check the
/// parent before they take anything out of the tree, and revert in the
/// reverse order of apply, so this does not fail in practice.
fn attach(
    project: &mut Project,
    parent: Option<LayerId>,
    index: usize,
    layer: Layer,
) -> Result<(), CommandError> {
    project.attach(parent, index, layer).map_err(|layer| {
        CommandError::Other(format!(
            "cannot put “{}” back: its group is gone",
            layer.name
        ))
    })
}

/// Check that `parent` can take `id` as a child: it is the top level or a
/// group that is neither `id` itself nor inside it.
fn check_parent(
    project: &Project,
    id: LayerId,
    parent: Option<LayerId>,
) -> Result<(), CommandError> {
    let Some(parent_id) = parent else {
        return Ok(());
    };
    let target = project
        .layer(parent_id)
        .ok_or(CommandError::LayerNotFound(parent_id))?;
    if !target.is_group() {
        return Err(CommandError::Other(format!(
            "layer “{}” is not a group",
            target.name
        )));
    }
    if let Some(layer) = project.layer(id)
        && layer.find(parent_id).is_some()
    {
        return Err(CommandError::Other(format!(
            "cannot move group “{}” into itself or a group inside it",
            layer.name
        )));
    }
    Ok(())
}

#[derive(Debug)]
pub struct SetLayerVisibility {
    pub id: LayerId,
    pub visible: bool,
    previous: Option<bool>,
}

impl SetLayerVisibility {
    pub fn new(id: LayerId, visible: bool) -> Self {
        SetLayerVisibility {
            id,
            visible,
            previous: None,
        }
    }
}

impl Command for SetLayerVisibility {
    fn write_targets(&self) -> Vec<WriteTarget> {
        vec![WriteTarget {
            layer_id: Some(self.id),
            path: "/visible".into(),
        }]
    }
    fn changes(&self) -> ChangeSet {
        ChangeSet::layer(self.id, ChangeFacet::Tree)
    }

    fn label(&self) -> String {
        if self.visible {
            "Show layer".into()
        } else {
            "Hide layer".into()
        }
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let layer = project
            .layer_mut(self.id)
            .ok_or(CommandError::LayerNotFound(self.id))?;
        self.previous = Some(layer.visible);
        layer.visible = self.visible;
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let layer = project
            .layer_mut(self.id)
            .ok_or(CommandError::LayerNotFound(self.id))?;
        layer.visible = self.previous.unwrap_or(!self.visible);
        Ok(())
    }
}

#[derive(Debug)]
pub struct RenameLayer {
    pub id: LayerId,
    pub name: String,
    previous: Option<String>,
}

impl RenameLayer {
    pub fn new(id: LayerId, name: impl Into<String>) -> Self {
        RenameLayer {
            id,
            name: name.into(),
            previous: None,
        }
    }
}

impl Command for RenameLayer {
    fn write_targets(&self) -> Vec<WriteTarget> {
        vec![WriteTarget {
            layer_id: Some(self.id),
            path: "/name".into(),
        }]
    }
    fn changes(&self) -> ChangeSet {
        ChangeSet::layer(self.id, ChangeFacet::Tree)
    }

    fn label(&self) -> String {
        "Rename layer".into()
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let layer = project
            .layer_mut(self.id)
            .ok_or(CommandError::LayerNotFound(self.id))?;
        self.previous = Some(std::mem::replace(&mut layer.name, self.name.clone()));
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let layer = project
            .layer_mut(self.id)
            .ok_or(CommandError::LayerNotFound(self.id))?;
        if let Some(prev) = self.previous.take() {
            layer.name = prev;
        }
        Ok(())
    }
}

#[derive(Debug)]
pub struct SetView {
    pub view: View,
    previous: Option<View>,
}

impl SetView {
    pub fn new(view: View) -> Self {
        SetView {
            view,
            previous: None,
        }
    }
}

impl Command for SetView {
    fn changes(&self) -> ChangeSet {
        ChangeSet::document(ChangeFacet::View)
    }

    fn label(&self) -> String {
        "Change view".into()
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        self.previous = Some(std::mem::replace(&mut project.view, self.view.clone()));
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        if let Some(prev) = self.previous.take() {
            project.view = prev;
        }
        Ok(())
    }
}

/// Change the map CRS. Layers are reprojected on the fly, so this only
/// swaps the project's CRS; callers validate the definition first.
#[derive(Debug)]
pub struct SetCrs {
    pub crs: crate::geo::Crs,
    previous: Option<crate::geo::Crs>,
}

impl SetCrs {
    pub fn new(crs: crate::geo::Crs) -> Self {
        SetCrs {
            crs,
            previous: None,
        }
    }
}

impl Command for SetCrs {
    fn changes(&self) -> ChangeSet {
        let mut set = ChangeSet::document(ChangeFacet::Document);
        set.document.insert(ChangeFacet::View);
        set
    }

    fn label(&self) -> String {
        "Change projection".into()
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        self.previous = Some(std::mem::replace(&mut project.crs, self.crs.clone()));
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        if let Some(prev) = self.previous.take() {
            project.crs = prev;
        }
        Ok(())
    }
}

/// Replace the style of a vector layer.
#[derive(Debug)]
pub struct SetStyle {
    pub id: LayerId,
    pub style: VectorStyle,
    previous: Option<VectorStyle>,
    // None denotes an ordinary style edit. Some(None) explicitly detaches
    // classified rules. Capture the old recipe for the same undo transaction.
    classification: Option<Option<Box<crate::thematic::Binding>>>,
    previous_binding: Option<Box<crate::thematic::Binding>>,
    redraw_legends: bool,
    previous_overrides: Vec<(crate::PageId, crate::ArtId, crate::art::LegendOverrides)>,
}

impl SetStyle {
    pub fn new(id: LayerId, style: VectorStyle) -> Self {
        SetStyle {
            id,
            style,
            previous: None,
            classification: None,
            previous_binding: None,
            redraw_legends: false,
            previous_overrides: Vec::new(),
        }
    }

    pub fn for_classification(
        id: LayerId,
        style: VectorStyle,
        binding: Option<Box<crate::thematic::Binding>>,
    ) -> Self {
        Self {
            classification: Some(binding),
            ..Self::new(id, style)
        }
    }

    fn style_mut(project: &mut Project, id: LayerId) -> Result<&mut VectorStyle, CommandError> {
        let layer = project
            .layer_mut(id)
            .ok_or(CommandError::LayerNotFound(id))?;
        match &mut layer.kind {
            LayerKind::Vector { style, .. } => Ok(style),
            _ => Err(CommandError::Other(format!(
                "layer “{}” is not a vector layer",
                layer.name
            ))),
        }
    }
}

impl Command for SetStyle {
    fn write_targets(&self) -> Vec<WriteTarget> {
        vec![WriteTarget {
            layer_id: Some(self.id),
            path: "/style".into(),
        }]
    }
    fn changes(&self) -> ChangeSet {
        let mut changed = ChangeSet::layer(self.id, ChangeFacet::Style);
        if self.redraw_legends {
            changed.document.insert(ChangeFacet::Page);
        }
        changed
    }

    fn label(&self) -> String {
        "Change style".into()
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        if self.classification.is_none()
            && project.layer(self.id).is_some_and(|l| l.thematic.is_some())
        {
            return Err(CommandError::Other(
                "Detach the thematic classification before editing its generated style.".into(),
            ));
        }
        let style = Self::style_mut(project, self.id)?;
        let before = std::mem::replace(style, self.style.clone());
        if let Some(binding) = &self.classification {
            self.previous_binding = std::mem::replace(
                &mut project.layer_mut(self.id).unwrap().thematic,
                binding.clone(),
            );
        }
        self.previous_overrides.clear();
        self.redraw_legends = false;
        for page in &mut project.pages {
            let legends: Vec<_> = crate::art::group::all_nodes(&page.items)
                .into_iter()
                .filter_map(|n| {
                    let crate::ArtKind::Legend { overrides, .. } = &n.kind else {
                        return None;
                    };
                    self.redraw_legends = true;
                    overrides
                        .values()
                        .any(|e| !e.detached && e.entry.layer_id == self.id)
                        .then_some(n.id)
                })
                .collect();
            for id in legends {
                let Some(crate::ArtNode {
                    kind: crate::ArtKind::Legend { overrides, .. },
                    ..
                }) = page.art_mut(id)
                else {
                    continue;
                };
                let previous = overrides.clone();
                for edit in overrides
                    .values_mut()
                    .filter(|e| e.entry.layer_id == self.id)
                {
                    edit.follow_style(&before.rules, &self.style.rules);
                }
                if previous != *overrides {
                    self.previous_overrides.push((page.id, id, previous));
                }
            }
        }
        self.previous = Some(before);
        project.refresh_schema_version();
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let style = Self::style_mut(project, self.id)?;
        if let Some(prev) = self.previous.take() {
            *style = prev;
        }
        if self.classification.is_some() {
            project.layer_mut(self.id).unwrap().thematic = self.previous_binding.take();
        }
        for (page, id, saved) in self.previous_overrides.drain(..) {
            if let Some(crate::ArtNode {
                kind: crate::ArtKind::Legend { overrides, .. },
                ..
            }) = project
                .pages
                .iter_mut()
                .find(|p| p.id == page)
                .and_then(|p| p.art_mut(id))
            {
                *overrides = saved;
            }
        }
        project.refresh_schema_version();
        Ok(())
    }
}

/// Replace a raster layer's style (#212); the raster counterpart of
/// [`SetStyle`], with the same label.
#[derive(Debug)]
pub struct SetRasterStyle {
    pub id: LayerId,
    pub style: RasterStyle,
    previous: Option<RasterStyle>,
}

impl SetRasterStyle {
    pub fn new(id: LayerId, style: RasterStyle) -> Self {
        SetRasterStyle {
            id,
            style,
            previous: None,
        }
    }

    fn style_mut(project: &mut Project, id: LayerId) -> Result<&mut RasterStyle, CommandError> {
        let layer = project
            .layer_mut(id)
            .ok_or(CommandError::LayerNotFound(id))?;
        match &mut layer.kind {
            LayerKind::Raster { style, .. } => Ok(style),
            _ => Err(CommandError::Other(format!(
                "layer “{}” is not a raster layer",
                layer.name
            ))),
        }
    }
}

impl Command for SetRasterStyle {
    fn write_targets(&self) -> Vec<WriteTarget> {
        vec![WriteTarget {
            layer_id: Some(self.id),
            path: "/raster_style".into(),
        }]
    }
    fn changes(&self) -> ChangeSet {
        ChangeSet::layer(self.id, ChangeFacet::Style)
    }

    fn label(&self) -> String {
        "Change style".into()
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let style = Self::style_mut(project, self.id)?;
        self.previous = Some(std::mem::replace(style, self.style.clone()));
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let style = Self::style_mut(project, self.id)?;
        if let Some(prev) = self.previous.take() {
            *style = prev;
        }
        Ok(())
    }
}

/// A vector layer's label overrides, for the label override commands.
fn label_overrides_mut(
    project: &mut Project,
    id: LayerId,
) -> Result<&mut BTreeMap<i64, LabelOverride>, CommandError> {
    let layer = project
        .layer_mut(id)
        .ok_or(CommandError::LayerNotFound(id))?;
    match &mut layer.kind {
        LayerKind::Vector {
            label_overrides, ..
        } => Ok(label_overrides),
        _ => Err(CommandError::Other(format!(
            "layer “{}” is not a vector layer",
            layer.name
        ))),
    }
}

/// Set or replace one feature's label override (PLAN §3.3), or remove it
/// (`label_override` `None`).
#[derive(Debug)]
pub struct SetLabelOverride {
    pub layer: LayerId,
    pub feature_id: i64,
    pub label_override: Option<LabelOverride>,
    /// The feature's override before `apply`, once applied.
    previous: Option<Option<LabelOverride>>,
}

impl SetLabelOverride {
    pub fn new(layer: LayerId, feature_id: i64, label_override: Option<LabelOverride>) -> Self {
        SetLabelOverride {
            layer,
            feature_id,
            label_override,
            previous: None,
        }
    }
}

impl Command for SetLabelOverride {
    fn write_targets(&self) -> Vec<WriteTarget> {
        vec![WriteTarget {
            layer_id: Some(self.layer),
            path: format!("/labels/{}", self.feature_id),
        }]
    }
    fn changes(&self) -> ChangeSet {
        ChangeSet::layer(self.layer, ChangeFacet::Labels)
    }

    fn label(&self) -> String {
        match self.label_override {
            Some(_) => "Edit label".into(),
            None => "Reset label".into(),
        }
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let overrides = label_overrides_mut(project, self.layer)?;
        self.previous = Some(match &self.label_override {
            Some(o) => overrides.insert(self.feature_id, o.clone()),
            None => overrides.remove(&self.feature_id),
        });
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let overrides = label_overrides_mut(project, self.layer)?;
        if let Some(previous) = self.previous.take() {
            match previous {
                Some(o) => overrides.insert(self.feature_id, o),
                None => overrides.remove(&self.feature_id),
            };
        }
        Ok(())
    }
}

/// Remove every label override of a vector layer.
#[derive(Debug)]
pub struct ClearLabelOverrides {
    pub layer: LayerId,
    previous: BTreeMap<i64, LabelOverride>,
}

impl ClearLabelOverrides {
    pub fn new(layer: LayerId) -> Self {
        ClearLabelOverrides {
            layer,
            previous: BTreeMap::new(),
        }
    }
}

impl Command for ClearLabelOverrides {
    fn write_targets(&self) -> Vec<WriteTarget> {
        vec![WriteTarget {
            layer_id: Some(self.layer),
            path: "/labels".into(),
        }]
    }
    fn changes(&self) -> ChangeSet {
        ChangeSet::layer(self.layer, ChangeFacet::Labels)
    }

    fn label(&self) -> String {
        "Reset labels".into()
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        self.previous = std::mem::take(label_overrides_mut(project, self.layer)?);
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        *label_overrides_mut(project, self.layer)? = std::mem::take(&mut self.previous);
        Ok(())
    }
}

/// Move a layer, at any depth, to `index` among the children of `parent`
/// (`None`: the top level). `index` is where the layer ends up, counting
/// its new siblings without it, and is clamped to the end. A group cannot
/// move into itself or a group inside it.
#[derive(Debug)]
pub struct MoveLayer {
    pub id: LayerId,
    pub parent: Option<LayerId>,
    pub index: usize,
    /// Where the layer was: parent and index.
    previous: Option<(Option<LayerId>, usize)>,
}

impl MoveLayer {
    pub fn new(id: LayerId, parent: Option<LayerId>, index: usize) -> Self {
        MoveLayer {
            id,
            parent,
            index,
            previous: None,
        }
    }
}

impl Command for MoveLayer {
    fn changes(&self) -> ChangeSet {
        let mut set = ChangeSet::layer(self.id, ChangeFacet::Tree);
        // The groups it leaves and joins: their contents change.
        let from = self.previous.and_then(|(parent, _)| parent);
        set.add_parents([from, self.parent]);
        set
    }

    fn label(&self) -> String {
        "Move layer".into()
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let from = project
            .locate(self.id)
            .ok_or(CommandError::LayerNotFound(self.id))?;
        check_parent(project, self.id, self.parent)?;
        let layer = project
            .detach(self.id)
            .ok_or(CommandError::LayerNotFound(self.id))?;
        attach(project, self.parent, self.index, layer)?;
        self.previous = Some(from);
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let (parent, index) = self
            .previous
            .take()
            .ok_or_else(|| CommandError::Other("nothing to restore".into()))?;
        let layer = project
            .detach(self.id)
            .ok_or(CommandError::LayerNotFound(self.id))?;
        attach(project, parent, index, layer)
    }
}

/// Put layers from anywhere in the tree into a new group. The group takes
/// the place of the first of them in drawing order (a depth-first walk of
/// the tree), and they keep their drawing order inside it. A layer inside a
/// group that is grouped too goes along with its group.
#[derive(Debug)]
pub struct GroupLayers {
    pub ids: Vec<LayerId>,
    pub name: String,
    /// The new group's id; a redo recreates the group with it.
    pub group_id: LayerId,
    /// Each grouped layer and where it was (parent, index), in drawing order.
    previous: Vec<(LayerId, Option<LayerId>, usize)>,
}

impl GroupLayers {
    pub fn new(ids: Vec<LayerId>, name: impl Into<String>) -> Self {
        GroupLayers {
            ids,
            name: name.into(),
            group_id: LayerId::new(),
            previous: Vec::new(),
        }
    }
}

impl Command for GroupLayers {
    fn changes(&self) -> ChangeSet {
        let mut set = ChangeSet::layer(self.group_id, ChangeFacet::Tree);
        for (id, parent, _) in &self.previous {
            set.add_layer(*id, ChangeFacet::Tree);
            // The group each layer left; the new group takes the first
            // one's place, in a parent that is among these.
            set.add_parents([*parent]);
        }
        set
    }

    fn label(&self) -> String {
        "Group layers".into()
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        fn in_drawing_order(layers: &[Layer], wanted: &[LayerId], out: &mut Vec<LayerId>) {
            for l in layers {
                if wanted.contains(&l.id) {
                    out.push(l.id);
                } else if let Some(children) = l.children() {
                    in_drawing_order(children, wanted, out);
                }
            }
        }
        if let Some(missing) = self.ids.iter().find(|id| project.layer(**id).is_none()) {
            return Err(CommandError::LayerNotFound(*missing));
        }
        let mut grouped = Vec::new();
        in_drawing_order(&project.layers, &self.ids, &mut grouped);
        let mut previous = Vec::with_capacity(grouped.len());
        for id in grouped {
            let (parent, index) = project.locate(id).ok_or(CommandError::LayerNotFound(id))?;
            previous.push((id, parent, index));
        }
        // The first layer's siblings before it are neither grouped nor
        // removed (they come earlier in drawing order), so its index still
        // holds once the layers are taken out.
        let &(_, parent, index) = previous
            .first()
            .ok_or_else(|| CommandError::Other("no layers to group".into()))?;
        let mut children = Vec::with_capacity(previous.len());
        for (id, ..) in &previous {
            children.push(
                project
                    .detach(*id)
                    .ok_or(CommandError::LayerNotFound(*id))?,
            );
        }
        let mut group = Layer::group(self.name.clone(), children);
        group.id = self.group_id;
        attach(project, parent, index, group)?;
        self.previous = previous;
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let mut group = project
            .detach(self.group_id)
            .ok_or(CommandError::LayerNotFound(self.group_id))?;
        let children = group.children_mut().map(std::mem::take).unwrap_or_default();
        // In drawing order, so siblings go back in increasing index order.
        for ((id, parent, index), child) in
            std::mem::take(&mut self.previous).into_iter().zip(children)
        {
            debug_assert_eq!(id, child.id);
            attach(project, parent, index, child)?;
        }
        Ok(())
    }
}

/// Replace a group by its children, in its place.
#[derive(Debug)]
pub struct UngroupLayers {
    pub id: LayerId,
    /// The group without its children, where it was (parent, index) and its
    /// children's ids.
    removed: Option<(Layer, Option<LayerId>, usize, Vec<LayerId>)>,
}

impl UngroupLayers {
    pub fn new(id: LayerId) -> Self {
        UngroupLayers { id, removed: None }
    }
}

impl Command for UngroupLayers {
    fn changes(&self) -> ChangeSet {
        let mut set = ChangeSet::layer(self.id, ChangeFacet::Tree);
        if let Some((_, parent, _, children)) = &self.removed {
            for id in children {
                set.add_layer(*id, ChangeFacet::Tree);
            }
            // The group that receives the children.
            set.add_parents([*parent]);
        }
        set
    }

    fn label(&self) -> String {
        "Ungroup layers".into()
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let group = project
            .layer(self.id)
            .ok_or(CommandError::LayerNotFound(self.id))?;
        if !group.is_group() {
            return Err(CommandError::Other(format!(
                "layer “{}” is not a group",
                group.name
            )));
        }
        let (parent, index) = project
            .locate(self.id)
            .ok_or(CommandError::LayerNotFound(self.id))?;
        let mut group = project
            .detach(self.id)
            .ok_or(CommandError::LayerNotFound(self.id))?;
        let children = group.children_mut().map(std::mem::take).unwrap_or_default();
        let ids = children.iter().map(|c| c.id).collect();
        for (i, child) in children.into_iter().enumerate() {
            attach(project, parent, index + i, child)?;
        }
        self.removed = Some((group, parent, index, ids));
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let (mut group, parent, index, ids) = self
            .removed
            .take()
            .ok_or_else(|| CommandError::Other("nothing to restore".into()))?;
        if let Some(children) = group.children_mut() {
            for id in ids {
                children.push(project.detach(id).ok_or(CommandError::LayerNotFound(id))?);
            }
        }
        attach(project, parent, index, group)
    }
}

/// A command that sets one field of a layer and puts the old value back on
/// revert, shaped like [`SetLayerVisibility`].
macro_rules! layer_field_command {
    (
        $(#[$meta:meta])*
        $name:ident { $field:ident: $ty:ty }, |$value:ident| $label:expr $(, $after_change:ident)? $(; validate = $validate:path)?
    ) => {
        $(#[$meta])*
        #[derive(Debug)]
        pub struct $name {
            pub id: LayerId,
            pub $field: $ty,
            previous: Option<$ty>,
        }

        impl $name {
            pub fn new(id: LayerId, $field: $ty) -> Self {
                $name {
                    id,
                    $field,
                    previous: None,
                }
            }
        }

        impl Command for $name {
            fn write_targets(&self) -> Vec<WriteTarget> { vec![WriteTarget { layer_id: Some(self.id), path: concat!("/", stringify!($field)).into() }] }
            fn changes(&self) -> ChangeSet {
                ChangeSet::layer(self.id, ChangeFacet::Tree)
            }

            fn label(&self) -> String {
                let $value = &self.$field;
                $label
            }

            fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
                let layer = project
                    .layer_mut(self.id)
                    .ok_or(CommandError::LayerNotFound(self.id))?;
                $($validate(&self.$field).map_err(|err| CommandError::Other(err.to_string()))?;)?
                self.previous = Some(std::mem::replace(&mut layer.$field, self.$field.clone()));
                $(project.$after_change();)?
                Ok(())
            }

            fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
                let layer = project
                    .layer_mut(self.id)
                    .ok_or(CommandError::LayerNotFound(self.id))?;
                if let Some(previous) = self.previous.take() {
                    layer.$field = previous;
                    $(project.$after_change();)?
                }
                Ok(())
            }
        }
    };
}

layer_field_command! {
    /// Set a layer's opacity, 0 (transparent) to 1. Callers validate it.
    SetLayerOpacity { opacity: f32 }, |_opacity| "Change opacity".into()
}

layer_field_command! {
    /// Change a layer's validated effect stack in drawing order.
    SetLayerEffects { effects: Vec<crate::art::Effect> }, |_effects| "Change layer effects".into(), refresh_schema_version; validate = crate::art::effects::validate_layer
}

layer_field_command! {
    /// Set how a layer composites onto what is drawn below it.
    SetLayerBlend { blend: BlendMode }, |_blend| "Change blend mode".into()
}

layer_field_command! {
    /// Lock or unlock a layer (see [`Layer::locked`]).
    SetLayerLocked { locked: bool }, |locked| {
        if *locked { "Lock layer".into() } else { "Unlock layer".into() }
    }
}

layer_field_command! {
    /// Protect a layer from the assistant or allow its changes again (see
    /// [`Layer::assistant_protected`]). It is a layer write: like any edit of
    /// the layer it bumps the layer's revision, so approvals pending at the
    /// old revision and proposals or change-sets that read the layer go out
    /// of date (#508).
    SetLayerAssistantProtection { assistant_protected: bool }, |protected| {
        if *protected {
            "Protect layer from assistant".into()
        } else {
            "Allow assistant changes".into()
        }
    }
}

/// Set a layer's scale range (see [`Layer::min_scale`]). Callers validate it.
#[derive(Debug)]
pub struct SetLayerScaleRange {
    pub id: LayerId,
    pub min_scale: Option<f64>,
    pub max_scale: Option<f64>,
    previous: Option<(Option<f64>, Option<f64>)>,
}

impl SetLayerScaleRange {
    pub fn new(id: LayerId, min_scale: Option<f64>, max_scale: Option<f64>) -> Self {
        SetLayerScaleRange {
            id,
            min_scale,
            max_scale,
            previous: None,
        }
    }
}

impl Command for SetLayerScaleRange {
    fn write_targets(&self) -> Vec<WriteTarget> {
        vec![WriteTarget {
            layer_id: Some(self.id),
            path: "/scale_range".into(),
        }]
    }
    fn changes(&self) -> ChangeSet {
        ChangeSet::layer(self.id, ChangeFacet::Tree)
    }

    fn label(&self) -> String {
        "Change scale range".into()
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let layer = project
            .layer_mut(self.id)
            .ok_or(CommandError::LayerNotFound(self.id))?;
        self.previous = Some((layer.min_scale, layer.max_scale));
        layer.min_scale = self.min_scale;
        layer.max_scale = self.max_scale;
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let layer = project
            .layer_mut(self.id)
            .ok_or(CommandError::LayerNotFound(self.id))?;
        if let Some((min, max)) = self.previous.take() {
            layer.min_scale = min;
            layer.max_scale = max;
        }
        Ok(())
    }
}

/// Replace a layer's source record (`Layer::source`, written `provenance`)
/// and nothing else: Prepare Offline (#359) records the pinned copies of its
/// source files on the catalog snapshot. `old` is what the caller read when
/// it prepared the change; apply refuses a layer whose record is no longer
/// `old`, so a stale preparation cannot overwrite a newer record. One layer,
/// the tree facet: no rows change.
///
/// A refresh (#360) replaces the record together with the layer's table and
/// label overrides in one Undo step; that is [`SetLayerSource`], whose record
/// half is this command, with the same guard and error.
#[derive(Debug)]
pub struct SetLayerProvenance {
    pub layer: LayerId,
    pub old: Option<crate::LayerSource>,
    pub new: Option<crate::LayerSource>,
}

impl Command for SetLayerProvenance {
    fn write_targets(&self) -> Vec<WriteTarget> {
        vec![WriteTarget {
            layer_id: Some(self.layer),
            path: "/provenance".into(),
        }]
    }
    fn changes(&self) -> ChangeSet {
        ChangeSet::layer(self.layer, ChangeFacet::Tree)
    }

    fn label(&self) -> String {
        "Change layer source".into()
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let layer = project
            .layer_mut(self.layer)
            .ok_or(CommandError::LayerNotFound(self.layer))?;
        if layer.source != self.old {
            return Err(CommandError::Other(
                "the layer's source changed; prepare again".into(),
            ));
        }
        layer.source = self.new.clone();
        project.refresh_schema_version();
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let layer = project
            .layer_mut(self.layer)
            .ok_or(CommandError::LayerNotFound(self.layer))?;
        layer.source = self.old.clone();
        project.refresh_schema_version();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geo::Crs;

    #[test]
    fn set_layer_provenance_applies_reverts_and_refuses_a_stale_record() {
        let mut project = Project::new("Provenance");
        let layer = Layer::new("Layer", LayerKind::Group { children: vec![] });
        let id = layer.id;
        project.layers.push(layer);
        let old = Some(crate::LayerSource::Catalog {
            snapshot: serde_json::json!({"a": 1}),
        });
        let new = Some(crate::LayerSource::Catalog {
            snapshot: serde_json::json!({"a": 2}),
        });
        project.layer_mut(id).unwrap().source = old.clone();
        let mut history = History::new();
        history
            .execute(
                &mut project,
                Box::new(SetLayerProvenance {
                    layer: id,
                    old: old.clone(),
                    new: new.clone(),
                }),
            )
            .unwrap();
        assert_eq!(project.layer(id).unwrap().source, new);
        history.undo(&mut project).unwrap();
        assert_eq!(project.layer(id).unwrap().source, old);
        history.redo(&mut project).unwrap();
        assert_eq!(project.layer(id).unwrap().source, new);
        // A record that is no longer `old` is not overwritten.
        let mut stale = SetLayerProvenance {
            layer: id,
            old: None,
            new: None,
        };
        assert!(stale.apply(&mut project).is_err());
        assert_eq!(project.layer(id).unwrap().source, new);
    }
    use crate::project::VectorSource;
    use crate::style::VectorStyle;

    #[test]
    fn final_publication_moves_large_prepared_metadata_without_copying_or_container_growth() {
        let mut history = History::new();
        let mut project = Project::new("Prepared publication");
        let mut changes = ChangeSet::default();
        for _ in 0..4096 {
            changes.add_layer(LayerId::new(), ChangeFacet::Style);
        }
        let record = Committed {
            kind: CommitKind::Apply,
            label: "large label".repeat(256 * 1024),
            revision: 1,
            changes,
            operation_id: Some("large operation".repeat(256 * 1024)),
            history: HistoryStackEffect::default(),
        };
        let prepared = history.prepare_record(&project, record);
        let label = prepared.record.label.as_ptr();
        let operation = prepared.record.operation_id.as_ref().unwrap().as_ptr();
        let changed_layer =
            prepared.record.changes.layers.first_key_value().unwrap().0 as *const LayerId;
        let revision_layer =
            prepared.layer_revisions.first_key_value().unwrap().0 as *const LayerId;
        let committed_buffer = history.committed.as_ptr();
        let undo_buffer = history.undo.as_ptr();
        let redo_buffer = history.redo.as_ptr();
        let control = CommitControl::default();
        let mut permit = control.admit().unwrap();
        let native_control = history.native_history.clone();
        let mut native = native_control.integrity_publication();
        let displaced = history.publish_record(&mut project, prepared, &mut native);
        permit.published();
        drop(permit);
        drop(native);
        drop(displaced);
        let actual = &history.committed[0];
        assert_eq!(actual.label.as_ptr(), label);
        assert_eq!(actual.operation_id.as_ref().unwrap().as_ptr(), operation);
        assert_eq!(
            actual.changes.layers.first_key_value().unwrap().0 as *const LayerId,
            changed_layer
        );
        assert_eq!(
            history.layer_revisions.first_key_value().unwrap().0 as *const LayerId,
            revision_layer
        );
        assert_eq!(history.committed.as_ptr(), committed_buffer);
        assert_eq!(history.undo.as_ptr(), undo_buffer);
        assert_eq!(history.redo.as_ptr(), redo_buffer);
        assert_eq!(project.revision, 1);
        assert_eq!(history.revision_clock.version().revision, 1);
        assert!(
            history
                .layer_revisions
                .values()
                .all(|revision| *revision == 1)
        );
    }

    /// `p` with its revision zeroed, to compare content across commits.
    fn content(p: &Project) -> Project {
        Project {
            revision: 0,
            ..p.clone()
        }
    }

    fn layer(name: &str) -> Layer {
        Layer::vector(
            name,
            VectorSource::Table {
                table: name.to_lowercase(),
                geometry_column: "geom".into(),
                crs: Crs::WGS84,
                derived: None,
            },
            VectorStyle::default_polygon(),
        )
    }

    #[test]
    fn add_undo_redo() {
        let mut p = Project::new("t");
        let mut h = History::new();
        let l = layer("A");
        let id = l.id;
        h.execute(
            &mut p,
            Box::new(AddLayer {
                layer: l,
                index: None,
            }),
        )
        .unwrap();
        assert_eq!(p.layers.len(), 1);
        assert_eq!(h.undo(&mut p).unwrap().as_deref(), Some("Add layer “A”"));
        assert!(p.layers.is_empty());
        h.redo(&mut p).unwrap();
        assert_eq!(p.layers[0].id, id);
        assert!(!h.can_redo());
    }

    /// A command that stands for one changing the database.
    #[derive(Debug)]
    struct DataChange;

    impl Command for DataChange {
        fn label(&self) -> String {
            "Change data".into()
        }
        fn apply(&mut self, _: &mut Project) -> Result<(), CommandError> {
            Ok(())
        }
        fn revert(&mut self, _: &mut Project) -> Result<(), CommandError> {
            Ok(())
        }
        fn touches_data(&self) -> bool {
            true
        }
    }

    #[test]
    fn history_reports_whether_data_was_touched() {
        let mut p = Project::new("t");
        let mut h = History::new();
        assert!(!h.last_touched_data());
        let add = |h: &mut History, p: &mut Project| {
            h.execute(
                p,
                Box::new(AddLayer {
                    layer: layer("A"),
                    index: None,
                }),
            )
            .unwrap();
        };
        add(&mut h, &mut p);
        assert!(!h.last_touched_data());
        h.execute(&mut p, Box::new(DataChange)).unwrap();
        assert!(h.last_touched_data());
        h.undo(&mut p).unwrap();
        assert!(h.last_touched_data());
        h.redo(&mut p).unwrap();
        assert!(h.last_touched_data());
        add(&mut h, &mut p);
        assert!(!h.last_touched_data());
        h.undo(&mut p).unwrap();
        assert!(!h.last_touched_data());
        h.redo(&mut p).unwrap();
        assert!(!h.last_touched_data());
        // Nothing to redo: nothing touched.
        h.undo(&mut p).unwrap();
        h.undo(&mut p).unwrap();
        assert!(h.last_touched_data());
        assert_eq!(h.redo(&mut p).unwrap().as_deref(), Some("Change data"));
        h.redo(&mut p).unwrap();
        assert!(h.redo(&mut p).unwrap().is_none());
        assert!(!h.last_touched_data());

        // A transaction touches data when any of its commands does.
        h.transaction(&mut p, "Both", |h, p| {
            h.execute(p, Box::new(DataChange))?;
            h.execute(
                p,
                Box::new(AddLayer {
                    layer: layer("B"),
                    index: None,
                }),
            )
        })
        .unwrap();
        h.undo(&mut p).unwrap();
        assert!(h.last_touched_data());
        h.redo(&mut p).unwrap();
        assert!(h.last_touched_data());
        // And a failed one, whose data commands were reverted.
        let failed = h.transaction(&mut p, "Fails", |h, p| {
            h.execute(p, Box::new(DataChange))?;
            Err::<(), _>(CommandError::Other("no".into()))
        });
        assert!(failed.is_err());
        assert!(h.last_touched_data());
    }

    #[test]
    fn set_crs_undo_redo() {
        let mut p = Project::new("t");
        let mut h = History::new();
        assert_eq!(p.crs, Crs::WEB_MERCATOR);
        let equal_earth = Crs::Epsg { code: 8857 };
        h.execute(&mut p, Box::new(SetCrs::new(equal_earth.clone())))
            .unwrap();
        assert_eq!(p.crs, equal_earth);
        assert_eq!(
            h.undo(&mut p).unwrap().as_deref(),
            Some("Change projection")
        );
        assert_eq!(p.crs, Crs::WEB_MERCATOR);
        h.redo(&mut p).unwrap();
        assert_eq!(p.crs, equal_earth);
        h.undo(&mut p).unwrap();
        assert_eq!(p.crs, Crs::WEB_MERCATOR);
    }

    #[test]
    fn transaction_groups_commands() {
        let mut p = Project::new("t");
        let mut h = History::new();
        let a = layer("A");
        let a_id = a.id;
        h.transaction(&mut p, "Several", |h, p| {
            h.execute(
                p,
                Box::new(AddLayer {
                    layer: a,
                    index: None,
                }),
            )?;
            h.execute(p, Box::new(RenameLayer::new(a_id, "Renamed")))?;
            h.execute(p, Box::new(SetLayerVisibility::new(a_id, false)))
        })
        .unwrap();
        assert_eq!(p.layers[0].name, "Renamed");
        assert!(!p.layers[0].visible);
        assert_eq!(h.undo_label(), Some("Several"));
        assert_eq!(p.revision, 1, "one transaction, one commit");
        h.undo(&mut p).unwrap();
        assert!(p.layers.is_empty());
        h.redo(&mut p).unwrap();
        assert_eq!(p.layers[0].name, "Renamed");
    }

    #[test]
    fn transaction_records_its_operation_id() {
        let mut p = Project::new("t");
        let mut h = History::new();
        let a = layer("A");
        let a_id = a.id;
        h.execute(
            &mut p,
            Box::new(AddLayer {
                layer: a,
                index: None,
            }),
        )
        .unwrap();
        h.transaction_for(&mut p, "Agent edit", Some("op-1".to_string()), |h, p| {
            h.execute(p, Box::new(RenameLayer::new(a_id, "Renamed")))?;
            h.execute(p, Box::new(SetLayerVisibility::new(a_id, false)))
        })
        .unwrap();
        h.undo(&mut p).unwrap();
        h.redo(&mut p).unwrap();
        let committed = h.take_committed();
        let ids: Vec<_> = committed
            .iter()
            .map(|c| (c.kind, c.label.as_str(), c.operation_id.as_deref()))
            .collect();
        assert_eq!(
            ids,
            [
                (CommitKind::Apply, "Add layer “A”", None),
                (CommitKind::Apply, "Agent edit", Some("op-1")),
                (CommitKind::Undo, "Agent edit", Some("op-1")),
                (CommitKind::Redo, "Agent edit", Some("op-1")),
            ]
        );
        assert_eq!(committed[1].revision, 2, "one transaction, one commit");
        assert_eq!(committed[0].history.change, HistoryStackChange::Added);
        let step = committed[1].history.step_id.unwrap();
        assert_ne!(committed[0].history.step_id, Some(step));
        assert_eq!(
            (
                committed[1].history.undo_depth,
                committed[1].history.redo_depth
            ),
            (2, 0)
        );
        assert_eq!(committed[2].history.step_id, Some(step));
        assert_eq!(committed[2].history.change, HistoryStackChange::Undone);
        assert_eq!(
            (
                committed[2].history.undo_depth,
                committed[2].history.redo_depth
            ),
            (1, 1)
        );
        assert_eq!(committed[3].history.step_id, Some(step));
        assert_eq!(committed[3].history.change, HistoryStackChange::Redone);
        assert_eq!(
            (
                committed[3].history.undo_depth,
                committed[3].history.redo_depth
            ),
            (2, 0)
        );
        assert!(
            committed
                .iter()
                .all(|event| !event.history.integrity_failure)
        );
        // A plain transaction is untagged.
        h.transaction(&mut p, "Manual", |h, p| {
            h.execute(p, Box::new(RenameLayer::new(a_id, "Manual")))
        })
        .unwrap();
        assert_eq!(h.take_committed()[0].operation_id, None);
    }

    #[test]
    fn abort_reverts_the_open_transaction() {
        let mut p = Project::new("t");
        let mut h = History::new();
        let a = layer("A");
        let a_id = a.id;
        h.execute(
            &mut p,
            Box::new(AddLayer {
                layer: a,
                index: None,
            }),
        )
        .unwrap();
        h.begin("Several", None);
        h.execute(&mut p, Box::new(RenameLayer::new(a_id, "Renamed")))
            .unwrap();
        h.execute(&mut p, Box::new(RemoveLayer::new(a_id))).unwrap();
        h.abort(&mut p).unwrap();
        assert_eq!(p.layers[0].name, "A");
        assert_eq!(h.undo_label(), Some("Add layer “A”"));
        // Nothing is open any more: the next command is its own step.
        h.execute(&mut p, Box::new(RemoveLayer::new(a_id))).unwrap();
        assert_eq!(h.undo_label(), Some("Remove layer “A”"));
    }

    /// A command whose `apply` always fails.
    #[derive(Debug)]
    struct Fails;

    impl Command for Fails {
        fn label(&self) -> String {
            "Fail".into()
        }
        fn apply(&mut self, _: &mut Project) -> Result<(), CommandError> {
            Err(CommandError::Other("refused".into()))
        }
        fn revert(&mut self, _: &mut Project) -> Result<(), CommandError> {
            Ok(())
        }
    }

    #[test]
    fn transaction_records_one_step_on_success() {
        let mut p = Project::new("t");
        let mut h = History::new();
        let a = layer("A");
        let a_id = a.id;
        let n = h
            .transaction(&mut p, "Both", |h, p| {
                h.execute(
                    p,
                    Box::new(AddLayer {
                        layer: a,
                        index: None,
                    }),
                )?;
                h.execute(p, Box::new(RenameLayer::new(a_id, "B")))?;
                Ok::<_, CommandError>(2)
            })
            .unwrap();
        assert_eq!(n, 2);
        assert!(!h.is_open());
        assert_eq!(h.undo_label(), Some("Both"));
        h.undo(&mut p).unwrap();
        assert!(p.layers.is_empty());
        assert!(!h.can_undo());
    }

    #[test]
    fn transaction_reverts_and_closes_on_error() {
        let mut p = Project::new("t");
        let mut h = History::new();
        let a = layer("A");
        let a_id = a.id;
        h.execute(
            &mut p,
            Box::new(AddLayer {
                layer: a,
                index: None,
            }),
        )
        .unwrap();
        let result = h.transaction(&mut p, "Half", |h, p| {
            h.execute(p, Box::new(RenameLayer::new(a_id, "Renamed")))?;
            h.execute(p, Box::new(Fails))
        });
        assert!(matches!(result, Err(CommandError::Other(m)) if m == "refused"));
        assert!(!h.is_open());
        assert_eq!(p.layers[0].name, "A");
        assert_eq!(h.undo_label(), Some("Add layer “A”"));
        // The next command is its own step, not folded into "Half".
        h.execute(&mut p, Box::new(RenameLayer::new(a_id, "Next")))
            .unwrap();
        assert_eq!(h.undo_label(), Some("Rename layer"));
        h.undo(&mut p).unwrap();
        assert_eq!(p.layers[0].name, "A");
        assert_eq!(h.undo_label(), Some("Add layer “A”"));
    }

    /// Transactions never join an open one (#496): an agent's commits are
    /// separate revision-checked steps, not one transaction held open.
    #[test]
    #[should_panic(expected = "do not nest")]
    fn transactions_do_not_nest() {
        let mut p = Project::new("t");
        let mut h = History::new();
        let _ = h.transaction(&mut p, "Outer", |h, p| {
            h.transaction(p, "Inner", |_, _| Ok::<_, CommandError>(()))
        });
    }

    /// Renames layer `id` to "Stuck" and cannot put the old name back.
    #[derive(Debug)]
    struct RenameStuck(LayerId);

    impl Command for RenameStuck {
        fn label(&self) -> String {
            "Rename stuck".into()
        }
        fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
            project.layer_mut(self.0).unwrap().name = "Stuck".into();
            Ok(())
        }
        fn revert(&mut self, _: &mut Project) -> Result<(), CommandError> {
            Err(CommandError::Other("cannot revert".into()))
        }
        fn changes(&self) -> ChangeSet {
            ChangeSet::layer(self.0, ChangeFacet::Tree)
        }
    }

    /// A transaction whose abort cannot revert leaves the project changed:
    /// that is a commit, so a stale check sees it, though no undo step.
    #[test]
    fn a_transaction_that_cannot_revert_is_still_a_commit() {
        let mut p = Project::new("t");
        let mut h = History::new();
        let a = add(&mut h, &mut p, "A");
        h.take_committed();
        let undo = h.undo_label().map(str::to_owned);
        let result = h.transaction(&mut p, "Half", |h, p| {
            h.execute(p, Box::new(RenameStuck(a)))?;
            h.execute(p, Box::new(Fails))
        });
        assert!(matches!(result, Err(CommandError::Other(m)) if m == "refused"));
        assert!(!h.is_open());
        assert_eq!(p.layers[0].name, "Stuck", "changed part way");
        assert_eq!(p.revision, 2);
        assert_eq!(h.layer_revision(a), 2);
        let committed = h.take_committed();
        assert_eq!(committed.len(), 1);
        assert_eq!(
            (committed[0].kind, committed[0].label.as_str()),
            (CommitKind::Apply, "Half")
        );
        assert_eq!(committed[0].changes, ChangeSet::layer(a, ChangeFacet::Tree));
        assert_eq!(committed[0].history.change, HistoryStackChange::Unchanged);
        assert!(committed[0].history.integrity_failure);
        assert_eq!(
            (
                committed[0].history.undo_depth,
                committed[0].history.redo_depth
            ),
            (1, 0)
        );
        assert_eq!(h.undo_label().map(str::to_owned), undo, "no undo step");

        // A transaction that reverts cleanly is still no commit.
        let _ = h.transaction(&mut p, "Clean", |h, p| {
            h.execute(p, Box::new(RenameLayer::new(a, "B")))?;
            h.execute(p, Box::new(Fails))
        });
        assert_eq!(p.revision, 2);
        assert!(h.take_committed().is_empty());
    }

    #[test]
    fn failed_transaction_compensation_invalidates_the_old_redo_basis() {
        let mut project = Project::new("Integrity");
        let mut history = History::new();
        let id = add(&mut history, &mut project, "A");
        history
            .execute(&mut project, Box::new(RenameLayer::new(id, "Redo")))
            .unwrap();
        history.undo(&mut project).unwrap();
        assert!(history.can_redo());
        let before = project.revision;
        let result =
            history.transaction(&mut project, "Failed compensation", |history, project| {
                history.execute(project, Box::new(RenameStuck(id)))?;
                history.execute(project, Box::new(Fails))
            });
        assert!(result.is_err());
        assert_eq!(project.revision, before + 1);
        assert_eq!(project.layer(id).unwrap().name, "Stuck");
        assert!(!history.can_redo());
    }

    /// Moving a layer into or out of a group bumps that group's revision,
    /// so a check of the group's revision sees its contents change (#496).
    #[test]
    fn moves_mark_the_groups_they_leave_and_join() {
        use ChangeFacet::Tree;
        let mut p = nested();
        let mut h = History::new_at(7);
        p.revision = 7;
        let (a, g, h_group, c) = (id(&p, "A"), id(&p, "G"), id(&p, "H"), id(&p, "C"));
        let changes = |h: &mut History, p: &mut Project, cmd: Box<dyn Command>| {
            h.execute(p, cmd).unwrap();
            let set = h.take_committed().pop().unwrap().changes;
            set.layers
                .into_iter()
                .map(|(id, facets)| {
                    assert_eq!(facets.into_iter().collect::<Vec<_>>(), [Tree]);
                    id
                })
                .collect::<BTreeSet<_>>()
        };
        // C leaves H (inside G) for the top level: H's contents change, G's
        // own children do not.
        let moved = changes(&mut h, &mut p, Box::new(MoveLayer::new(c, None, 0)));
        assert_eq!(moved, [c, h_group].into());
        assert_eq!((h.layer_revision(h_group), h.layer_revision(g)), (8, 7));
        // A joins G from the top level.
        let moved = changes(&mut h, &mut p, Box::new(MoveLayer::new(a, Some(g), 0)));
        assert_eq!(moved, [a, g].into());
        assert_eq!(h.layer_revision(g), 9);
        // Removing C (top level) marks no group; removing A marks G.
        let removed = changes(&mut h, &mut p, Box::new(RemoveLayer::new(c)));
        assert_eq!(removed, [c].into());
        let removed = changes(&mut h, &mut p, Box::new(RemoveLayer::new(a)));
        assert_eq!(removed, [a, g].into());
        assert_eq!(h.layer_revision(g), 11);
        // Undo reports the same set: G's revision moves on again.
        h.undo(&mut p).unwrap();
        assert_eq!(h.layer_revision(g), 12);
    }

    fn add(h: &mut History, p: &mut Project, name: &str) -> LayerId {
        let l = layer(name);
        let id = l.id;
        h.execute(
            p,
            Box::new(AddLayer {
                layer: l,
                index: None,
            }),
        )
        .unwrap();
        id
    }

    #[test]
    fn revision_increases_on_apply_undo_and_redo() {
        let mut p = Project::new("t");
        let mut h = History::new();
        assert_eq!(p.revision, 0);
        let a = add(&mut h, &mut p, "A");
        assert_eq!(p.revision, 1);
        h.execute(&mut p, Box::new(RenameLayer::new(a, "B")))
            .unwrap();
        assert_eq!(p.revision, 2);
        h.undo(&mut p).unwrap();
        assert_eq!(p.revision, 3, "an undo is a commit, never a rewind");
        h.redo(&mut p).unwrap();
        assert_eq!(p.revision, 4);
        let committed = h.take_committed();
        assert_eq!(
            committed
                .iter()
                .map(|c| (c.kind, c.revision, c.label.as_str()))
                .collect::<Vec<_>>(),
            [
                (CommitKind::Apply, 1, "Add layer “A”"),
                (CommitKind::Apply, 2, "Rename layer"),
                (CommitKind::Undo, 3, "Rename layer"),
                (CommitKind::Redo, 4, "Rename layer"),
            ]
        );
        assert!(committed.iter().all(|c| c.changes.layers.contains_key(&a)));
        assert!(h.take_committed().is_empty(), "drained");
        // Nothing to undo or redo: nothing committed.
        h.undo(&mut p).unwrap();
        h.undo(&mut p).unwrap();
        assert_eq!(p.revision, 6);
        assert!(h.undo(&mut p).unwrap().is_none());
        h.redo(&mut p).unwrap();
        h.redo(&mut p).unwrap();
        assert!(h.redo(&mut p).unwrap().is_none());
        assert_eq!(p.revision, 8);
        assert_eq!(h.take_committed().len(), 4);
    }

    #[test]
    fn empty_failed_and_rejected_changes_commit_nothing() {
        let mut p = Project::new("t");
        let mut h = History::new_at(7);
        p.revision = 7;
        let a = add(&mut h, &mut p, "A");
        h.take_committed();
        // An empty transaction.
        h.transaction(&mut p, "Nothing", |_, _| Ok::<_, CommandError>(()))
            .unwrap();
        // A failed one, part way.
        let failed = h.transaction(&mut p, "Half", |h, p| {
            h.execute(p, Box::new(RenameLayer::new(a, "B")))?;
            h.execute(p, Box::new(Fails))
        });
        assert!(failed.is_err());
        // A rejected command on its own.
        assert!(h.execute(&mut p, Box::new(Fails)).is_err());
        assert!(
            h.execute(&mut p, Box::new(RenameLayer::new(LayerId::new(), "X")))
                .is_err()
        );
        assert_eq!(p.revision, 8);
        assert_eq!(p.layers[0].name, "A");
        assert!(h.take_committed().is_empty());
        assert!(!h.is_open());
        assert_eq!(h.layer_revision(a), 8);
    }

    #[test]
    fn layer_revisions_change_only_for_touched_layers() {
        let mut p = Project::new("t");
        p.revision = 10;
        let mut h = History::new_at(10);
        let a = add(&mut h, &mut p, "A");
        let b = add(&mut h, &mut p, "B");
        assert_eq!((h.layer_revision(a), h.layer_revision(b)), (11, 12));
        let untouched = LayerId::new();
        assert_eq!(h.layer_revision(untouched), 10, "the opened revision");
        h.execute(
            &mut p,
            Box::new(SetStyle::new(a, VectorStyle::default_line())),
        )
        .unwrap();
        assert_eq!((h.layer_revision(a), h.layer_revision(b)), (13, 12));
        h.execute(&mut p, Box::new(SetView::new(View::default())))
            .unwrap();
        assert_eq!((h.layer_revision(a), h.layer_revision(b)), (13, 12));
        assert_eq!(p.revision, 14);
        h.undo(&mut p).unwrap();
        h.undo(&mut p).unwrap();
        assert_eq!((h.layer_revision(a), h.layer_revision(b)), (16, 12));
        h.note_external_change(&mut p, "Fork", ChangeSet::document(ChangeFacet::Document));
        assert_eq!(p.revision, 17);
        assert!(h.can_redo(), "an external change is no undo step");
        let last = h.take_committed().pop().unwrap();
        assert_eq!(last.label, "Fork");
        assert!(last.changes.layers.is_empty());
    }

    #[test]
    fn commands_report_what_they_change() {
        use ChangeFacet::*;
        let mut p = nested();
        let mut h = History::new();
        let roads = id(&p, "A");
        let group = id(&p, "G");
        let rivers = id(&p, "B");
        let check = |h: &mut History,
                     p: &mut Project,
                     cmd: Box<dyn Command>,
                     layers: &[(LayerId, ChangeFacet)],
                     document: &[ChangeFacet]| {
            h.execute(p, cmd).unwrap();
            let committed = h.take_committed().pop().unwrap();
            let mut expected = ChangeSet::default();
            for (id, facet) in layers {
                expected.add_layer(*id, *facet);
            }
            expected.document = document.iter().copied().collect();
            assert_eq!(committed.changes, expected, "{}", committed.label);
            h.undo(p).unwrap();
            assert_eq!(h.take_committed().pop().unwrap().changes, expected);
            h.redo(p).unwrap();
            assert_eq!(h.take_committed().pop().unwrap().changes, expected);
        };
        check(
            &mut h,
            &mut p,
            Box::new(SetLayerVisibility::new(roads, false)),
            &[(roads, Tree)],
            &[],
        );
        check(
            &mut h,
            &mut p,
            Box::new(RenameLayer::new(roads, "R")),
            &[(roads, Tree)],
            &[],
        );
        check(
            &mut h,
            &mut p,
            Box::new(SetLayerOpacity::new(roads, 0.5)),
            &[(roads, Tree)],
            &[],
        );
        check(
            &mut h,
            &mut p,
            Box::new(SetLayerBlend::new(roads, BlendMode::Multiply)),
            &[(roads, Tree)],
            &[],
        );
        check(
            &mut h,
            &mut p,
            Box::new(SetLayerLocked::new(roads, true)),
            &[(roads, Tree)],
            &[],
        );
        check(
            &mut h,
            &mut p,
            Box::new(SetLayerLocked::new(roads, false)),
            &[(roads, Tree)],
            &[],
        );
        check(
            &mut h,
            &mut p,
            Box::new(SetLayerScaleRange::new(roads, Some(1e3), None)),
            &[(roads, Tree)],
            &[],
        );
        check(
            &mut h,
            &mut p,
            Box::new(MoveLayer::new(roads, Some(group), 0)),
            &[(roads, Tree), (group, Tree)],
            &[],
        );
        check(
            &mut h,
            &mut p,
            Box::new(SetStyle::new(roads, VectorStyle::default_line())),
            &[(roads, Style)],
            &[],
        );
        check(
            &mut h,
            &mut p,
            Box::new(SetLabelOverride::new(
                roads,
                1,
                Some(LabelOverride {
                    hidden: true,
                    ..Default::default()
                }),
            )),
            &[(roads, Labels)],
            &[],
        );
        check(
            &mut h,
            &mut p,
            Box::new(ClearLabelOverrides::new(roads)),
            &[(roads, Labels)],
            &[],
        );
        check(
            &mut h,
            &mut p,
            Box::new(SetView::new(crate::project::View::default())),
            &[],
            &[View],
        );
        check(
            &mut h,
            &mut p,
            Box::new(SetCrs::new(crate::geo::Crs::Epsg { code: 8857 })),
            &[],
            &[Document, View],
        );
        let grouped = GroupLayers::new(vec![roads], "New");
        let new_group = grouped.group_id;
        check(
            &mut h,
            &mut p,
            Box::new(grouped),
            &[(new_group, Tree), (roads, Tree), (group, Tree)],
            &[],
        );
        check(
            &mut h,
            &mut p,
            Box::new(UngroupLayers::new(new_group)),
            &[(new_group, Tree), (roads, Tree), (group, Tree)],
            &[],
        );
        // A group goes and comes back with everything inside it.
        let mut inside = ChangeSet::default();
        inside.add_layer_tree(p.layer(group).unwrap(), Tree);
        assert_eq!(inside.layers.len(), 6, "G, B, H, C, D and A moved into G");
        let expected: Vec<_> = inside.layers.keys().map(|id| (*id, Tree)).collect();
        check(
            &mut h,
            &mut p,
            Box::new(RemoveLayer::new(group)),
            &expected,
            &[],
        );
        assert!(inside.layers.contains_key(&rivers));
        // Bring it back, then take it out of the tree by hand to add it.
        h.undo(&mut p).unwrap();
        h.take_committed();
        let removed = p.detach(group).unwrap();
        let mut set = ChangeSet::default();
        set.add_layer_tree(&removed, Tree);
        check(
            &mut h,
            &mut p,
            Box::new(AddLayer {
                layer: removed,
                index: None,
            }),
            &set.layers.keys().map(|id| (*id, Tree)).collect::<Vec<_>>(),
            &[],
        );
        // A command that does not say reports the whole document.
        check(&mut h, &mut p, Box::new(DataChange), &[], &ChangeFacet::ALL);
    }

    #[test]
    fn change_facets_serialize_lowercase() {
        assert_eq!(
            serde_json::to_string(&ChangeFacet::ALL).unwrap(),
            r#"["tree","style","labels","terrain","data","view","document","page"]"#
        );
        let mut a = ChangeSet::layer(LayerId::new(), ChangeFacet::Style);
        assert!(!a.is_empty() && ChangeSet::default().is_empty());
        let b = ChangeSet::document(ChangeFacet::View);
        a.merge(b);
        assert_eq!(a.document.len(), 1);
        assert_eq!(a.layers.len(), 1);
    }

    #[test]
    fn remove_restores_position() {
        let mut p = Project::new("t");
        let mut h = History::new();
        for n in ["A", "B", "C"] {
            h.execute(
                &mut p,
                Box::new(AddLayer {
                    layer: layer(n),
                    index: None,
                }),
            )
            .unwrap();
        }
        let b = p.layers[1].id;
        h.execute(&mut p, Box::new(RemoveLayer::new(b))).unwrap();
        assert_eq!(
            p.layers.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(),
            ["A", "C"]
        );
        h.undo(&mut p).unwrap();
        assert_eq!(p.layers[1].id, b);
    }

    #[test]
    fn set_raster_style_apply_and_revert() {
        use crate::project::RasterSource;
        use crate::style::{BandStyle, RasterStyle, Resampling};
        fn style_of(p: &Project) -> &RasterStyle {
            match &p.layers[0].kind {
                LayerKind::Raster { style, .. } => style,
                _ => unreachable!(),
            }
        }
        let mut p = Project::new("t");
        let mut h = History::new();
        let dem = Layer::raster(
            "dem",
            RasterSource::File {
                path: "dem.tif".into(),
                managed: None,
            },
            RasterStyle::default(),
        );
        let id = dem.id;
        p.layers.push(dem);
        let stepped = RasterStyle {
            bands: BandStyle::SingleBand {
                band: 1,
                ramp: crate::style::RampSpec::Named("magma".into()),
                min: Some(0.0),
                max: Some(10.0),
                interpolate: false,
            },
            resampling: Resampling::Nearest,
            nodata_transparent: false,
        };
        h.execute(&mut p, Box::new(SetRasterStyle::new(id, stepped.clone())))
            .unwrap();
        assert_eq!(style_of(&p), &stepped);
        assert_eq!(h.undo(&mut p).unwrap().as_deref(), Some("Change style"));
        assert_eq!(style_of(&p), &RasterStyle::default());
        h.redo(&mut p).unwrap();
        assert_eq!(style_of(&p), &stepped);

        let a = layer("A");
        let a_id = a.id;
        p.layers.push(a);
        let err = h
            .execute(&mut p, Box::new(SetRasterStyle::new(a_id, stepped)))
            .unwrap_err();
        assert_eq!(err.to_string(), "layer “A” is not a raster layer");
    }

    #[test]
    fn shield_and_duplicate_policy_require_a_reader_that_preserves_them() {
        for choice in [r#""shield":"trail""#, r#""suppress_duplicates":true"#] {
            let mut p = Project::new("Visitor map");
            let a = layer("Trails");
            let id = a.id;
            p.layers.push(Layer::group("Group", vec![a]));
            let mut h = History::new();
            let style=VectorStyle::from_json(&r#"{"rules":[{"name":"Local","symbol":{"layers":[{"type":"label","text":"École",EXTRA}]}}]}"#.replace("EXTRA",choice)).unwrap();
            h.execute(&mut p, Box::new(SetStyle::new(id, style)))
                .unwrap();
            assert_eq!(p.schema_version, 24);
            let json = p.to_json().unwrap();
            assert_eq!(Project::from_json(&json).unwrap(), p);
            let mut older: serde_json::Value = serde_json::from_str(&json).unwrap();
            older["schema_version"] = 21.into();
            assert!(Project::from_json(&older.to_string()).is_err());
            h.undo(&mut p).unwrap();
            assert_eq!(p.schema_version, crate::project::BASE_SCHEMA_VERSION);
            h.redo(&mut p).unwrap();
            assert_eq!(p.schema_version, 24);
        }
    }

    #[test]
    fn set_style_undo_redo() {
        fn style_of(p: &Project) -> &VectorStyle {
            match &p.layers[0].kind {
                LayerKind::Vector { style, .. } => style,
                _ => unreachable!(),
            }
        }
        let mut p = Project::new("t");
        let mut h = History::new();
        let a = layer("A");
        let id = a.id;
        p.layers.push(a);
        let red = VectorStyle::simple(crate::style::Symbol {
            layers: vec![crate::style::SymbolLayer::Fill(crate::style::FillSymbol {
                color: crate::style::Color::rgb(255, 0, 0).into(),
                gradient: None,
            })],
        });
        h.execute(&mut p, Box::new(SetStyle::new(id, red.clone())))
            .unwrap();
        assert_eq!(style_of(&p), &red);
        assert_eq!(h.undo(&mut p).unwrap().as_deref(), Some("Change style"));
        assert_eq!(style_of(&p), &VectorStyle::default_polygon());
        h.redo(&mut p).unwrap();
        assert_eq!(style_of(&p), &red);
        h.undo(&mut p).unwrap();
        assert_eq!(style_of(&p), &VectorStyle::default_polygon());

        let group = Layer::group("G", Vec::new());
        let group_id = group.id;
        p.layers.push(group);
        let err = h
            .execute(&mut p, Box::new(SetStyle::new(group_id, red.clone())))
            .unwrap_err();
        assert_eq!(err.to_string(), "layer “G” is not a vector layer");
        assert!(matches!(
            h.execute(&mut p, Box::new(SetStyle::new(LayerId::new(), red))),
            Err(CommandError::LayerNotFound(_))
        ));
        assert!(h.can_redo(), "failed commands are not recorded");
    }

    #[test]
    fn label_override_commands_apply_and_revert() {
        fn overrides(p: &Project) -> Vec<(i64, LabelOverride)> {
            p.layers[0]
                .kind
                .label_overrides()
                .unwrap()
                .iter()
                .map(|(k, v)| (*k, v.clone()))
                .collect()
        }
        let mut p = Project::new("t");
        let mut h = History::new();
        let a = layer("A");
        let id = a.id;
        p.layers.push(a);
        let moved = LabelOverride {
            position: Some([-5.0, 45.5]),
            ..Default::default()
        };
        let hidden = LabelOverride {
            hidden: true,
            ..Default::default()
        };

        // Set, then replace, then remove; each reverts to what was there.
        h.execute(
            &mut p,
            Box::new(SetLabelOverride::new(id, 3, Some(moved.clone()))),
        )
        .unwrap();
        assert_eq!(overrides(&p), [(3, moved.clone())]);
        h.execute(
            &mut p,
            Box::new(SetLabelOverride::new(id, 3, Some(hidden.clone()))),
        )
        .unwrap();
        assert_eq!(overrides(&p), [(3, hidden.clone())]);
        h.execute(&mut p, Box::new(SetLabelOverride::new(id, 3, None)))
            .unwrap();
        assert!(overrides(&p).is_empty());
        assert_eq!(h.undo(&mut p).unwrap().as_deref(), Some("Reset label"));
        assert_eq!(overrides(&p), [(3, hidden.clone())]);
        assert_eq!(h.undo(&mut p).unwrap().as_deref(), Some("Edit label"));
        assert_eq!(overrides(&p), [(3, moved.clone())]);
        h.undo(&mut p).unwrap();
        assert!(overrides(&p).is_empty());
        h.redo(&mut p).unwrap();
        assert_eq!(overrides(&p), [(3, moved.clone())]);

        // Clear takes every override and gives them back.
        h.execute(
            &mut p,
            Box::new(SetLabelOverride::new(id, 1, Some(hidden.clone()))),
        )
        .unwrap();
        h.execute(&mut p, Box::new(ClearLabelOverrides::new(id)))
            .unwrap();
        assert!(overrides(&p).is_empty());
        assert_eq!(h.undo(&mut p).unwrap().as_deref(), Some("Reset labels"));
        assert_eq!(overrides(&p), [(1, hidden.clone()), (3, moved)]);
        h.redo(&mut p).unwrap();
        assert!(overrides(&p).is_empty());

        // Not on a group, nor a missing layer.
        let group = Layer::group("G", Vec::new());
        let group_id = group.id;
        p.layers.push(group);
        let err = h
            .execute(&mut p, Box::new(ClearLabelOverrides::new(group_id)))
            .unwrap_err();
        assert_eq!(err.to_string(), "layer “G” is not a vector layer");
        assert!(matches!(
            h.execute(
                &mut p,
                Box::new(SetLabelOverride::new(LayerId::new(), 1, None))
            ),
            Err(CommandError::LayerNotFound(_))
        ));
    }

    // The layer tree

    /// The tree as text: names in drawing order, a group's children in
    /// parentheses.
    fn tree(p: &Project) -> String {
        fn walk(layers: &[Layer]) -> String {
            layers
                .iter()
                .map(|l| match l.children() {
                    Some(c) => format!("{}({})", l.name, walk(c)),
                    None => l.name.clone(),
                })
                .collect::<Vec<_>>()
                .join(" ")
        }
        walk(&p.layers)
    }

    fn id(p: &Project, name: &str) -> LayerId {
        fn walk(layers: &[Layer], name: &str) -> Option<LayerId> {
            layers.iter().find_map(|l| {
                if l.name == name {
                    Some(l.id)
                } else {
                    walk(l.children()?, name)
                }
            })
        }
        walk(&p.layers, name).unwrap_or_else(|| panic!("no layer {name}"))
    }

    const NESTED: &str = "A G(B H(C D)) E";

    /// `A G(B H(C D)) E`: vector layers A to E, groups G and H.
    fn nested() -> Project {
        let mut p = Project::new("t");
        let h = Layer::group("H", vec![layer("C"), layer("D")]);
        p.layers = vec![
            layer("A"),
            Layer::group("G", vec![layer("B"), h]),
            layer("E"),
        ];
        assert_eq!(tree(&p), NESTED);
        p
    }

    /// Run `cmd`, check the tree, then undo, redo and undo again.
    fn round_trip(p: &mut Project, cmd: Box<dyn Command>, expected: &str) {
        let before = p.clone();
        let mut h = History::new();
        h.execute(p, cmd).unwrap();
        assert_eq!(tree(p), expected);
        let after = p.clone();
        h.undo(p).unwrap();
        assert_eq!(content(p), content(&before), "undo restores the tree");
        h.redo(p).unwrap();
        assert_eq!(
            content(p),
            content(&after),
            "redo gives the same tree, ids included"
        );
        h.undo(p).unwrap();
        assert_eq!(content(p), content(&before));
    }

    #[test]
    fn move_layer_within_and_across_groups() {
        let mut p = nested();
        let (e, c, d, g, h) = (
            id(&p, "E"),
            id(&p, "C"),
            id(&p, "D"),
            id(&p, "G"),
            id(&p, "H"),
        );
        let cases = [
            (e, Some(h), 0, "A G(B H(E C D))"),
            (c, None, 0, "C A G(B H(D)) E"),
            (c, Some(h), 1, "A G(B H(D C)) E"),
            (d, Some(h), 0, "A G(B H(D C)) E"),
            (h, None, 99, "A G(B) E H(C D)"),
            (g, None, 2, "A E G(B H(C D))"),
            (id(&p, "A"), Some(g), 1, "G(B A H(C D)) E"),
        ];
        for (layer, parent, index, expected) in cases {
            round_trip(
                &mut p,
                Box::new(MoveLayer::new(layer, parent, index)),
                expected,
            );
            assert_eq!(tree(&p), NESTED);
        }
    }

    #[test]
    fn move_layer_refuses_impossible_moves() {
        let mut p = nested();
        let mut h = History::new();
        let (b, g) = (id(&p, "B"), id(&p, "G"));
        for (layer, parent, message) in [
            (
                g,
                Some(g),
                "cannot move group “G” into itself or a group inside it",
            ),
            (
                g,
                Some(id(&p, "H")),
                "cannot move group “G” into itself or a group inside it",
            ),
            (id(&p, "A"), Some(b), "layer “B” is not a group"),
        ] {
            let err = h
                .execute(&mut p, Box::new(MoveLayer::new(layer, parent, 0)))
                .unwrap_err();
            assert_eq!(err.to_string(), message);
        }
        assert!(matches!(
            h.execute(&mut p, Box::new(MoveLayer::new(LayerId::new(), None, 0))),
            Err(CommandError::LayerNotFound(_))
        ));
        assert!(matches!(
            h.execute(&mut p, Box::new(MoveLayer::new(b, Some(LayerId::new()), 0))),
            Err(CommandError::LayerNotFound(_))
        ));
        assert_eq!(tree(&p), NESTED);
        assert!(!h.can_undo(), "failed moves are not recorded");
    }

    #[test]
    fn group_layers_at_the_first_in_drawing_order() {
        let mut p = nested();
        let (a, b, c, d, e, g) = (
            id(&p, "A"),
            id(&p, "B"),
            id(&p, "C"),
            id(&p, "D"),
            id(&p, "E"),
            id(&p, "G"),
        );
        let cases = [
            (vec![d, b], "A G(N(B D) H(C)) E"),
            (vec![e, a], "N(A E) G(B H(C D))"),
            (vec![c], "A G(B H(N(C) D)) E"),
            // C is in G, so it goes along with it.
            (vec![e, c, g, c], "A N(G(B H(C D)) E)"),
            (vec![a, d], "N(A D) G(B H(C)) E"),
        ];
        for (ids, expected) in cases {
            let cmd = GroupLayers::new(ids, "N");
            let group = cmd.group_id;
            round_trip(&mut p, Box::new(cmd), expected);
            assert!(p.layer(group).is_none());
        }

        let mut h = History::new();
        let cmd = GroupLayers::new(vec![b, d], "N");
        let group = cmd.group_id;
        h.execute(&mut p, Box::new(cmd)).unwrap();
        assert_eq!(p.layer(group).unwrap().name, "N");
        h.undo(&mut p).unwrap();
        h.redo(&mut p).unwrap();
        assert_eq!(p.locate(group), Some((Some(g), 0)), "redo keeps the id");

        let err = h
            .execute(&mut p, Box::new(GroupLayers::new(Vec::new(), "N")))
            .unwrap_err();
        assert_eq!(err.to_string(), "no layers to group");
        assert!(matches!(
            h.execute(
                &mut p,
                Box::new(GroupLayers::new(vec![a, LayerId::new()], "N"))
            ),
            Err(CommandError::LayerNotFound(_))
        ));
        assert_eq!(h.undo_label(), Some("Group layers"));
    }

    #[test]
    fn ungroup_layers_in_place() {
        let mut p = nested();
        let (b, g, h) = (id(&p, "B"), id(&p, "G"), id(&p, "H"));
        round_trip(&mut p, Box::new(UngroupLayers::new(h)), "A G(B C D) E");
        round_trip(&mut p, Box::new(UngroupLayers::new(g)), "A B H(C D) E");
        let empty = Layer::group("Empty", Vec::new());
        let empty_id = empty.id;
        p.layers.insert(1, empty);
        round_trip(&mut p, Box::new(UngroupLayers::new(empty_id)), NESTED);

        let mut history = History::new();
        let err = history
            .execute(&mut p, Box::new(UngroupLayers::new(b)))
            .unwrap_err();
        assert_eq!(err.to_string(), "layer “B” is not a group");
        assert!(!history.can_undo());
    }

    #[test]
    fn remove_nested_layer_restores_position() {
        let mut p = nested();
        let (c, h) = (id(&p, "C"), id(&p, "H"));
        round_trip(&mut p, Box::new(RemoveLayer::new(c)), "A G(B H(D)) E");
        round_trip(&mut p, Box::new(RemoveLayer::new(h)), "A G(B) E");
    }

    #[test]
    fn layer_properties_undo_redo() {
        let mut p = nested();
        let mut h = History::new();
        let c = id(&p, "C");
        let before = p.clone();
        h.execute(&mut p, Box::new(SetLayerOpacity::new(c, 0.25)))
            .unwrap();
        h.execute(&mut p, Box::new(SetLayerBlend::new(c, BlendMode::Multiply)))
            .unwrap();
        h.execute(&mut p, Box::new(SetLayerLocked::new(c, true)))
            .unwrap();
        h.execute(
            &mut p,
            Box::new(SetLayerScaleRange::new(c, Some(1e6), Some(5e7))),
        )
        .unwrap();
        let after = p.clone();
        let layer = p.layer(c).unwrap();
        assert_eq!(layer.opacity, 0.25);
        assert_eq!(layer.blend, BlendMode::Multiply);
        assert!(layer.locked);
        assert_eq!((layer.min_scale, layer.max_scale), (Some(1e6), Some(5e7)));

        let labels: Vec<_> = (0..4).map(|_| h.undo(&mut p).unwrap().unwrap()).collect();
        assert_eq!(
            labels,
            [
                "Change scale range",
                "Lock layer",
                "Change blend mode",
                "Change opacity"
            ]
        );
        assert_eq!(content(&p), content(&before));
        for _ in 0..4 {
            h.redo(&mut p).unwrap();
        }
        assert_eq!(content(&p), content(&after));
        assert_eq!(SetLayerLocked::new(c, false).label(), "Unlock layer");
        assert!(matches!(
            h.execute(&mut p, Box::new(SetLayerOpacity::new(LayerId::new(), 0.5))),
            Err(CommandError::LayerNotFound(_))
        ));
    }

    #[test]
    fn assistant_protection_command_applies_reverts_and_labels() {
        let mut p = nested();
        let mut h = History::new();
        let c = id(&p, "C");
        let protect = SetLayerAssistantProtection::new(c, true);
        assert_eq!(
            protect.write_targets(),
            vec![WriteTarget {
                layer_id: Some(c),
                path: "/assistant_protected".into()
            }]
        );
        h.execute(&mut p, Box::new(protect)).unwrap();
        assert!(p.layer(c).unwrap().assistant_protected);
        assert!(!p.layer(c).unwrap().locked, "protection is not a lock");
        assert_eq!(
            h.undo(&mut p).unwrap().unwrap(),
            "Protect layer from assistant"
        );
        assert!(!p.layer(c).unwrap().assistant_protected);
        h.redo(&mut p).unwrap();
        assert!(p.layer(c).unwrap().assistant_protected);
        assert_eq!(
            SetLayerAssistantProtection::new(c, false).label(),
            "Allow assistant changes"
        );
    }

    /// The issue's acceptance case at the model level: 20 layers reordered,
    /// grouped, nested and ungrouped by a long deterministic sequence of
    /// commands; undoing every step walks back through the same trees, and
    /// redoing them all arrives at the same final tree, ids included.
    #[test]
    fn twenty_layer_reorder_round_trip() {
        let mut p = Project::new("t");
        p.layers = (0..20).map(|i| layer(&format!("L{i}"))).collect();
        let mut h = History::new();
        let mut states = vec![p.clone()];
        // A small LCG, so the sequence is the same on every run.
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        let mut next = |n: usize| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            ((seed >> 33) as usize) % n.max(1)
        };
        let all_ids = |p: &Project| {
            fn walk(layers: &[Layer], out: &mut Vec<LayerId>) {
                for l in layers {
                    out.push(l.id);
                    if let Some(c) = l.children() {
                        walk(c, out);
                    }
                }
            }
            let mut out = Vec::new();
            walk(&p.layers, &mut out);
            out
        };
        let mut groups = 0;
        let mut refused = 0;
        for step in 0..200 {
            let ids = all_ids(&p);
            let target = ids[next(ids.len())];
            let cmd: Box<dyn Command> = match step % 10 {
                0 | 5 => {
                    let others = [target, ids[next(ids.len())], ids[next(ids.len())]];
                    groups += 1;
                    Box::new(GroupLayers::new(others.to_vec(), format!("G{groups}")))
                }
                7 => Box::new(UngroupLayers::new(target)),
                _ => {
                    let group_ids: Vec<LayerId> = ids
                        .iter()
                        .copied()
                        .filter(|i| p.layer(*i).unwrap().is_group())
                        .collect();
                    let parent = match next(group_ids.len() + 1) {
                        0 => None,
                        i => Some(group_ids[i - 1]),
                    };
                    let len = p.children_of(parent).map_or(0, Vec::len);
                    Box::new(MoveLayer::new(target, parent, next(len + 1)))
                }
            };
            match h.execute(&mut p, cmd) {
                Ok(()) => states.push(p.clone()),
                Err(_) => refused += 1,
            }
        }
        let leaves = |p: &Project| {
            all_ids(p)
                .into_iter()
                .filter(|i| !p.layer(*i).unwrap().is_group())
                .count()
        };
        assert_eq!(leaves(&p), 20, "no layer lost or duplicated");
        assert!(states.len() > 150, "{} steps applied", states.len() - 1);
        assert!(refused > 0, "some moves into a group's own subtree");
        assert!(
            p.layers
                .iter()
                .any(|l| l.children().is_some_and(|c| c.iter().any(Layer::is_group))),
            "the sequence nests groups: {}",
            tree(&p)
        );

        let last = states.pop().unwrap();
        while let Some(expected) = states.pop() {
            h.undo(&mut p).unwrap();
            assert_eq!(content(&p), content(&expected));
        }
        assert!(!h.can_undo());
        while h.can_redo() {
            h.redo(&mut p).unwrap();
        }
        assert_eq!(content(&p), content(&last));
    }
}

mod terrain;
pub use terrain::{ApplyTerrainEdit, SetTerrainPreset};

// Refresh a catalog layer (#360): its table, source record and overrides in one step.
mod layer_source;
pub use layer_source::SetLayerSource;

// Replace, relink or materialise a terrain layer's DEM (#318): its sources,
// managed files and source record in one step.
mod terrain_source;
pub use terrain_source::{SetTerrainSource, TerrainSourceChangeKind};

// Pages and their artwork (#837): each command one exact, revertible step.
mod art;
mod terrain_frame;
pub use art::{
    AddArt, AddPage, ArtPatch, DEFAULT_STROKE_WIDTH_PT, FontPatch, PagePatch, RemoveArt,
    RemovePage, SetArt, SetArtLock, SetPage,
};
pub use terrain_frame::{SetTerrainFrame, SetTerrainLabel};

mod page_lifecycle;
pub use page_lifecycle::{MovePage, SetFrameScopes};

// Stacking order of a page's artwork (#846).
mod art_order;
pub use art_order::{ArtOrder, ReorderArt};

// Document swatches and the paints linked to them (#854).
mod color;
pub use color::{AddSwatch, PaintSlot, RemoveSwatch, SetSwatch, SwatchPatch};

// A node's appearance stack of fill and stroke slots (#866).
mod art_appearance;
pub use art_appearance::SetArtAppearance;
// Groups of page artwork (#855): group, ungroup and move into or out of one.
mod art_group;
pub use art_group::{FreezeArt, GroupArt, ReparentArt, UngroupArt, UpdateRouteProfile};
mod art_transfer;
pub use art_transfer::TransferDefinitions;
mod art_clipboard;
pub use art_clipboard::PasteArtwork;
// Per-frame layer overrides (#859): one layer's visibility and labels in
// one map frame, one exact, revertible step.
mod frame_override;
pub use frame_override::SetFrameOverride;
// A map frame's graticules and projected grids (#872), one exact step.
mod frame_grid;
pub use frame_grid::SetFrameGrids;
// A group's clip (#879): make, change or release a clipping group.
mod art_clip;
pub use art_clip::SetGroupClip;
// Path booleans and compound paths (#873): operands replaced by a result.
mod art_boolean;
pub use art_boolean::CombineArt;
// The document's colour profiles: assign and convert (#860).
mod color_profile;
pub use color_profile::{AssignProfile, ColorRewrite, ConvertProfile};
// Paragraph and character styles and the text that uses them (#867).
mod text_style;
pub use text_style::{AddTextStyle, RemoveTextStyle, SetTextStyle, TextStylePatch, restyled_by};

// A group's soft mask (#882): make, change or release a masked group.
mod art_mask;
pub use art_mask::SetGroupMask;
// One feature's fill, stroke, hidden and offset override (#876).
mod feature_override;
pub use feature_override::{SetFeatureOverride, SwapCoverageDrawing};

// Keep, relink or reset a feature override a refresh held back (#883).
mod feature_override_conflict;
pub use feature_override_conflict::{ConflictResolution, ResolveFeatureOverrideConflict};

// Reusable artwork and graphic styles (#890).
mod library;
pub use library::{EditLibrary, LibraryEdit, LibraryResult, library_users};
