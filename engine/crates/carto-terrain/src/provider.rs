//! Thread-local native providers implement this interface; kernels need no GDAL.
use crate::resources::{
    NativeResourceAdmission, NativeResourceCapacityListener, NativeResourceCapacityNotifier,
    NativeResourceContext, NativeResourceGrant, NativeResourceRequest,
};
use carto_core::terrain::{GridWindow, ProcessingGrid, TerrainTile, TerrainValues};
use std::sync::{
    Arc, Mutex, Weak,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerrainReadError {
    Cancelled,
    /// Transient queue pressure. Retry only after the scheduler capacity epoch
    /// advances; notifying submissions receive one wakeup at that boundary.
    SchedulerBusy {
        capacity_epoch: u64,
    },
    BudgetExceeded {
        requested: u64,
        available: u64,
    },
    /// Shared model/KV/native resource admission refused this allocation. The
    /// controller retries only after genuine host capacity changes, never by
    /// silently changing the selected quality.
    ResourceRefused {
        reason: String,
        scope_id: u64,
        capacity_epoch: u64,
    },
    /// This operation has no network authority. Rejected before resolving or opening a URL.
    NetworkRequired,
    InvalidSource(String),
    SourceChanged(String),
    InvalidConfiguration(String),
    UnsupportedFootprint(String),
    InvalidTransform(String),
    Io(String),
    AllocationFailed(String),
}
impl std::fmt::Display for TerrainReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => f.write_str("terrain read cancelled"),
            Self::SchedulerBusy { .. } => f.write_str("terrain worker queue is busy"),
            Self::BudgetExceeded {
                requested,
                available,
            } => write!(
                f,
                "terrain memory budget exceeded: requested {requested} bytes, {available} available"
            ),
            Self::ResourceRefused { reason, .. } => write!(
                f,
                "native resources unavailable: {reason}; free resources or retry when capacity recovers"
            ),
            Self::NetworkRequired => {
                f.write_str("remote elevation input refused: this operation reads local files only")
            }
            Self::InvalidSource(s) => write!(f, "invalid elevation source: {s}"),
            Self::SourceChanged(s) => write!(f, "elevation source changed: {s}"),
            Self::InvalidConfiguration(s) => write!(f, "invalid terrain configuration: {s}"),
            Self::UnsupportedFootprint(s) => {
                write!(f, "unsupported terrain sampling footprint: {s}")
            }
            Self::InvalidTransform(s) => write!(f, "invalid terrain horizontal transform: {s}"),
            Self::Io(s) => write!(f, "terrain I/O failed: {s}"),
            Self::AllocationFailed(s) => write!(f, "terrain allocation failed: {s}"),
        }
    }
}
impl std::error::Error for TerrainReadError {}

/// Call only after reserving the matching bytes. A process-level allocator
/// refusal is explicit even when the configured terrain budget had room.
pub(crate) fn buffer<T>(capacity: usize) -> Result<Vec<T>, TerrainReadError> {
    let mut result = Vec::new();
    result
        .try_reserve_exact(capacity)
        .map_err(|e| TerrainReadError::AllocationFailed(e.to_string()))?;
    Ok(result)
}

pub(crate) fn filled_buffer<T: Clone>(count: usize, value: T) -> Result<Vec<T>, TerrainReadError> {
    let mut result = buffer(count)?;
    result.resize(count, value);
    Ok(result)
}

struct MemoryBudget {
    limit: u64,
    used: AtomicU64,
    peak: AtomicU64,
    resources: Mutex<ResourceState>,
}

#[derive(Default)]
struct ResourceState {
    admission: Option<Arc<dyn NativeResourceAdmission>>,
    listeners: Vec<Weak<dyn NativeResourceCapacityListener>>,
}

impl std::fmt::Debug for MemoryBudget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MemoryBudget")
            .field("limit", &self.limit)
            .field("used", &self.used.load(Ordering::Acquire))
            .finish_non_exhaustive()
    }
}

/// Installed physical memory, used for the aggregate scheduler cap. A failure
/// is explicit; no optimistic RAM assumption is substituted.
///
/// Every Apple platform answers `hw.memsize` (iOS and its simulator included,
/// where `/proc` does not exist). On iOS this is the device's RAM, not the
/// smaller amount the system lets one app use before terminating it.
pub fn physical_memory_bytes() -> Result<u64, TerrainReadError> {
    #[cfg(target_vendor = "apple")]
    {
        unsafe extern "C" {
            fn sysctlbyname(
                name: *const std::ffi::c_char,
                old: *mut std::ffi::c_void,
                length: *mut usize,
                new: *mut std::ffi::c_void,
                new_length: usize,
            ) -> i32;
        }
        let mut bytes = 0u64;
        let mut length = size_of::<u64>();
        let status = unsafe {
            sysctlbyname(
                c"hw.memsize".as_ptr(),
                (&mut bytes as *mut u64).cast(),
                &mut length,
                std::ptr::null_mut(),
                0,
            )
        };
        if status == 0 && length == size_of::<u64>() && bytes > 0 {
            return Ok(bytes);
        }
        Err(TerrainReadError::Io("cannot inspect physical RAM".into()))
    }
    #[cfg(not(target_vendor = "apple"))]
    {
        let info = std::fs::read_to_string("/proc/meminfo")
            .map_err(|e| TerrainReadError::Io(e.to_string()))?;
        info.lines()
            .find_map(|line| {
                line.strip_prefix("MemTotal:")
                    .and_then(|s| s.split_whitespace().next())
                    .and_then(|s| s.parse::<u64>().ok())
                    .and_then(|n| n.checked_mul(1024))
            })
            .filter(|n| *n > 0)
            .ok_or_else(|| TerrainReadError::Io("cannot inspect physical RAM".into()))
    }
}

