use crate::SessionError;
use carto_terrain::TerrainReadControl;
use std::sync::{Arc, Mutex};

type Interrupt = Arc<dyn Fn() + Send + Sync>;
struct State {
    terrain: TerrainReadControl,
    interrupt: Mutex<Option<Interrupt>>,
    timings: Mutex<Option<super::timing::Timings>>,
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
            timings: Mutex::new(None),
        }))
    }
    /// Enable before capture. One fixed leased accumulator per control, retained
    /// through preparation failures and cancellation. Reuse accumulates attempts;
    /// qualification creates a fresh control for each independent export.
    pub fn enable_timings(&self) -> Result<(), SessionError> {
        let mut timing = self
            .0
            .timings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if timing.is_none() {
            *timing = Some(super::timing::Timings::new(&self.0.terrain)?);
        }
        Ok(())
    }
    pub fn timings(&self) -> Option<super::MapExportTimings> {
        self.measurement().map(|t| {
            let mut value = t.snapshot();
            value.ledger_limit_bytes = self.0.terrain.max_bytes();
            value.ledger_live_bytes = self.0.terrain.used_bytes();
            value.ledger_high_water_bytes = self.0.terrain.peak_bytes();
            value
        })
    }
    pub(super) fn measurement(&self) -> Option<super::timing::Timings> {
        self.0
            .timings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
    pub(super) fn phase(&self, phase: super::timing::Phase) -> super::timing::Span {
        super::timing::Span::new(self.measurement(), phase)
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
