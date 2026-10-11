//! File-backed package bridge. AppKit retains responsibility for its final
//! coordinated replacement; Rust supplies one immutable bounded content snapshot.
use crate::{Engine, EngineError};
use std::{path::Path, sync::Arc};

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
}

#[uniffi::export]
impl Engine {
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
mod tests {
    use super::*;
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
        engine.new_project("Replacement".into());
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
