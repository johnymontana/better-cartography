//! File-backed package bridge. AppKit retains responsibility for its final
//! coordinated replacement; Rust supplies one immutable bounded content snapshot.
use crate::{Engine, EngineError};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

/// A fully loaded private package, not yet visible to a document or its history.
/// The native host decides whether its filesystem provenance requires a fork.
#[derive(uniffi::Object)]
pub struct PreparedPackageOpen {
    session: Mutex<Option<carto_session::Session>>,
    source: PathBuf,
}

#[uniffi::export]
impl PreparedPackageOpen {
    pub fn document_id(&self) -> Result<String, EngineError> {
        let session = self
            .session
            .lock()
            .map_err(|_| EngineError::Failed("package read lock poisoned".into()))?;
        session
            .as_ref()
            .map(|session| session.document_id().to_string())
            .ok_or_else(|| EngineError::Failed("package read was already consumed".into()))
    }

    /// Persist a Finder copy's identity before the native host exposes it.
    /// Any publication error consumes this preparation; it cannot be adopted.
    pub fn fork_identity_and_publish(&self) -> Result<(), EngineError> {
        let mut session = self.take_session()?;
        session.fork_document_identity();
        let snapshot = session.snapshot_package_write()?;
        let contents = session.complete_package_write(snapshot.prepare()?)?;
        contents.write_atomic(&self.source, contents.original_package_dir())?;
        session.record_package_write(&contents, self.source.clone());
        *self
            .session
            .lock()
            .map_err(|_| EngineError::Failed("package read lock poisoned".into()))? = Some(session);
        Ok(())
    }
}

impl PreparedPackageOpen {
    fn take_session(&self) -> Result<carto_session::Session, EngineError> {
        self.session
            .lock()
            .map_err(|_| EngineError::Failed("package read lock poisoned".into()))?
            .take()
            .ok_or_else(|| EngineError::Failed("package read was already consumed".into()))
    }
}

#[derive(uniffi::Object)]
pub struct PreparedPackageContents {
    pub(crate) contents: carto_session::PackageContents,
}

#[uniffi::export]
impl PreparedPackageContents {
    /// Write only the supplied candidate. No document/session mutex is held,
    /// and later edits cannot change this snapshot's model or leased files.
    pub fn write_contents(
        &self,
        destination: String,
        original: Option<String>,
    ) -> Result<(), EngineError> {
        self.contents
            .write_contents(Path::new(&destination), original.as_deref().map(Path::new))?;
        Ok(())
    }

    /// The same contents as a copy with its own identity, for Save As and
    /// Save To (#496): a new document id, this one's as its parent. The
    /// engine is not changed; after a Save As succeeds, pass the copy to
    /// `Engine.adopt_document_identity`.
    pub fn with_new_document_identity(&self) -> Result<Arc<PreparedPackageContents>, EngineError> {
        Ok(Arc::new(PreparedPackageContents {
            contents: self.contents.with_new_document_identity()?,
        }))
    }

    /// File grants referenced by these exact immutable contents. On a native
    /// Save As the host can retain the user's existing same-account grants.
    pub fn linked_image_bookmarks(&self) -> Vec<String> {
        let mut ids = std::collections::BTreeSet::new();
        for page in &self.contents.project().pages {
            for item in &page.items {
                carto_core::art::group::walk(item, &mut |node| {
                    if let carto_core::art::ArtKind::Image {
                        link: Some(link), ..
                    } = &node.kind
                    {
                        ids.insert(link.bookmark);
                    }
                });
            }
        }
        ids.into_iter().map(|id| id.to_string()).collect()
    }

    /// Use only for native copy operations, from this exact package snapshot.
    pub fn catalog_folder_bookmarks(&self) -> Vec<String> {
        self.contents
            .project()
            .catalog_sources
            .iter()
            .filter_map(|s| s.folder_bookmark)
            .map(|id| id.to_string())
            .collect()
    }

    /// The document id these contents write.
    pub fn document_id(&self) -> String {
        self.contents.project().document_id.to_string()
    }

    /// The project revision these contents write: what a reopened document
    /// reports as its revision. The conversation store records it as the
    /// saved revision (#324), so it must be the snapshot's, not the live
    /// engine's (an edit can land while the write runs).
    pub fn revision(&self) -> u64 {
        self.contents.project().revision
    }

    /// The parent document id these contents write, if any.
    pub fn parent_document_id(&self) -> Option<String> {
        self.contents
            .project()
            .parent_document_id
            .map(|id| id.to_string())
    }
}

#[uniffi::export]
impl Engine {
    /// Inspect the coordinated package without acquiring the document lock.
    /// The JSON report is identical to `carto package check --json`.
    pub fn package_compatibility(&self, path: String) -> Result<String, EngineError> {
        let report = carto_session::Session::package_compatibility(Path::new(&path))?;
        serde_json::to_string(&report).map_err(|e| EngineError::Failed(e.to_string()))
    }