/// Aggregate accounting shared by independent preview/export cancellation tokens.
#[derive(Debug, Clone)]
pub struct TerrainMemoryBudget(Arc<MemoryBudget>);

/// One admission ledger for app-owned terrain allocations: preview work and
/// retained images, export jobs, renderer upload/surface reservations and its
/// declared cache allowance. It does not measure opaque native/driver RSS.
///
/// A smaller host process limit also bounds the ledger. This does not
/// guarantee that iOS will allow an individual allocation.
pub fn process_terrain_budget() -> Result<TerrainMemoryBudget, TerrainReadError> {
    static BUDGET: std::sync::OnceLock<Result<TerrainMemoryBudget, TerrainReadError>> =
        std::sync::OnceLock::new();
    BUDGET
        .get_or_init(|| {
            let profile = crate::process_resources();
            TerrainMemoryBudget::new(profile.terrain_ledger_bytes, physical_memory_bytes()?)
        })
        .clone()
}
impl TerrainMemoryBudget {
    pub fn new(requested: u64, physical_ram: u64) -> Result<Self, TerrainReadError> {
        let limit = requested.min(2 * 1024 * 1024 * 1024).min(
            physical_ram.min(physical_memory_bytes()?).min(
                crate::process_resources()
                    .process_memory_limit_bytes
                    .unwrap_or(u64::MAX),
            ) / 4,
        );
        if limit == 0 {
            return Err(TerrainReadError::InvalidConfiguration(
                "terrain budget must be nonzero".into(),
            ));
        }
        Ok(Self(Arc::new(MemoryBudget {
            limit,
            used: AtomicU64::new(0),
            peak: AtomicU64::new(0),
            resources: Mutex::new(ResourceState::default()),
        })))
    }
    pub fn control(&self) -> TerrainReadControl {
        TerrainReadControl {
            cancelled: Arc::new(AtomicBool::new(false)),
            memory: Arc::clone(&self.0),
            resource_context: NativeResourceContext::default(),
        }
    }
    pub fn limit(&self) -> u64 {
        self.0.limit
    }
    pub fn used_bytes(&self) -> u64 {
        self.0.used.load(Ordering::Acquire)
    }
    pub fn peak_bytes(&self) -> u64 {
        self.0.peak.load(Ordering::Acquire)
    }
    /// A fresh private budget may inject a policy for tests. Replacement or
    /// retroactive adoption of unaccounted live allocations is refused.
    pub fn install_resources(
        &self,
        admission: Arc<dyn NativeResourceAdmission>,
    ) -> Result<(), TerrainReadError> {
        let mut resources = self.0.resources.lock().unwrap_or_else(|e| e.into_inner());
        if resources.admission.is_some() || self.used_bytes() != 0 {
            return Err(TerrainReadError::InvalidConfiguration(
                "native resource hook cannot replace policy or adopt live allocations".into(),
            ));
        }
        resources.admission = Some(admission);
        Ok(())
    }
    pub fn resource_epoch(&self, scope_id: u64) -> u64 {
        let admission = self
            .0
            .resources
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .admission
            .clone();
        admission.map_or(0, |admission| admission.capacity_epoch(scope_id))
    }
    pub fn add_capacity_listener(
        &self,
        listener: Weak<dyn NativeResourceCapacityListener>,
    ) -> Result<(), TerrainReadError> {
        const LIMIT: usize = 1024;
        let mut resources = self.0.resources.lock().unwrap_or_else(|e| e.into_inner());
        resources
            .listeners
            .retain(|listener| listener.strong_count() != 0);
        if resources.listeners.len() >= LIMIT {
            return Err(TerrainReadError::InvalidConfiguration(
                "too many native capacity listeners; close unused documents".into(),
            ));
        }
        resources
            .listeners
            .try_reserve(1)
            .map_err(|e| TerrainReadError::AllocationFailed(e.to_string()))?;
        resources.listeners.push(listener);
        Ok(())
    }
    pub fn capacity_notifier(&self) -> NativeResourceCapacityNotifier {
        let weak = Arc::downgrade(&self.0);
        NativeResourceCapacityNotifier::new(move || {
            let Some(memory) = weak.upgrade() else { return };
            let listeners = {
                let mut resources = memory.resources.lock().unwrap_or_else(|e| e.into_inner());
                resources
                    .listeners
                    .retain(|listener| listener.strong_count() != 0);
                resources
                    .listeners
                    .iter()
                    .filter_map(Weak::upgrade)
                    .collect::<Vec<_>>()
            };
            for listener in listeners {
                listener.capacity_changed();
            }
        })
    }
}

