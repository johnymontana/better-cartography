//! Document identity, project revision and change events (#496).
//!
//! The project carries a stable [`DocumentId`] and a revision that every
//! commit bumps by one ([`carto_core::command::History`]); each layer has
//! the revision of the last commit that touched it. After each commit the
//! session logs what changed, and [`Session::take_change_events`] hands
//! those entries out as [`ChangeEvent`]s stamped with the origin the caller
//! declared ([`Session::set_change_origin`]): the session never guesses who
//! made a change. `data_revision` (the database version the scene cache
//! keys on) is a different, unrelated counter.

pub use carto_core::command::ChangeFacet;
use carto_core::command::{ChangeSet, CommitKind};
use carto_core::{DocumentId, Layer, LayerId};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{Session, SessionError};

/// Who made a change: declared by the caller, never inferred.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ChangeOrigin {
    /// The user, through the app's own controls.
    #[default]
    Manual,
    /// The in-app agent.
    Agent,
    /// The `carto` command line.
    Cli,
}

/// How a commit came about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ChangeKind {
    Apply,
    Undo,
    Redo,
}

impl From<CommitKind> for ChangeKind {
    fn from(kind: CommitKind) -> Self {
        match kind {
            CommitKind::Apply => ChangeKind::Apply,
            CommitKind::Undo => ChangeKind::Undo,
            CommitKind::Redo => ChangeKind::Redo,
        }
    }
}

/// A layer a commit touched, with its new revision (the commit's).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ChangedLayer {
    pub id: LayerId,
    pub revision: u64,
    pub facets: Vec<ChangeFacet>,
}

/// One committed change (an apply, an undo or a redo) and what it touched.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ChangeEvent {
    /// The project revision the commit produced.
    pub revision: u64,
    pub origin: ChangeOrigin,
    pub kind: ChangeKind,
    /// The undo step's label.
    pub label: String,
    /// Document facets changed; all of them when a command did not say.
    pub document: Vec<ChangeFacet>,
    /// Layers changed, in id order.
    pub layers: Vec<ChangedLayer>,
    /// The agent change-set (#44) the commit belongs to: its operation id,
    /// or `<operation id>/revert` for its compensating revert. Omitted for
    /// a manual edit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<String>,
}

/// Host-only publication bookkeeping accompanies the unchanged model/CLI event.
/// A JSON-decoded ChangeEvent cannot supply or reconstruct a native undo step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeChangeEvent {
    pub event: ChangeEvent,
    pub history: carto_core::command::HistoryStackEffect,
}