    /// Load and validate without replacing the current document. All database
    /// and managed-asset ownership is private to this prepared session.
    pub fn prepare_package_open(
        &self,
        path: String,
    ) -> Result<Arc<PreparedPackageOpen>, EngineError> {
        let source =
            std::fs::canonicalize(&path).map_err(|error| EngineError::Failed(error.to_string()))?;
        let mut session = carto_session::Session::open_package(&source)?;
        // A migrated reload of the open package reports the open document's
        // id before the host registers it (#521).
        self.with(|current| current.inherit_legacy_identity(&mut session))?;
        Ok(Arc::new(PreparedPackageOpen {
            session: Mutex::new(Some(session)),
            source,
        }))
    }

    /// One adoption, after the host's filesystem identity transaction succeeds.
    /// A failed preparation/publication never retires the current document.
    pub fn adopt_package_open(
        &self,
        prepared: Arc<PreparedPackageOpen>,
    ) -> Result<(), EngineError> {
        self.replace_session(prepared.take_session()?)
    }

    /// Host-owned harness artifact (#331), with exclusive final publication.
    /// Capture/finish coherence uses the native snapshot path; domain I/O and
    /// absent-target checks remain in PackageContents. No inference grant.
    pub fn save_new_package_snapshot(
        &self,
        path: String,
    ) -> Result<Arc<PreparedPackageContents>, EngineError> {
        let destination =
            std::path::absolute(&path).map_err(|error| EngineError::Failed(error.to_string()))?;
        let snapshot = self.with(|session| session.snapshot_package_write())?;
        let prepared = snapshot.prepare()?;
        let contents = self.with(|session| session.complete_package_write(prepared))?;
        contents.write_atomic_new(&destination)?;
        self.with(|session| {
            session.record_package_write(&contents, destination);
            Ok(())
        })?;
        Ok(Arc::new(PreparedPackageContents { contents }))
    }

    /// Capture only the native admission's exact document and revision. The
    /// expensive independent DB export remains outside the session mutex.
    pub fn prepare_package_write_for_document(
        &self,
        document_id: String,
        expected_revision: u64,
    ) -> Result<Arc<PreparedPackageContents>, EngineError> {
        let snapshot = self.with(|session| {
            session.snapshot_package_write_for_document(&document_id, expected_revision)
        })?;
        let prepared = snapshot.prepare()?;
        let contents = self.with(|session| session.complete_package_write(prepared))?;
        Ok(Arc::new(PreparedPackageContents { contents }))
    }

    /// Actual native writer retains the opaque epoch-bound issuance proof until
    /// this snapshot. The database export and AppKit write happen off lock.
    pub fn prepare_package_write_for_native_effect(
        &self,
        proof: Arc<crate::agent_control::NativeEffectProof>,
    ) -> Result<Arc<PreparedPackageContents>, EngineError> {
        let snapshot =
            self.with(|session| session.snapshot_package_write_for_native_effect(&proof.proof))?;
        let prepared = snapshot.prepare()?;
        let contents = self.with(|session| session.complete_package_write(prepared))?;
        Ok(Arc::new(PreparedPackageContents { contents }))
    }

    /// Call on a worker: short capture, independent DB export, short coherence
    /// check. The returned snapshot can outlive document close and Save As.
    pub fn prepare_package_write(&self) -> Result<Arc<PreparedPackageContents>, EngineError> {
        let snapshot = self.with(|session| session.snapshot_package_write())?;
        let prepared = snapshot.prepare()?;
        let contents = self.with(|session| session.complete_package_write(prepared))?;
        Ok(Arc::new(PreparedPackageContents { contents }))
    }
}