/// Clones share one job's cancellation and accounting, including retained tiles.
/// The caller additionally caps this at 25% of physical RAM. Native shared GDAL
/// caches are reported separately rather than silently charged to this budget.
#[derive(Debug, Clone)]
pub struct TerrainReadControl {
    cancelled: Arc<AtomicBool>,
    memory: Arc<MemoryBudget>,
    resource_context: NativeResourceContext,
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
                resources: Mutex::new(ResourceState::default()),
            }),
            resource_context: NativeResourceContext::new(
                crate::NativeResourceKind::TerrainRender,
                crate::NativeResourcePriority::UserRequest,
                "terrain processing",
            ),
        })
    }
    pub fn cancellation_token(&self) -> &Arc<AtomicBool> {
        &self.cancelled
    }
    pub fn with_resource_context(&self, context: NativeResourceContext) -> Self {
        Self {
            cancelled: self.cancelled.clone(),
            memory: self.memory.clone(),
            resource_context: context,
        }
    }
    /// A provider's retained caches belong to one token AND one memory ledger.
    pub fn same_budget(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.memory, &other.memory)
    }
    pub fn same_job(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.cancelled, &other.cancelled) && Arc::ptr_eq(&self.memory, &other.memory)
    }
    pub(crate) fn same_resource_owner(&self, other: &Self) -> bool {
        self.same_job(other) && self.resource_context == other.resource_context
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
        crate::resources::mark_native_runtime_started();
        // Claim the native bound atomically with hook selection. Installation
        // cannot race an unhooked live allocation; no host callback runs under
        // this mutex. No allocation occurs until the host grant succeeds.
        let (old, admission) = {
            let mut resources = self
                .memory
                .resources
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if resources.admission.is_none() {
                resources.admission = crate::resources::process_native_admission();
            }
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
            (old, resources.admission.clone())
        };
        let host = match admission.filter(|_| bytes != 0) {
            Some(admission) => match admission.reserve(NativeResourceRequest {
                context: self.resource_context,
                bytes,
            }) {
                Ok(grant) => Some(grant),
                Err(error) => {
                    self.memory.used.fetch_sub(bytes, Ordering::AcqRel);
                    return Err(error);
                }
            },
            None => None,
        };
        if let Err(error) = self.check_cancelled() {
            self.memory.used.fetch_sub(bytes, Ordering::AcqRel);
            drop(host);
            return Err(error);
        }
        self.memory.peak.fetch_max(old + bytes, Ordering::AcqRel);
        Ok(TerrainMemoryReservation {
            memory: Arc::clone(&self.memory),
            bytes,
            _host: host,
        })
    }
    /// Preview GPU surfaces without terrain still use host admission, while
    /// retaining the existing terrain-only native hard bound.
    pub fn reserve_host_bytes(
        &self,
        bytes: u64,
    ) -> Result<Option<Arc<dyn NativeResourceGrant>>, TerrainReadError> {
        self.check_cancelled()?;
        crate::resources::mark_native_runtime_started();
        let admission = {
            let mut resources = self
                .memory
                .resources
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if resources.admission.is_none() {
                resources.admission = crate::resources::process_native_admission();
            }
            resources.admission.clone()
        };
        let host = admission
            .filter(|_| bytes != 0)
            .map(|admission| {
                admission.reserve(NativeResourceRequest {
                    context: self.resource_context,
                    bytes,
                })
            })
            .transpose()?;
        self.check_cancelled()?;
        Ok(host)
    }
}

#[derive(Debug)]
pub struct TerrainMemoryReservation {
    memory: Arc<MemoryBudget>,
    bytes: u64,
    _host: Option<Arc<dyn NativeResourceGrant>>,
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
            | TerrainValues::SlopeDegrees(v)
            | TerrainValues::AspectDegrees(v)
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

    /// Also the check that an iOS build (device or simulator) has a memory
    /// probe: without one every terrain frame fails its admission.
    #[cfg(any(target_vendor = "apple", target_os = "linux"))]
    #[test]
    fn physical_memory_and_the_process_budget_are_available_on_this_platform() {
        let physical = physical_memory_bytes().unwrap();
        assert!(physical >= 1 << 30, "implausible physical RAM: {physical}");
        let budget = process_terrain_budget().unwrap();
        assert_eq!(budget.limit(), (512 << 20).min(physical / 4));
    }

    #[test]
    fn accounting_follows_retained_output_and_is_shared_across_threads() {
        let control = TerrainReadControl::new(100).unwrap();
        assert!(control.same_job(&control.clone()));
        let separate_ledger =
            TerrainReadControl::with_cancellation(100, Arc::clone(control.cancellation_token()))
                .unwrap();
        assert!(!control.same_job(&separate_ledger));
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
