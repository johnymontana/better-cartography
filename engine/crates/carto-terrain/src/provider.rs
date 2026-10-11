//! Thread-local native providers implement this interface; kernels need no GDAL.
use carto_core::terrain::{GridWindow, ProcessingGrid, TerrainTile, TerrainValues};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerrainReadError {
    Cancelled,
    BudgetExceeded { requested: u64, available: u64 },
    InvalidSource(String),
    SourceChanged(String),
    InvalidConfiguration(String),
    UnsupportedFootprint(String),
    InvalidTransform(String),
    Io(String),
}
impl std::fmt::Display for TerrainReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => f.write_str("terrain read cancelled"),
            Self::BudgetExceeded {
                requested,
                available,
            } => write!(
                f,
                "terrain memory budget exceeded: requested {requested} bytes, {available} available"
            ),
            Self::InvalidSource(s) => write!(f, "invalid elevation source: {s}"),
            Self::SourceChanged(s) => write!(f, "elevation source changed: {s}"),
            Self::InvalidConfiguration(s) => write!(f, "invalid terrain configuration: {s}"),
            Self::UnsupportedFootprint(s) => {
                write!(f, "unsupported terrain sampling footprint: {s}")
            }
            Self::InvalidTransform(s) => write!(f, "invalid terrain horizontal transform: {s}"),
            Self::Io(s) => write!(f, "terrain I/O failed: {s}"),
        }
    }
}
impl std::error::Error for TerrainReadError {}

#[derive(Debug)]
struct MemoryBudget {
    limit: u64,
    used: AtomicU64,
    peak: AtomicU64,
}

/// Clones share one job's cancellation and accounting, including retained tiles.
/// The caller additionally caps this at 25% of physical RAM. Native shared GDAL
/// caches are reported separately rather than silently charged to this budget.
#[derive(Debug, Clone)]
pub struct TerrainReadControl {
    cancelled: Arc<AtomicBool>,
    memory: Arc<MemoryBudget>,
}
impl TerrainReadControl {
    pub fn new(max_bytes: u64) -> Result<Self, TerrainReadError> {
        Self::with_cancellation(max_bytes, Arc::new(AtomicBool::new(false)))
    }
    pub fn with_cancellation(
        max_bytes: u64,
        cancelled: Arc<AtomicBool>,
    ) -> Result<Self, TerrainReadError> {
        if max_bytes == 0 || max_bytes > 2 * 1024 * 1024 * 1024 {
            return Err(TerrainReadError::InvalidConfiguration("terrain budget must be between 1 byte and 2 GiB, additionally capped at 25% physical RAM".into()));
        }
        Ok(Self {
            cancelled,
            memory: Arc::new(MemoryBudget {
                limit: max_bytes,
                used: AtomicU64::new(0),
                peak: AtomicU64::new(0),
            }),
        })
    }
    pub fn cancellation_token(&self) -> &Arc<AtomicBool> {
        &self.cancelled
    }
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }
    pub fn check_cancelled(&self) -> Result<(), TerrainReadError> {
        if self.cancelled.load(Ordering::Acquire) {
            Err(TerrainReadError::Cancelled)
        } else {
            Ok(())
        }
    }
    pub fn max_bytes(&self) -> u64 {
        self.memory.limit
    }
    pub fn used_bytes(&self) -> u64 {
        self.memory.used.load(Ordering::Acquire)
    }
    pub fn peak_bytes(&self) -> u64 {
        self.memory.peak.load(Ordering::Acquire)
    }
    /// Advisory only: retained allocations must own reserve_bytes()'s guard.
    pub fn check_bytes(&self, bytes: u64) -> Result<(), TerrainReadError> {
        self.check_cancelled()?;
        let available = self.memory.limit.saturating_sub(self.used_bytes());
        if bytes > available {
            Err(TerrainReadError::BudgetExceeded {
                requested: bytes,
                available,
            })
        } else {
            Ok(())
        }
    }
    pub fn reserve_bytes(&self, bytes: u64) -> Result<TerrainMemoryReservation, TerrainReadError> {
        self.check_cancelled()?;
        let old = self
            .memory
            .used
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |used| {
                used.checked_add(bytes)
                    .filter(|&next| next <= self.memory.limit)
            })
            .map_err(|used| TerrainReadError::BudgetExceeded {
                requested: bytes,
                available: self.memory.limit.saturating_sub(used),
            })?;
        self.memory.peak.fetch_max(old + bytes, Ordering::AcqRel);
        Ok(TerrainMemoryReservation {
            memory: Arc::clone(&self.memory),
            bytes,
        })
    }
}

