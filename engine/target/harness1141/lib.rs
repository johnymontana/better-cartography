#![allow(dead_code)]
use carto_catalog::Catalog;
use carto_core::{
    DocumentId, Project,
    command::{CommandError, History},
};
use std::path::PathBuf;
struct Session {
    project: Project,
    history: History,
}
enum OfflineState {
    Offline,
}
enum SourcePinning {
    Pinned {},
}
struct LayerReadiness {
    state: OfflineState,
    source_pinning: SourcePinning,
}
struct Readiness {
    layers: Vec<LayerReadiness>,
}
struct Source {
    dataset_id: String,
}
struct Entry {
    layer_id: String,
    source: Source,
}
struct Sources {
    sources: Vec<Entry>,
    unreadable: Vec<()>,
}
impl Session {
    fn document_id(&self) -> DocumentId {
        self.project.document_id
    }
    fn revision(&self) -> u64 {
        self.project.revision
    }
    fn catalog(&self) -> &Catalog {
        Catalog::bundled()
    }
    fn list_layer_sources(&self) -> Sources {
        Sources {
            sources: vec![],
            unreadable: vec![],
        }
    }
    fn offline_readiness(&self, _id: Option<&str>) -> Result<Readiness, SessionError> {
        unreachable!()
    }
}
#[derive(Debug)]
enum SessionError {
    Other(String),
}
impl From<CommandError> for SessionError {
    fn from(e: CommandError) -> Self {
        Self::Other(e.to_string())
    }
}
impl From<serde_json::Error> for SessionError {
    fn from(e: serde_json::Error) -> Self {
        Self::Other(e.to_string())
    }
}
struct FileCredentialStore;
impl FileCredentialStore {
    fn default_path() -> PathBuf {
        unreachable!()
    }
}
mod catalog_service {
    pub fn invalid(_p: &str, _k: &str, msg: impl Into<String>) -> crate::SessionError {
        crate::SessionError::Other(msg.into())
    }
}
mod library;