impl ChangeEvent {
    fn new(
        revision: u64,
        origin: ChangeOrigin,
        kind: ChangeKind,
        label: String,
        changes: ChangeSet,
        operation_id: Option<String>,
    ) -> Self {
        ChangeEvent {
            operation_id,
            revision,
            origin,
            kind,
            label,
            document: changes.document.into_iter().collect(),
            layers: changes
                .layers
                .into_iter()
                .map(|(id, facets)| ChangedLayer {
                    id,
                    revision,
                    facets: facets.into_iter().collect(),
                })
                .collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayerRevision {
    pub id: LayerId,
    pub revision: u64,
}

/// The document's identity and revisions, for `carto describe` and the
/// FFI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentInfo {
    pub document_id: DocumentId,
    pub parent_document_id: Option<DocumentId>,
    pub revision: u64,
    pub schema_version: u32,
    pub name: String,
    pub crs: String,
    /// Every layer, groups and what is in them included, in drawing order
    /// (a depth-first walk of the tree, bottom first).
    pub layers: Vec<LayerRevision>,
}

impl Session {
    pub fn document_id(&self) -> DocumentId {
        self.project.document_id
    }

    /// The document this one was copied from by Save As, if any.
    pub fn parent_document_id(&self) -> Option<DocumentId> {
        self.project.parent_document_id
    }

    /// The project revision: +1 on every committed change, undo and redo.
    pub fn revision(&self) -> u64 {
        self.project.revision
    }

    /// The revision of the last commit that touched layer `id`, or the
    /// revision the document had when this session loaded it.
    pub fn layer_revision(&self, id: &str) -> Result<u64, SessionError> {
        Ok(self.history.layer_revision(self.existing_layer(id)?))
    }

    pub fn document_info(&self) -> DocumentInfo {
        fn walk(
            history: &carto_core::command::History,
            layers: &[Layer],
            out: &mut Vec<LayerRevision>,
        ) {
            for layer in layers {
                out.push(LayerRevision {
                    id: layer.id,
                    revision: history.layer_revision(layer.id),
                });
                if let Some(children) = layer.children() {
                    walk(history, children, out);
                }
            }
        }
        let mut layers = Vec::new();
        walk(&self.history, &self.project.layers, &mut layers);
        DocumentInfo {
            document_id: self.project.document_id,
            parent_document_id: self.project.parent_document_id,
            revision: self.project.revision,
            schema_version: self.project.schema_version,
            name: self.project.name.clone(),
            crs: self.project.crs.to_auth_string(),
            layers,
        }
    }

    /// Declare who makes the changes from now on. A new session starts at
    /// [`ChangeOrigin::Manual`]; the agent runtime sets `Agent` around its
    /// commits and `Manual` after them, the CLI always `Cli`.
    pub fn set_change_origin(&mut self, origin: ChangeOrigin) {
        self.change_origin = origin;
        self.history.set_origin(match origin {
            ChangeOrigin::Manual => carto_core::command::HistoryOrigin::Manual,
            ChangeOrigin::Agent => carto_core::command::HistoryOrigin::Agent,
            ChangeOrigin::Cli => carto_core::command::HistoryOrigin::Cli,
        });
    }

    pub fn change_origin(&self) -> ChangeOrigin {
        self.change_origin
    }

    /// The change events of the commits since the last call, in commit
    /// order, stamped with the origin declared now.
    pub fn take_change_events(&mut self) -> Vec<ChangeEvent> {
        self.take_native_change_events()
            .into_iter()
            .map(|entry| entry.event)
            .collect()
    }

    /// Native consumers preserve actual stack movement without extending any
    /// model argument/result schema. The origin is declared by the caller.
    pub fn take_native_change_events(&mut self) -> Vec<NativeChangeEvent> {
        self.approvals.prune_revision(self.revision());
        let origin = self.change_origin;
        let events: Vec<NativeChangeEvent> = self
            .history
            .take_committed()
            .into_iter()
            .map(|c| NativeChangeEvent {
                event: ChangeEvent::new(
                    c.revision,
                    origin,
                    c.kind.into(),
                    c.label,
                    c.changes,
                    c.operation_id,
                ),
                history: c.history,
            })
            .collect();
        // #323: the recent-changes ring and stale-selection marking.
        self.context
            .observe(events.iter().map(|entry| &entry.event), &self.project);
        events
    }

    /// Whether a history transaction is open; never true between two calls
    /// into the session (the FFI asserts it).
    pub fn history_is_open(&self) -> bool {
        self.history.is_open()
    }

    /// Refuse with [`SessionError::StaleRevision`] when `expected` is given
    /// and the project is at another revision.
    pub fn check_revision(&self, expected: Option<u64>) -> Result<(), SessionError> {
        stale(expected, self.project.revision)
    }

    /// [`check_revision`](Self::check_revision) for one layer's revision.
    pub fn check_layer_revision(
        &self,
        id: &str,
        expected: Option<u64>,
    ) -> Result<(), SessionError> {
        stale(expected, self.layer_revision(id)?)
    }

    /// Keep the revision moving forward when this session replaces one of
    /// the same document (`document`, at `revision`). A revert reopens the
    /// saved file, whose revision may be one a caller already saw with
    /// other content, so the replacement continues one past the higher of
    /// the two, every layer reports that revision, and it is one change
    /// event: kind `apply`, label "Replace document", every document facet
    /// and no layer list, which consumers read as "anything may have
    /// changed" (re-read the document). A different document keeps its
    /// own revision and is no event: an observer reads `document_id` and
    /// `revision` after opening one.
    pub fn continue_revision(&mut self, document: DocumentId, revision: u64) {
        self.invalidate_agent_runs();
        // A change-set prepared against the replaced document never commits
        // onto its replacement (#44).
        self.changesets.document_replaced();
        if self.project.document_id != document {
            return;
        }
        let base = self.project.revision.max(revision);
        self.project.revision = base;
        let previous_ordering = self.history.native_history_control();
        let origin = self.change_origin();
        self.history = carto_core::command::History::new_at(base + 1);
        self.history.inherit_native_ordering(&previous_ordering);
        self.set_change_origin(origin);
        self.history.note_external_change(
            &mut self.project,
            "Replace document",
            ChangeSet::whole_document(),
        );
    }

    /// Give the document a new identity, the old one becoming its parent
    /// (Save As, #324). Bumps the revision with one event (document facet
    /// `document`) and records no undo step: undo never gives a copy back
    /// its original's identity.
    pub fn fork_document_identity(&mut self) -> DocumentId {
        let id = DocumentId::new();
        if self.set_document_identity(id) {
            id
        } else {
            self.document_id()
        }
    }

    /// Become document `id`, the current one becoming its parent: the
    /// commit [`fork_document_identity`](Self::fork_document_identity)
    /// and [`adopt_document_identity`](Self::adopt_document_identity) make.
    pub(crate) fn set_document_identity(&mut self, id: DocumentId) -> bool {
        let epoch = self.agent_epoch.clone();
        if epoch.is_invalidated() {
            return false;
        }
        // Prepare every variable-sized owner/history update outside admission.
        // Session serialization preserves these indices and project/History basis.
        let fork = self
            .changesets
            .prepare_document_fork(&self.project.document_id.to_string(), &id.to_string());
        let mut approvals = self.approvals.clone();
        approvals.invalidate_trusted();
        let next_epoch = std::sync::Arc::new(crate::agent_control::AgentEpoch::default());
        let history = self.history.prepare_external_change(
            &self.project,
            "New document identity",
            ChangeSet::document(ChangeFacet::Document),
        );
        #[cfg(test)]
        if let Some(gate) = self.native_identity_before_publication.take() {
            gate.wait();
            gate.wait();
        }
        let publication = epoch.publication();
        if epoch.is_invalidated() {
            drop(publication);
            return false;
        }
        let displaced_fork = self.changesets.publish_document_fork(fork);
        let displaced_approvals = std::mem::replace(&mut self.approvals, approvals);
        self.project.parent_document_id = Some(self.project.document_id);
        self.project.document_id = id;
        let displaced_history = self
            .history
            .publish_external_change(&mut self.project, history);
        let displaced_epoch = std::mem::replace(&mut self.agent_epoch, next_epoch);
        let displaced_proposals = std::mem::take(&mut self.proposals);
        epoch.mark_invalidated();
        drop(publication);
        epoch.finish_invalidation();
        drop((
            displaced_fork,
            displaced_approvals,
            displaced_history,
            displaced_epoch,
            displaced_proposals,
        ));
        // The real issued write can still report completion; only new source
        // metadata/admission is refused when Close wins publication.
        self.sync_job_journal();
        true
    }
}

/// Project JSON without its revision, for tests comparing a document's
/// content across commits (an undo restores the content, not the revision).
#[cfg(test)]
pub(crate) fn content_json(json: &str) -> serde_json::Value {
    let mut value: serde_json::Value = serde_json::from_str(json).expect("project JSON");
    value
        .as_object_mut()
        .expect("a project object")
        .remove("revision");
    value
}

/// [`content_json`] for a [`carto_core::Project`].
#[cfg(test)]
pub(crate) fn content(project: &carto_core::Project) -> carto_core::Project {
    carto_core::Project {
        revision: 0,
        ..project.clone()
    }
}

fn stale(expected: Option<u64>, actual: u64) -> Result<(), SessionError> {
    match expected {
        Some(expected) if expected != actual => {
            Err(SessionError::StaleRevision { expected, actual })
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::Project;
    use carto_core::command::{Command, CommandError};

    const SQUARE: &str = r#"{"type": "FeatureCollection", "features": [{"type": "Feature",
        "properties": {"name": "a"}, "geometry": {"type": "Polygon",
        "coordinates": [[[0, 0], [1, 0], [1, 1], [0, 1], [0, 0]]]}}]}"#;

    fn square(dir: &tempfile::TempDir) -> std::path::PathBuf {
        let path = dir.path().join("square.geojson");
        std::fs::write(&path, SQUARE).unwrap();
        path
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
    fn events_carry_the_declared_origin_and_kind_in_commit_order() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = Session::new("t");
        assert_eq!((s.revision(), s.change_origin()), (0, ChangeOrigin::Manual));
        let layer = s.import_vector(&square(&dir), Some("Square")).unwrap();
        let id: LayerId = layer.id.parse().unwrap();
        let import = s.take_change_events();
        assert_eq!(import.len(), 1, "an import is one commit");
        assert_eq!(import[0].origin, ChangeOrigin::Manual);
        assert_eq!(import[0].revision, 1);
        assert!(import[0].layers.iter().any(|l| l.id == id));

        s.set_change_origin(ChangeOrigin::Agent);
        s.set_layer_visibility(&layer.id, false).unwrap();
        s.undo().unwrap();
        s.redo().unwrap();
        let events = s.take_change_events();
        assert_eq!(
            events
                .iter()
                .map(|e| (e.revision, e.kind, e.origin))
                .collect::<Vec<_>>(),
            [
                (2, ChangeKind::Apply, ChangeOrigin::Agent),
                (3, ChangeKind::Undo, ChangeOrigin::Agent),
                (4, ChangeKind::Redo, ChangeOrigin::Agent),
            ]
        );
        for e in &events {
            assert_eq!(e.label, "Hide layer");
            assert!(e.document.is_empty());
            assert_eq!(
                e.layers,
                [ChangedLayer {
                    id,
                    revision: e.revision,
                    facets: vec![ChangeFacet::Tree]
                }]
            );
        }
        assert!(s.take_change_events().is_empty(), "drained once");
        assert_eq!(s.layer_revision(&layer.id).unwrap(), 4);

        let json = serde_json::to_value(&events[0]).unwrap();
        assert_eq!(json["origin"], "agent");
        assert_eq!(json["kind"], "apply");
        assert_eq!(json["layers"][0]["facets"][0], "tree");
        assert_eq!(json["layers"][0]["id"], layer.id);
        let back: ChangeEvent = serde_json::from_value(json).unwrap();
        assert_eq!(back, events[0]);

        s.set_change_origin(ChangeOrigin::Cli);
        s.set_crs("EPSG:8857").unwrap();
        let crs = s.take_change_events();
        assert_eq!(crs.len(), 1, "projection and view are one commit");
        assert_eq!(crs[0].origin, ChangeOrigin::Cli);
        assert_eq!(crs[0].label, "Change projection");
        assert_eq!(crs[0].document, [ChangeFacet::View, ChangeFacet::Document]);
        assert!(!s.history_is_open());
    }

    #[test]
    fn no_ops_and_reads_bump_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = Session::new("t");
        let layer = s.import_vector(&square(&dir), None).unwrap();
        s.take_change_events();
        let revision = s.revision();
        let crs = s.crs();
        assert!(!s.set_crs(&crs).unwrap(), "already in that CRS");
        let style = s.style_json(&layer.id).unwrap();
        assert!(!s.set_style_json(&layer.id, &style).unwrap(), "same style");
        let _ = s.project_json().unwrap();
        let _ = s.document_info();
        let _ = s.layer_revision(&layer.id).unwrap();
        // Nothing to undo after undoing everything: nothing committed.
        assert_eq!(s.revision(), revision);
        assert!(s.take_change_events().is_empty());
        s.undo().unwrap();
        assert!(s.undo().unwrap().is_none());
        assert_eq!(s.revision(), revision + 1);
        assert!(s.layer_revision("not-a-layer").is_err());
    }

