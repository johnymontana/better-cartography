use crate::SessionError;
use carto_terrain::TerrainReadControl;
use std::sync::{Arc, Mutex};

type Interrupt = Arc<dyn Fn() + Send + Sync>;
struct State {
    terrain: TerrainReadControl,
    interrupt: Mutex<Option<Interrupt>>,
}

/// Created before capture. Cancellation interrupts the private SQL connection
/// during preparation and the shared terrain/native control during execution.
/// It never interrupts the live document's connection or another export.
#[derive(Clone)]
pub struct MapExportControl(Arc<State>);
impl MapExportControl {
    pub fn new() -> Result<Self, SessionError> {
        Ok(Self::from_terrain(
            carto_terrain::process_terrain_budget()?.control(),
        ))
    }
    pub fn from_terrain(terrain: TerrainReadControl) -> Self {
        Self(Arc::new(State {
            terrain,
            interrupt: Mutex::new(None),
        }))
    }
    pub fn terrain(&self) -> &TerrainReadControl {
        &self.0.terrain
    }
    pub fn cancel(&self) {
        self.0.terrain.cancel();
        let interrupt = self
            .0
            .interrupt
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if let Some(interrupt) = interrupt {
            interrupt();
        }
    }
    pub(super) fn register(
        &self,
        interrupt: Interrupt,
    ) -> Result<PreparationInterrupt, SessionError> {
        self.0.terrain.check_cancelled()?;
        let mut active = self
            .0
            .interrupt
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if active.is_some() {
            return Err(SessionError::Other(
                "export control already owns a preparation".into(),
            ));
        }
        *active = Some(interrupt.clone());
        drop(active);
        // Cancellation may have happened between the first check and install.
        if self.0.terrain.check_cancelled().is_err() {
            interrupt();
        }
        Ok(PreparationInterrupt(self.clone()))
    }
}
pub(super) struct PreparationInterrupt(MapExportControl);
impl Drop for PreparationInterrupt {
    fn drop(&mut self) {
        let value = self
            .0
            .0
            .interrupt
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        drop(value);
    }
}
