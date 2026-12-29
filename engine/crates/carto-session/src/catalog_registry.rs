//! Registry inspection is offline and read-only. Files and commit tokens
//! are accepted only by the host, never by the controlled dispatch adapter.
use crate::{FileCredentialStore, Session, SessionError};
use carto_catalog::registry::{Registry, Review};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

fn registry(id: &str) -> Result<Registry, SessionError> {
    let root = FileCredentialStore::default_path().with_file_name("catalog-registry");
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    Registry::open(&root, id, now).map_err(|e| SessionError::Other(e.into()))
}

impl Session {
    pub fn catalog_registry_status(&self, dataset_id: &str) -> Result<Review, SessionError> {
        self.catalog_registry_review(dataset_id, None, None)
    }

    pub fn catalog_registry_review(
        &self,
        dataset_id: &str,
        file: Option<&Path>,
        approval: Option<&str>,
    ) -> Result<Review, SessionError> {
        registry(dataset_id)?
            .review(file, approval)
            .map_err(|e| SessionError::Other(e.into()))
    }

    /// Re-read on both planning and acquisition, including older saved
    /// proposals. No signed bulletin can remove a built-in blocker.
    pub(crate) fn registry_blocker(&self, id: &str) -> Option<&'static str> {
        if !FileCredentialStore::default_path()
            .with_file_name("catalog-registry")
            .is_dir()
        {
            return None;
        }
        let d = self.catalog().describe(id)?;
        let pinned = carto_catalog::Catalog::bundled().describe(id)?;
        if d.release.id != pinned.release.id || d.network != pinned.network {
            return None;
        }
        self.catalog_registry_status(id).ok()?.active.blocker()
    }
}
