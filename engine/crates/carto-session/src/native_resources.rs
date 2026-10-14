//! Host-only process resource plumbing. The host owns all admission policy.

pub use carto_terrain::TerrainReadError as NativeResourceError;
pub use carto_terrain::{
    NativeResourceAdmission, NativeResourceCapacityNotifier, NativeResourceContext,
    NativeResourceGrant, NativeResourceKind, NativeResourcePriority, NativeResourceRequest,
};
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeResourceFailure {
    pub reason: String,
    pub scope_id: u64,
    pub capacity_epoch: u64,
}

impl crate::SessionError {
    pub fn native_resource_failure(&self) -> Option<NativeResourceFailure> {
        match self {
            Self::Render(carto_render::RenderError::NativeResourceRefused {
                reason,
                scope_id,
                capacity_epoch,
            })
            | Self::Terrain(NativeResourceError::ResourceRefused {
                reason,
                scope_id,
                capacity_epoch,
            }) => Some(NativeResourceFailure {
                reason: reason.clone(),
                scope_id: *scope_id,
                capacity_epoch: *capacity_epoch,
            }),
            _ => None,
        }
    }
}

pub fn install_process_native_resources(
    admission: Arc<dyn NativeResourceAdmission>,
) -> Result<NativeResourceCapacityNotifier, crate::SessionError> {
    Ok(carto_terrain::install_process_native_resources(admission)?)
}