#[derive(Debug)]
pub struct TerrainMemoryReservation {
    memory: Arc<MemoryBudget>,
    bytes: u64,
}
impl TerrainMemoryReservation {
    pub fn bytes(&self) -> u64 {
        self.bytes
    }
}
impl Drop for TerrainMemoryReservation {
    fn drop(&mut self) {
        self.memory.used.fetch_sub(self.bytes, Ordering::AcqRel);
    }
}

/// Keeps accounting alive for precisely as long as the returned data is kept.
#[derive(Debug)]
pub struct BudgetedTerrainTile {
    tile: TerrainTile,
    reservation: TerrainMemoryReservation,
}
impl BudgetedTerrainTile {
    pub fn new(
        tile: TerrainTile,
        reservation: TerrainMemoryReservation,
    ) -> Result<Self, TerrainReadError> {
        tile.validate()
            .map_err(|e| TerrainReadError::InvalidSource(e.to_string()))?;
        let value_bytes = match &tile.values {
            TerrainValues::Elevation(v)
            | TerrainValues::ScalarShade(v)
            | TerrainValues::Mask(v) => v.capacity().checked_mul(size_of::<f32>()),
            TerrainValues::Color(v) => v.capacity().checked_mul(size_of::<[f32; 4]>()),
        };
        let bytes = value_bytes
            .and_then(|b| b.checked_add(tile.valid.capacity()))
            .and_then(|b| b.checked_add(tile.filled.capacity()))
            .ok_or_else(|| {
                TerrainReadError::InvalidConfiguration("tile allocation size overflow".into())
            })? as u64;
        if reservation.bytes() < bytes {
            return Err(TerrainReadError::BudgetExceeded {
                requested: bytes,
                available: reservation.bytes(),
            });
        }
        Ok(Self { tile, reservation })
    }
    pub fn reserved_bytes(&self) -> u64 {
        self.reservation.bytes()
    }
}
impl std::ops::Deref for BudgetedTerrainTile {
    type Target = TerrainTile;
    fn deref(&self) -> &Self::Target {
        &self.tile
    }
}

pub trait ElevationProvider {
    fn grid(&self) -> &ProcessingGrid;
    fn read(
        &mut self,
        window: GridWindow,
        control: &TerrainReadControl,
    ) -> Result<BudgetedTerrainTile, TerrainReadError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accounting_follows_retained_output_and_is_shared_across_threads() {
        let control = TerrainReadControl::new(100).unwrap();
        let retained = control.reserve_bytes(60).unwrap();
        let other = control.clone();
        std::thread::spawn(move || {
            assert!(matches!(
                other.reserve_bytes(50),
                Err(TerrainReadError::BudgetExceeded {
                    requested: 50,
                    available: 40
                })
            ));
            let scratch = other.reserve_bytes(30).unwrap();
            assert_eq!(other.used_bytes(), 90);
            drop(scratch);
        })
        .join()
        .unwrap();
        assert_eq!(control.used_bytes(), 60);
        assert_eq!(control.peak_bytes(), 90);
        drop(retained);
        assert_eq!(control.used_bytes(), 0);

        let reservation = control.reserve_bytes(12).unwrap();
        let output = BudgetedTerrainTile::new(
            TerrainTile {
                window: GridWindow {
                    x: 0,
                    y: 0,
                    width: 2,
                    height: 1,
                },
                values: TerrainValues::Elevation(vec![0.0, -5.0]),
                valid: vec![true, true],
                filled: vec![false, false],
            },
            reservation,
        )
        .unwrap();
        assert_eq!(output.reserved_bytes(), 12);
        assert_eq!(control.used_bytes(), 12);
        drop(output);
        assert_eq!(control.used_bytes(), 0);
    }

    #[test]
    fn cancellation_and_inadequate_reservations_do_not_publish_output() {
        let control = TerrainReadControl::new(100).unwrap();
        let reservation = control.reserve_bytes(1).unwrap();
        let result = BudgetedTerrainTile::new(
            TerrainTile {
                window: GridWindow {
                    x: 0,
                    y: 0,
                    width: 1,
                    height: 1,
                },
                values: TerrainValues::Elevation(vec![1.0]),
                valid: vec![true],
                filled: vec![false],
            },
            reservation,
        );
        assert!(matches!(
            result,
            Err(TerrainReadError::BudgetExceeded { .. })
        ));
        assert_eq!(control.used_bytes(), 0);
        control.clone().cancel();
        assert_eq!(control.check_cancelled(), Err(TerrainReadError::Cancelled));
        assert!(matches!(
            control.reserve_bytes(1),
            Err(TerrainReadError::Cancelled)
        ));
        assert!(control.cancellation_token().load(Ordering::Acquire));
        assert!(TerrainReadControl::new(0).is_err());
        assert!(TerrainReadControl::new(2 * 1024 * 1024 * 1024 + 1).is_err());
    }
}
