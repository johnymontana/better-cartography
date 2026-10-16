//! SQL cleanup remains owned until the actual History publication/compensation
//! outcome is known. Final admission only sets an atomic retention fact; native
//! cleanup and connection destruction happen when the last owner drops off-gate.
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use carto_data::derived_vector::PreparedDerivedVector;
use carto_terrain::TerrainReadError;

#[derive(Clone)]
pub(super) struct PreparedGenerationPublication(Arc<PendingGeneration>);

struct PendingGeneration {
    generation: Mutex<Option<PreparedDerivedVector>>,
    retain: AtomicBool,
}

impl PreparedGenerationPublication {
    pub(super) fn new(generation: PreparedDerivedVector) -> Self {
        Self(Arc::new(PendingGeneration {
            generation: Mutex::new(Some(generation)),
            retain: AtomicBool::new(false),
        }))
    }

    /// Command application performs SQL before entering final admission.
    pub(super) fn commit(&mut self) -> Result<(), TerrainReadError> {
        self.0
            .generation
            .lock()
            .map_err(|_| TerrainReadError::InvalidConfiguration("generation lock poisoned".into()))?
            .as_mut()
            .expect("generation is retained until its last publication owner drops")
            .commit()
    }

    /// Called at successful final publication, or afterward when an actual
    /// failed compensation left a visible reference that must keep its data.
    /// This fact retains SQL data; it never turns an error into completion.
    pub(super) fn retain(&self) {
        self.0.retain.store(true, Ordering::Release);
    }
}

impl Drop for PendingGeneration {
    fn drop(&mut self) {
        if let Some(mut generation) = self
            .generation
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
        {
            if self.retain.load(Ordering::Acquire) {
                generation.accept_publication();
            }
            // Actual unaccepted committed tables are deleted here. The caller's
            // outer owner survives the whole History call, including rollback.
            drop(generation);
        }
    }
}
