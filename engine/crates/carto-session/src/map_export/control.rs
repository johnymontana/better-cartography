use crate::SessionError;
use carto_terrain::TerrainReadControl;
use std::sync::{Arc, Mutex};

struct State {
    terrain: TerrainReadControl,
    /// Set while a preparation owns this control (one at a time).
    preparing: Mutex<bool>,
    timings: Mutex<Option<super::timing::Timings>>,
}

/// Created before capture. Cancellation sets the shared terrain token. During
/// preparation the export snapshot's re-arming guard
/// (`DatabaseReadCapture::prepare_cancellable`, #532) interrupts the private
/// SQL connection every tick while the token is set; during execution the
/// terrain/native work checks the same token. It never interrupts the live
/// document's connection or another export.
#[derive(Clone)]
pub struct MapExportControl(Arc<State>);
impl MapExportControl {
    pub fn new() -> Result<Self, SessionError> {
        Ok(Self::from_terrain(
            carto_terrain::process_terrain_budget()?
                .control()
                .with_resource_context(carto_terrain::NativeResourceContext::new(
                    carto_terrain::NativeResourceKind::TerrainRender,
                    carto_terrain::NativeResourcePriority::UserRequest,
                    "map export",
                )),
        ))
    }
    pub fn from_terrain(terrain: TerrainReadControl) -> Self {
        Self(Arc::new(State {
            terrain,
            preparing: Mutex::new(false),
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
    /// Sets the shared token. No one-shot interrupt is issued here: DuckDB
    /// clears that at the start of the next statement (#532). The prepared
    /// snapshot's guard re-issues it every tick while the token is set.
    pub fn cancel(&self) {
        self.0.terrain.cancel();
    }
    /// Claims this control for one preparation, refusing a second concurrent
    /// one and a control that is already cancelled.
    pub(super) fn register(&self) -> Result<PreparationLease, SessionError> {
        self.0.terrain.check_cancelled()?;
        let mut preparing = self
            .0
            .preparing
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if *preparing {
            return Err(SessionError::Other(
                "export control already owns a preparation".into(),
            ));
        }
        *preparing = true;
        Ok(PreparationLease(self.clone()))
    }
    /// A failed preparation step while this control is cancelled is the
    /// cancel, whatever error DuckDB reported for the interrupted statement
    /// ("INTERRUPT Error" as `SessionError::Data`/`Render`). Nothing is
    /// published during preparation, so reporting it as cancelled is safe.
    pub(super) fn cancelled_or<T>(
        &self,
        result: Result<T, SessionError>,
    ) -> Result<T, SessionError> {
        if result.is_err() {
            self.0.terrain.check_cancelled()?;
        }
        result
    }
}
/// Releases the one-preparation-per-control claim on drop.
pub(super) struct PreparationLease(MapExportControl);
impl Drop for PreparationLease {
    fn drop(&mut self) {
        *self
            .0
            .0
            .preparing
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = false;
    }
}
