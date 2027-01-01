//! Optional host resource admission. The host owns policy; native guards own lifetimes.

use std::sync::{
    Arc, Mutex, OnceLock,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

use crate::{TerrainReadError, process_terrain_budget};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeResourceKind {
    TerrainRender,
    Preview,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeResourcePriority {
    VisibleUi,
    UserRequest,
    Background,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NativeResourceContext {
    pub kind: NativeResourceKind,
    pub priority: NativeResourcePriority,
    pub label: &'static str,
    scope_id: u64,
}

static NEXT_SCOPE: AtomicU64 = AtomicU64::new(1);
impl NativeResourceContext {
    pub fn new(
        kind: NativeResourceKind,
        priority: NativeResourcePriority,
        label: &'static str,
    ) -> Self {
        let scope_id = NEXT_SCOPE
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
                value.checked_add(1)
            })
            .expect("native resource scope space exhausted");
        Self {
            kind,
            priority,
            label,
            scope_id,
        }
    }
    pub fn scope_id(&self) -> u64 {
        self.scope_id
    }
}

impl Default for NativeResourceContext {
    fn default() -> Self {
        Self::new(
            NativeResourceKind::TerrainRender,
            NativeResourcePriority::VisibleUi,
            "terrain allocation",
        )
    }
}

impl NativeResourceContext {
    pub fn preview() -> Self {
        Self::new(
            NativeResourceKind::Preview,
            NativeResourcePriority::VisibleUi,
            "visible preview",
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NativeResourceRequest {
    pub context: NativeResourceContext,
    pub bytes: u64,
}

/// An opaque host reservation, released by its final native owner. It cannot
/// detach its accounting from the allocation or change selected quality.
pub trait NativeResourceGrant: Send + Sync + std::fmt::Debug {}

/// Called synchronously on allocation/guard-drop threads. Implementations must
/// use bounded local state only: no engine reentry, actor wait, IO, quality
/// changes, or synchronous capacity listener calls.
pub trait NativeResourceAdmission: Send + Sync {
    fn reserve(
        &self,
        request: NativeResourceRequest,
    ) -> Result<Arc<dyn NativeResourceGrant>, TerrainReadError>;
    /// Latest recovery from another scope. Scope zero is reserved for host
    /// profile/model/KV/pressure events, never issued to native work.
    fn capacity_epoch(&self, scope_id: u64) -> u64;
}

/// Short wake only. The host calls the notifier off allocation/ledger locks;
/// listeners must not synchronously enter a Session or renderer.
pub trait NativeResourceCapacityListener: Send + Sync {
    fn capacity_changed(&self);
}

#[derive(Clone)]
pub struct NativeResourceCapacityNotifier(Arc<dyn Fn() + Send + Sync>);

impl NativeResourceCapacityNotifier {
    pub(crate) fn new(callback: impl Fn() + Send + Sync + 'static) -> Self {
        Self(Arc::new(callback))
    }
    pub fn notify(&self) {
        (self.0)();
    }
}

#[derive(Default)]
struct Runtime {
    started: bool,
    installed: bool,
}
static RUNTIME: Mutex<Runtime> = Mutex::new(Runtime {
    started: false,
    installed: false,
});
static STARTED: AtomicBool = AtomicBool::new(false);
static ADMISSION: OnceLock<Arc<dyn NativeResourceAdmission>> = OnceLock::new();

/// Called before an engine or Metal renderer starts. Installation must precede
/// both; the CLI with no hook retains its existing native budget behavior.
pub fn mark_native_runtime_started() {
    // Capture desktop defaults if the host omitted startup configuration.
    crate::process_resources();
    if STARTED.load(Ordering::Acquire) {
        return;
    }
    RUNTIME.lock().unwrap_or_else(|e| e.into_inner()).started = true;
    STARTED.store(true, Ordering::Release);
}

pub fn native_resources_installed() -> bool {
    ADMISSION.get().is_some()
}

pub(crate) fn process_native_admission() -> Option<Arc<dyn NativeResourceAdmission>> {
    ADMISSION.get().cloned()
}

/// The process's one policy owner is installed once, before any engine/canvas.
/// A private fresh budget can inject its own hook for deterministic tests.
pub fn install_process_native_resources(
    admission: Arc<dyn NativeResourceAdmission>,
) -> Result<NativeResourceCapacityNotifier, TerrainReadError> {
    let mut runtime = RUNTIME.lock().unwrap_or_else(|e| e.into_inner());
    if runtime.started || runtime.installed {
        return Err(TerrainReadError::InvalidConfiguration(
            "native resources must be installed once before engines or canvases start".into(),
        ));
    }
    let budget = process_terrain_budget()?;
    budget.install_resources(admission.clone())?;
    ADMISSION.set(admission).map_err(|_| {
        TerrainReadError::InvalidConfiguration("native resource policy already installed".into())
    })?;
    runtime.installed = true;
    Ok(budget.capacity_notifier())
}
