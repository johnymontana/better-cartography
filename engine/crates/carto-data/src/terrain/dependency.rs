//! Runtime-only evidence identifying a recorded input that failed verification.
//! Not serialized and never accepted from a document or an FFI caller.
use carto_core::terrain::{ManagedTerrainFile, SourceRevision, TerrainLocation};
use carto_terrain::TerrainReadError;

#[derive(Debug, Clone, PartialEq)]
pub enum TerrainInputIdentity {
    LocalFile {
        location: TerrainLocation,
        revision: SourceRevision,
    },
    ManagedFile(ManagedTerrainFile),
    ProjectionResource {
        version: String,
        name: String,
        sha256: String,
    },
}
#[derive(Debug)]
pub struct TerrainRestoreFailure {
    pub error: TerrainReadError,
    pub dependency: Option<TerrainInputIdentity>,
}
impl From<TerrainReadError> for TerrainRestoreFailure {
    fn from(error: TerrainReadError) -> Self {
        Self {
            error,
            dependency: None,
        }
    }
}
impl TerrainRestoreFailure {
    pub(crate) fn at(error: TerrainReadError, dependency: TerrainInputIdentity) -> Self {
        let dependency = matches!(
            error,
            TerrainReadError::InvalidSource(_) | TerrainReadError::SourceChanged(_)
        )
        .then_some(dependency);
        Self { error, dependency }
    }
}

impl TerrainInputIdentity {
    pub(crate) fn local(location: &TerrainLocation, revision: &SourceRevision) -> Option<Self> {
        match location {
            TerrainLocation::LinkedFile { .. } => Some(Self::LocalFile {
                location: location.clone(),
                revision: revision.clone(),
            }),
            TerrainLocation::Managed { file } => Some(Self::ManagedFile(file.clone())),
            _ => None,
        }
    }
}