#[cfg(test)]
pub(crate) fn legacy_package(directory: &Path) -> PathBuf {
    let package = directory.join("legacy.bcarto");
    Engine::new()
        .save_package(package.to_string_lossy().into())
        .unwrap();
    let file = package.join("project.json");
    let mut json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    json["schema_version"] = 4.into();
    for key in ["document_id", "parent_document_id", "revision", "pages"] {
        json.as_object_mut().unwrap().remove(key);
    }
    std::fs::write(file, json.to_string()).unwrap();
    carto_testkit::unstamp_fixture(&package);
    package
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_compatibility_reports_torn_without_replacing_the_document() {
        let directory = tempfile::tempdir().unwrap();
        let package = directory.path().join("other.bcarto");
        let path = package.to_string_lossy().into_owned();
        let engine = Engine::new();
        Engine::new().save_package(path.clone()).unwrap();
        let before = engine.project_json().unwrap();
        std::fs::write(package.join("project.json"), "{").unwrap();
        let result = engine.package_compatibility(path.clone()).unwrap();
        let report: serde_json::Value = serde_json::from_str(&result).unwrap();
        assert_eq!(report["status"], "torn");
        assert!(engine.prepare_package_open(path).is_err());
        assert_eq!(before, engine.project_json().unwrap());
    }

    #[test]
    fn prepared_legacy_identity_cannot_survive_another_document() {
        let directory = tempfile::tempdir().unwrap();
        let package = legacy_package(directory.path());
        let engine = Engine::new();
        engine
            .open_package(package.to_string_lossy().into())
            .unwrap();
        engine.set_crs("EPSG:4326".into()).unwrap();
        let original = engine.document_id();
        let prepared = engine
            .prepare_package_open(package.to_string_lossy().into())
            .unwrap();
        assert_eq!(prepared.document_id().unwrap(), original);
        engine.new_project("Different current map".into()).unwrap();
        assert_ne!(engine.document_id(), original);
        let before = engine.project_json().unwrap();
        assert!(engine.adopt_package_open(prepared).is_err());
        assert_eq!(engine.project_json().unwrap(), before);
    }

    #[test]
    fn prepared_legacy_revert_reports_the_actual_identity_before_native_registration() {
        let directory = tempfile::tempdir().unwrap();
        let package = legacy_package(directory.path());
        let engine = Engine::new();
        let file = package.join("project.json");
        let source = std::fs::read_to_string(&file).unwrap();
        engine
            .open_package(package.to_string_lossy().into())
            .unwrap();
        let id = engine.document_id();
        let before = engine.project_json().unwrap();
        let prepared = engine
            .prepare_package_open(package.to_string_lossy().into())
            .unwrap();
        assert_eq!(prepared.document_id().unwrap(), id);
        assert_eq!(engine.project_json().unwrap(), before);
        engine.adopt_package_open(prepared).unwrap();
        assert_eq!((engine.document_id(), engine.revision()), (id, 1));
        assert_eq!(std::fs::read_to_string(file).unwrap(), source);
    }

    #[test]
    fn prepared_open_does_not_replace_current_document_until_adopted() {
        let directory = tempfile::tempdir().unwrap();
        let package = directory.path().join("source.bcarto");
        let source = Engine::new();
        source
            .save_package(package.to_string_lossy().into())
            .unwrap();
        let engine = Engine::new();
        let current_id = engine.document_id();
        engine.set_crs("EPSG:4326".into()).unwrap();
        let current = engine.project_json().unwrap();
        let prepared = engine
            .prepare_package_open(package.to_string_lossy().into())
            .unwrap();
        assert_eq!(prepared.document_id().unwrap(), source.document_id());
        assert_eq!(engine.project_json().unwrap(), current);
        assert_eq!(engine.document_id(), current_id);
        assert!(engine.can_undo());
        engine.adopt_package_open(prepared.clone()).unwrap();
        assert_eq!(engine.document_id(), source.document_id());
        assert!(engine.adopt_package_open(prepared).is_err());
    }

    #[test]
    #[cfg(target_vendor = "apple")]
    fn copy_open_publishes_existing_fork_contract_before_adoption() {
        let directory = tempfile::tempdir().unwrap();
        let package = directory.path().join("copy.bcarto");
        let source = Engine::new();
        source
            .save_package(package.to_string_lossy().into())
            .unwrap();
        let original_id = source.document_id();
        let original_revision = source.revision();
        let engine = Engine::new();
        let prepared = engine
            .prepare_package_open(package.to_string_lossy().into())
            .unwrap();
        prepared.fork_identity_and_publish().unwrap();
        let fork_id = prepared.document_id().unwrap();
        assert_ne!(fork_id, original_id);
        let disk = Engine::new();
        disk.open_package(package.to_string_lossy().into()).unwrap();
        assert_eq!(disk.document_id(), fork_id);
        assert_eq!(disk.parent_document_id(), Some(original_id));
        assert_eq!(disk.revision(), original_revision + 1);
        engine.adopt_package_open(prepared).unwrap();
        assert_eq!(engine.document_id(), fork_id);
        assert_eq!(engine.project_json().unwrap(), disk.project_json().unwrap());
        assert!(
            !engine.can_undo(),
            "Identity forks never add a document Undo step"
        );
    }

    #[test]
    fn failed_copy_publication_cannot_replace_or_be_adopted_into_current_document() {
        let directory = tempfile::tempdir().unwrap();
        let package = directory.path().join("copy.bcarto");
        let source = Engine::new();
        source
            .save_package(package.to_string_lossy().into())
            .unwrap();
        let engine = Engine::new();
        engine.set_crs("EPSG:4326".into()).unwrap();
        let current = engine.project_json().unwrap();
        let prepared = engine
            .prepare_package_open(package.to_string_lossy().into())
            .unwrap();
        // A conflicting file appears after the read. Atomic preparation must
        // refuse it, preserve that file, and retain the live document's Undo.
        std::fs::remove_dir_all(&package).unwrap();
        std::fs::write(&package, b"another writer owns this path").unwrap();
        assert!(prepared.fork_identity_and_publish().is_err());
        assert!(engine.adopt_package_open(prepared).is_err());
        assert_eq!(engine.project_json().unwrap(), current);
        assert_eq!(
            std::fs::read(&package).unwrap(),
            b"another writer owns this path"
        );
        assert!(engine.can_undo());
        assert!(engine.undo().unwrap().is_some());
        assert!(engine.can_redo());
    }

    #[test]
    fn eval_result_snapshot_reports_written_identity_and_never_replaces_existing_target() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("final.bcarto");
        let engine = Engine::new();
        let original = engine.document_id();
        let saved = engine
            .save_new_package_snapshot(path.to_string_lossy().into_owned())
            .unwrap();
        let reopened = Engine::new();
        reopened
            .open_package(path.to_string_lossy().into_owned())
            .unwrap();
        assert_eq!(saved.document_id(), original);
        assert_eq!(reopened.document_id(), saved.document_id());
        assert_eq!(reopened.revision(), saved.revision());
        let project_before = std::fs::read(path.join("project.json")).unwrap();
        let marker = path.join("owned-by-another-writer");
        std::fs::write(&marker, b"preserve").unwrap();
        engine.new_project("New current document".into()).unwrap();
        assert!(
            engine
                .save_new_package_snapshot(path.to_string_lossy().into_owned())
                .is_err()
        );
        assert_eq!(
            std::fs::read(path.join("project.json")).unwrap(),
            project_before
        );
        assert_eq!(std::fs::read(marker).unwrap(), b"preserve");
    }

    #[test]
    fn bound_native_save_refuses_replacement_and_manual_edit_before_snapshot() {
        let engine = Engine::new();
        let original = engine.document_id();
        let revision = engine.revision();
        let contents = engine
            .prepare_package_write_for_document(original.clone(), revision)
            .unwrap();
        engine
            .new_project("Same revision replacement".into())
            .unwrap();
        assert_eq!(engine.revision(), revision);
        assert_ne!(engine.document_id(), original);
        assert!(
            engine
                .prepare_package_write_for_document(original.clone(), revision)
                .is_err()
        );
        assert_eq!(contents.document_id(), original);
        assert_eq!(contents.revision(), revision);
        let current = engine.document_id();
        engine.set_crs("EPSG:4326".into()).unwrap();
        assert!(
            engine
                .prepare_package_write_for_document(current, revision)
                .is_err()
        );
    }

    #[test]
    fn prepared_contents_report_the_revision_they_write() {
        let engine = Engine::new();
        engine.fork_document_identity();
        let pending = engine.prepare_package_write().unwrap();
        let written = engine.revision();
        assert_eq!(pending.revision(), written);
        // A change after the snapshot is not in it.
        engine.fork_document_identity();
        assert!(engine.revision() > written);
        assert_eq!(pending.revision(), written);
    }

    #[test]
    fn save_as_carries_original_unknown_content_and_updates_only_its_session() {
        let directory = tempfile::tempdir().unwrap();
        let first = directory.path().join("first.bcarto");
        let second = directory.path().join("second.bcarto");
        let engine = Engine::new();
        engine.save_package(first.to_str().unwrap().into()).unwrap();
        std::fs::create_dir_all(first.join("assets/custom/nested")).unwrap();
        std::fs::write(first.join("assets/custom/nested/file"), b"unknown content").unwrap();
        std::fs::write(first.join("cache/visited"), b"derived tile").unwrap();
        engine
            .save_package(second.to_str().unwrap().into())
            .unwrap();
        assert_eq!(
            engine
                .with(|s| Ok(s.package_dir().unwrap().to_owned()))
                .unwrap(),
            second
        );
        std::fs::remove_dir_all(first).unwrap();
        engine
            .save_package(second.to_str().unwrap().into())
            .unwrap();
        assert_eq!(
            std::fs::read(second.join("assets/custom/nested/file")).unwrap(),
            b"unknown content"
        );
        assert_eq!(
            std::fs::read(second.join("cache/visited")).unwrap(),
            b"derived tile"
        );
        // A coherent old save may finish after New/Open, but only its original
        // session can adopt the saved URL. This update never replaces a model.
        let pending = engine.prepare_package_write().unwrap();
        engine.new_project("Replacement".into()).unwrap();
        let other = directory.path().join("late.bcarto");
        pending
            .contents
            .write_atomic(&other, pending.contents.original_package_dir())
            .unwrap();
        assert!(
            !engine
                .with(|s| Ok(s.record_package_write(&pending.contents, other.clone())))
                .unwrap()
        );
        assert!(engine.with(|s| Ok(s.package_dir().is_none())).unwrap());
    }
}