    #[test]
    fn a_failed_import_changes_no_revision_and_opens_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = square(&dir);
        let mut s = Session::new("t");
        s.import_vector(&path, Some("First")).unwrap();
        s.take_change_events();
        let (revision, info) = (s.revision(), s.document_info());
        s.import_failure = Some(Box::new(Fails));
        assert!(s.import_vector(&path, Some("Second")).is_err());
        assert_eq!(s.revision(), revision);
        assert_eq!(s.document_info(), info);
        assert!(s.take_change_events().is_empty());
        assert!(!s.history_is_open());
    }

    #[test]
    fn save_and_reopen_continue_the_revision() {
        let dir = tempfile::tempdir().unwrap();
        let path = square(&dir);
        let package = dir.path().join("Map.bcarto");
        let mut s = Session::new("t");
        let a = s.import_vector(&path, Some("A")).unwrap();
        let b = s.import_vector(&path, Some("B")).unwrap();
        s.rename_layer(&a.id, "A2").unwrap();
        assert_eq!(s.revision(), 3);
        s.save_package(&package).unwrap();
        let id = s.document_id();

        let mut s = Session::open_package(&package).unwrap();
        assert_eq!((s.document_id(), s.revision()), (id, 3));
        assert_eq!(s.layer_revision(&a.id).unwrap(), 3);
        assert_eq!(s.layer_revision(&b.id).unwrap(), 3, "the opened revision");
        s.set_layer_visibility(&b.id, false).unwrap();
        assert_eq!(s.revision(), 4);
        assert_eq!(
            (
                s.layer_revision(&a.id).unwrap(),
                s.layer_revision(&b.id).unwrap()
            ),
            (3, 4)
        );
        assert_eq!(s.take_change_events()[0].revision, 4);

        // The app replaces the project from the package's JSON: the same.
        let json = s.project_json().unwrap();
        let mut app = Session::new("app");
        app.load_project_json(&json).unwrap();
        assert_eq!((app.document_id(), app.revision()), (id, 4));
        assert_eq!(app.layer_revision(&a.id).unwrap(), 4);
        assert!(
            app.take_change_events().is_empty(),
            "a replacement is no event"
        );

        // Reverting to the saved file (revision 3) after reaching 4 moves on
        // to 5, never back to a revision seen with other content.
        let saved = std::fs::read_to_string(package.join("project.json")).unwrap();
        app.load_project_json(&saved).unwrap();
        assert_eq!((app.document_id(), app.revision()), (id, 5));
        assert_eq!(app.layer_revision(&b.id).unwrap(), 5);
        // Replacing the same document is one whole-document event.
        let replaced = app.take_change_events();
        assert_eq!(replaced.len(), 1);
        assert_eq!(
            (
                replaced[0].revision,
                replaced[0].kind,
                replaced[0].label.as_str()
            ),
            (5, ChangeKind::Apply, "Replace document")
        );
        assert_eq!(replaced[0].document, ChangeFacet::ALL);
        assert!(replaced[0].layers.is_empty());
        // A saved revision above the current one moves on from it.
        let mut ahead: serde_json::Value = serde_json::from_str(&saved).unwrap();
        ahead["revision"] = 40.into();
        app.load_project_json(&ahead.to_string()).unwrap();
        assert_eq!(app.revision(), 41);
        assert_eq!(app.take_change_events()[0].revision, 41);
        let mut reopened = Session::open_package(&package).unwrap();
        assert_eq!(reopened.revision(), 3);
        reopened.continue_revision(id, 5);
        assert_eq!(reopened.revision(), 6);
        reopened.continue_revision(DocumentId::new(), 99);
        assert_eq!(reopened.revision(), 6, "another document keeps its own");
    }

    #[test]
    fn forking_the_identity_keeps_the_old_one_as_parent() {
        let mut s = Session::new("t");
        let original = s.document_id();
        assert_eq!(s.parent_document_id(), None);
        let copy = s.fork_document_identity();
        assert_ne!(copy, original);
        assert_eq!(s.document_id(), copy);
        assert_eq!(s.parent_document_id(), Some(original));
        assert_eq!(s.revision(), 1);
        assert!(!s.can_undo(), "not undoable");
        let events = s.take_change_events();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].kind, ChangeKind::Apply);
        assert_eq!(events[0].document, [ChangeFacet::Document]);
        assert!(events[0].layers.is_empty());
        let info = s.document_info();
        assert_eq!(
            (info.document_id, info.parent_document_id, info.revision),
            (copy, Some(original), 1)
        );
        let json: serde_json::Value = serde_json::from_str(&s.project_json().unwrap()).unwrap();
        assert_eq!(json["parent_document_id"], original.to_string());
    }

    /// Save As writes a copy with its own identity and the session takes it
    /// on only when told the save succeeded; Save To and a failed Save As
    /// leave the open document's identity alone.
    #[test]
    fn a_saved_copy_gets_its_own_identity_and_only_an_adopted_one_changes_the_session() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = Session::new("t");
        s.import_vector(&square(&dir), None).unwrap();
        s.take_change_events();
        let (original, revision) = (s.document_id(), s.revision());
        let contents = s
            .complete_package_write(s.snapshot_package_write().unwrap().prepare().unwrap())
            .unwrap();
        assert_eq!(contents.project().document_id, original);
        let copy = contents.with_new_document_identity().unwrap();
        let written = copy.project().clone();
        assert_ne!(written.document_id, original);
        assert_eq!(written.parent_document_id, Some(original));
        assert_eq!(written.revision, revision + 1);
        let package = dir.path().join("Copy.bcarto");
        copy.write_atomic(&package, None).unwrap();
        let reopened = Session::open_package(&package).unwrap();
        assert_eq!(
            (reopened.document_id(), reopened.parent_document_id()),
            (written.document_id, Some(original))
        );
        // Writing the copy changed nothing in the session (a failed Save
        // As or a Save To stops here).
        assert_eq!((s.document_id(), s.revision()), (original, revision));
        assert!(s.take_change_events().is_empty());

        // Adopting it (a Save As that succeeded) is the fork's commit.
        assert!(s.adopt_document_identity(&copy));
        assert_eq!(
            (s.document_id(), s.parent_document_id(), s.revision()),
            (written.document_id, Some(original), revision + 1)
        );
        let events = s.take_change_events();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].document, [ChangeFacet::Document]);
        assert!(!s.adopt_document_identity(&copy), "adopted once");
        // Contents of another session never relabel this one.
        let other = Session::new("other");
        let foreign = other
            .complete_package_write(other.snapshot_package_write().unwrap().prepare().unwrap())
            .unwrap()
            .with_new_document_identity()
            .unwrap();
        assert!(!s.adopt_document_identity(&foreign));
        assert_eq!(s.document_id(), written.document_id);
    }

    /// Column edits and joins change only their layer's data facet.
    #[test]
    fn data_commands_change_only_their_layer() {
        let dir = tempfile::tempdir().unwrap();
        let path = square(&dir);
        let mut s = Session::new("t");
        let a = s.import_vector(&path, Some("A")).unwrap();
        let b = s.import_vector(&path, Some("B")).unwrap();
        s.take_change_events();
        let b_revision = s.layer_revision(&b.id).unwrap();
        let only_a = |s: &mut Session| {
            let events = s.take_change_events();
            assert_eq!(events.len(), 1, "one commit");
            assert!(events[0].document.is_empty(), "{:?}", events[0]);
            assert_eq!(
                events[0]
                    .layers
                    .iter()
                    .map(|l| (l.id.to_string(), l.facets.clone()))
                    .collect::<Vec<_>>(),
                [(a.id.clone(), vec![ChangeFacet::Data])],
                "{}",
                events[0].label
            );
            assert_eq!(s.layer_revision(&a.id).unwrap(), s.revision());
            assert_eq!(s.layer_revision(&b.id).unwrap(), b_revision);
        };
        s.add_column(&a.id, "n", Some("INTEGER"), "1").unwrap();
        only_a(&mut s);
        s.set_column(&a.id, "n", "2").unwrap();
        only_a(&mut s);
        s.drop_column(&a.id, "n").unwrap();
        only_a(&mut s);
        let csv = dir.path().join("extra.csv");
        std::fs::write(&csv, "name,extra\na,7\n").unwrap();
        s.join_table(&a.id, &csv, "name", "name", None, None)
            .unwrap();
        only_a(&mut s);
        s.undo().unwrap();
        only_a(&mut s);
    }

    #[test]
    fn stale_revisions_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = Session::new("t");
        let layer = s.import_vector(&square(&dir), None).unwrap();
        s.check_revision(None).unwrap();
        s.check_revision(Some(1)).unwrap();
        let error = s.check_revision(Some(0)).unwrap_err();
        assert!(matches!(
            error,
            SessionError::StaleRevision {
                expected: 0,
                actual: 1
            }
        ));
        assert_eq!(
            error.to_string(),
            "document changed: expected revision 0, now 1"
        );
        s.set_view_extent(carto_core::Bbox::new(0.0, 0.0, 1.0, 1.0))
            .unwrap();
        assert_eq!(s.revision(), 2);
        // The layer is untouched by the view change: still at 1.
        s.check_layer_revision(&layer.id, Some(1)).unwrap();
        assert!(s.check_layer_revision(&layer.id, Some(2)).is_err());
        assert!(s.check_layer_revision("missing", None).is_err());
    }
}
