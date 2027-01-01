//! Thin native resource callbacks; policy is the shared host coordinator's.

use crate::{Engine, EngineError};
use carto_session as core;
use std::sync::Arc;

/// After bundled runtime setup, install the profile before admission or engines.
/// Paths must name absolute, existing directories. Nil preserves Mac defaults.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ProcessResourceProfile {
    pub picture_cache_bytes: u64,
    pub terrain_ledger_bytes: u64,
    pub terrain_submission_bytes: u64,
    pub placed_image_cache_bytes: u64,
    pub raster_window_bytes: u64,
    pub gdal_cache_mb: u32,
    pub skia_gpu_cache_bytes: u64,
    pub terrain_export_bytes: u64,
    pub duckdb_memory_bytes: Option<u64>,
    pub duckdb_threads: Option<u32>,
    pub process_memory_limit_bytes: Option<u64>,
    pub working_copy_root: Option<String>,
    pub temp_root: Option<String>,
    pub journal_root: Option<String>,
    pub tile_cache_root: Option<String>,
}

#[uniffi::export]
pub fn default_process_resources() -> ProcessResourceProfile {
    let defaults = core::ProcessResourceProfile::default();
    ProcessResourceProfile {
        picture_cache_bytes: defaults.picture_cache_bytes,
        terrain_ledger_bytes: defaults.terrain_ledger_bytes,
        terrain_submission_bytes: defaults.terrain_submission_bytes,
        placed_image_cache_bytes: defaults.placed_image_cache_bytes,
        raster_window_bytes: defaults.raster_window_bytes,
        gdal_cache_mb: defaults.gdal_cache_mb,
        skia_gpu_cache_bytes: defaults.skia_gpu_cache_bytes,
        terrain_export_bytes: defaults.terrain_export_bytes,
        duckdb_memory_bytes: defaults.duckdb_memory_bytes,
        duckdb_threads: defaults.duckdb_threads,
        process_memory_limit_bytes: defaults.process_memory_limit_bytes,
        working_copy_root: defaults.working_copy_root,
        temp_root: defaults.temp_root,
        journal_root: defaults.journal_root,
        tile_cache_root: defaults.tile_cache_root,
    }
}

#[uniffi::export]
pub fn configure_process_resources(profile: ProcessResourceProfile) -> Result<(), EngineError> {
    core::configure_process_resources(core::ProcessResourceProfile {
        picture_cache_bytes: profile.picture_cache_bytes,
        terrain_ledger_bytes: profile.terrain_ledger_bytes,
        terrain_submission_bytes: profile.terrain_submission_bytes,
        placed_image_cache_bytes: profile.placed_image_cache_bytes,
        raster_window_bytes: profile.raster_window_bytes,
        gdal_cache_mb: profile.gdal_cache_mb,
        skia_gpu_cache_bytes: profile.skia_gpu_cache_bytes,
        terrain_export_bytes: profile.terrain_export_bytes,
        duckdb_memory_bytes: profile.duckdb_memory_bytes,
        duckdb_threads: profile.duckdb_threads,
        process_memory_limit_bytes: profile.process_memory_limit_bytes,
        working_copy_root: profile.working_copy_root,
        temp_root: profile.temp_root,
        journal_root: profile.journal_root,
        tile_cache_root: profile.tile_cache_root,
    })
    .map_err(|e| EngineError::Failed(e.to_string()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum NativeResourceKind {
    TerrainRender,
    Preview,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum NativeResourcePriority {
    VisibleUi,
    UserRequest,
    Background,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct NativeResourceRequest {
    pub kind: NativeResourceKind,
    pub bytes: u64,
    pub priority: NativeResourcePriority,
    pub label: String,
    /// Issued by trusted Rust work context, never decoded from tool arguments.
    pub scope_id: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum NativeResourceDecision {
    Granted { lease_id: String },
    Refused { reason: String, capacity_epoch: u64 },
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct NativeResourceRefusalReceipt {
    /// Local recovery text supplied by the trusted host policy, not a debug dump.
    pub reason: String,
    pub frame_request: u64,
    pub scope_id: u64,
    pub capacity_epoch: u64,
}

impl Engine {
    pub(crate) fn begin_native_frame(&self) -> u64 {
        use std::sync::atomic::Ordering;
        let mut receipt = self
            .native_refusal
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let request = self
            .native_frame_request
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |value| {
                value.checked_add(1)
            })
            .expect("native frame request space exhausted")
            + 1;
        *receipt = None;
        request
    }
    pub(crate) fn finish_native_frame(&self, request: u64, error: Option<&core::SessionError>) {
        use std::sync::atomic::Ordering;
        let mut receipt = self
            .native_refusal
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if self.native_frame_request.load(Ordering::Acquire) != request {
            return;
        }
        *receipt = error
            .and_then(core::SessionError::native_resource_failure)
            .map(|failure| NativeResourceRefusalReceipt {
                reason: failure.reason,
                frame_request: request,
                scope_id: failure.scope_id,
                capacity_epoch: failure.capacity_epoch,
            });
    }
}

#[uniffi::export]
impl Engine {
    /// Host-only recovery receipt for the newest canvas request. It grants no
    /// authority and is invalidated by newer frames/session replacement.
    pub fn last_native_resource_refusal(&self) -> Option<NativeResourceRefusalReceipt> {
        use std::sync::atomic::Ordering;
        self.native_refusal
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .filter(|receipt| {
                receipt.frame_request == self.native_frame_request.load(Ordering::Acquire)
            })
    }
}

/// A native weak-listener fan-out. The host calls it on its coalesced capacity
/// queue, outside the host store and allocation/guard-drop stacks.
#[uniffi::export(with_foreign)]
pub trait NativeResourceCapacityObserver: Send + Sync {
    fn capacity_changed(&self);
}

/// Host-only synchronous resource accounting. Methods may run on any native
/// allocation/guard-drop thread. Use bounded Mutex state only: never await an
/// actor, perform IO, change quality, or synchronously enter an engine/observer.
#[uniffi::export(with_foreign)]
pub trait NativeResourceAdmission: Send + Sync {
    fn reserve(&self, request: NativeResourceRequest) -> NativeResourceDecision;
    fn release(&self, lease_id: String);
    fn capacity_epoch(&self, scope_id: u64) -> u64;
    fn set_capacity_observer(&self, observer: Arc<dyn NativeResourceCapacityObserver>);
}

struct AdmissionRelay(Arc<dyn NativeResourceAdmission>);
struct HostGrant {
    source: Arc<dyn NativeResourceAdmission>,
    lease_id: String,
}
impl std::fmt::Debug for HostGrant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostResourceGrant").finish_non_exhaustive()
    }
}
impl core::NativeResourceGrant for HostGrant {}
impl Drop for HostGrant {
    fn drop(&mut self) {
        self.source.release(self.lease_id.clone());
    }
}

impl core::NativeResourceAdmission for AdmissionRelay {
    fn reserve(
        &self,
        request: core::NativeResourceRequest,
    ) -> Result<Arc<dyn core::NativeResourceGrant>, core::NativeResourceError> {
        let kind = match request.context.kind {
            core::NativeResourceKind::TerrainRender => NativeResourceKind::TerrainRender,
            core::NativeResourceKind::Preview => NativeResourceKind::Preview,
        };
        let priority = match request.context.priority {
            core::NativeResourcePriority::VisibleUi => NativeResourcePriority::VisibleUi,
            core::NativeResourcePriority::UserRequest => NativeResourcePriority::UserRequest,
            core::NativeResourcePriority::Background => NativeResourcePriority::Background,
        };
        match self.0.reserve(NativeResourceRequest {
            kind,
            priority,
            bytes: request.bytes,
            label: request.context.label.into(),
            scope_id: request.context.scope_id(),
        }) {
            NativeResourceDecision::Granted { lease_id } if !lease_id.is_empty() => {
                Ok(Arc::new(HostGrant {
                    source: self.0.clone(),
                    lease_id,
                }))
            }
            NativeResourceDecision::Granted { .. } => {
                Err(core::NativeResourceError::InvalidConfiguration(
                    "native resource admission returned an empty lease id".into(),
                ))
            }
            NativeResourceDecision::Refused {
                reason,
                capacity_epoch,
            } => Err(core::NativeResourceError::ResourceRefused {
                reason,
                scope_id: request.context.scope_id(),
                capacity_epoch,
            }),
        }
    }
    fn capacity_epoch(&self, scope_id: u64) -> u64 {
        self.0.capacity_epoch(scope_id)
    }
}

struct CapacityRelay(core::NativeResourceCapacityNotifier);
impl NativeResourceCapacityObserver for CapacityRelay {
    fn capacity_changed(&self) {
        self.0.notify();
    }
}

/// Install once before any Engine or Metal renderer exists. The retained host
/// source is the process's single policy owner. Native guards keep each opaque
/// host grant until their final allocation/cache/GPU owner releases it.
#[uniffi::export]
pub fn install_process_native_resources(
    admission: Arc<dyn NativeResourceAdmission>,
) -> Result<(), EngineError> {
    let notifier =
        core::install_process_native_resources(Arc::new(AdmissionRelay(admission.clone())))?;
    admission.set_capacity_observer(Arc::new(CapacityRelay(notifier)));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    };

    #[test]
    fn opening_an_engine_without_configuration_freezes_desktop_defaults() {
        let _engine = Engine::new();
        assert!(configure_process_resources(default_process_resources()).is_err());
    }

    #[derive(Default)]
    struct Source {
        next: AtomicU64,
        live: Mutex<std::collections::HashMap<String, (u64, NativeResourceKind)>>,
        refused: AtomicBool,
        observer: Mutex<Option<Arc<dyn NativeResourceCapacityObserver>>>,
    }
    impl NativeResourceAdmission for Source {
        fn reserve(&self, request: NativeResourceRequest) -> NativeResourceDecision {
            assert_ne!(request.scope_id, 0);
            if self.refused.load(Ordering::Acquire) && request.kind == NativeResourceKind::Preview {
                return NativeResourceDecision::Refused {
                    reason: "local model budget retained".into(),
                    capacity_epoch: 9,
                };
            }
            let id = self.next.fetch_add(1, Ordering::AcqRel).to_string();
            self.live
                .lock()
                .unwrap()
                .insert(id.clone(), (request.bytes, request.kind));
            NativeResourceDecision::Granted { lease_id: id }
        }
        fn release(&self, id: String) {
            assert!(self.live.lock().unwrap().remove(&id).is_some());
        }
        fn capacity_epoch(&self, _: u64) -> u64 {
            9
        }
        fn set_capacity_observer(&self, observer: Arc<dyn NativeResourceCapacityObserver>) {
            *self.observer.lock().unwrap() = Some(observer);
        }
    }

    #[test]
    fn newest_request_receipt_rejects_stale_failure_and_session_replacement() {
        let engine = Engine::new();
        let old = engine.begin_native_frame();
        let newest = engine.begin_native_frame();
        let error = core::SessionError::Render(carto_render::RenderError::NativeResourceRefused {
            reason: "held model".into(),
            scope_id: 7,
            capacity_epoch: 8,
        });
        engine.finish_native_frame(newest, Some(&error));
        assert_eq!(
            engine.last_native_resource_refusal(),
            Some(NativeResourceRefusalReceipt {
                reason: "held model".into(),
                frame_request: newest,
                scope_id: 7,
                capacity_epoch: 8
            })
        );
        engine.finish_native_frame(old, None);
        assert!(engine.last_native_resource_refusal().is_some());
        let successful = engine.begin_native_frame();
        engine.finish_native_frame(successful, None);
        engine.finish_native_frame(newest, Some(&error));
        assert!(engine.last_native_resource_refusal().is_none());
        let request = engine.begin_native_frame();
        engine.finish_native_frame(request, Some(&error));
        engine
            .new_project("replacement clears recovery".into())
            .unwrap();
        assert!(engine.last_native_resource_refusal().is_none());
        engine.finish_native_frame(request, Some(&error));
        assert!(engine.last_native_resource_refusal().is_none());
    }

    #[test]
    fn rejected_session_replacement_preserves_current_native_refusal() {
        let engine = Engine::new();
        let request = engine.begin_native_frame();
        let error = core::SessionError::Render(carto_render::RenderError::NativeResourceRefused {
            reason: "held model".into(),
            scope_id: 7,
            capacity_epoch: 8,
        });
        engine.finish_native_frame(request, Some(&error));
        let before = engine.last_native_resource_refusal();
        let document_id = engine.document_id();
        let job = engine
            .job_registry()
            .register(core::JobSpec::export(
                "export.raster.run",
                core::JobRequest::default(),
            ))
            .unwrap();
        let core::JobTicket::New(job) = job else {
            panic!("fresh registry must create a new job");
        };
        job.start().unwrap();
        assert!(
            engine
                .new_project("active job prevents replacement".into())
                .is_err()
        );
        assert_eq!(engine.document_id(), document_id);
        assert_eq!(engine.last_native_resource_refusal(), before);
        job.finish(Ok(()), Vec::new(), None).unwrap();
        engine.new_project("quiescent replacement".into()).unwrap();
        assert!(engine.last_native_resource_refusal().is_none());
    }

    #[test]
    fn shared_replacement_routes_invalidate_old_frames_only_after_success() {
        use serde_json::json;
        for mode in 0..6 {
            let engine = Engine::new();
            let document_id = engine.document_id();
            let request = engine.begin_native_frame();
            let error =
                core::SessionError::Render(carto_render::RenderError::NativeResourceRefused {
                    reason: "held model".into(),
                    scope_id: 7,
                    capacity_epoch: 8,
                });
            engine.finish_native_frame(request, Some(&error));
            let before = engine.last_native_resource_refusal();
            let job = engine
                .job_registry()
                .register(core::JobSpec::export(
                    "export.raster.run",
                    core::JobRequest::default(),
                ))
                .unwrap();
            let core::JobTicket::New(job) = job else {
                panic!("fresh registry must create a new job");
            };
            job.start().unwrap();
            engine
                .grant_scope_json(
                    json!({
                        "operations": ["document.project.open_blank"],
                        "targets": ["unused optional package destination"],
                        "effects": ["staged_destructive_edit"],
                        "max_bytes": null,
                        "revision": engine.revision(),
                    })
                    .to_string(),
                )
                .unwrap();
            let invoke = || {
                let op = "document.project.open_blank";
                let args = json!({"name":"replacement"});
                let full = json!({"operation_id":op,"arguments":args});
                match mode {
                    0 => engine.invoke(op.into(), args.to_string(), None, None),
                    1 => engine.invoke_request(full.to_string()),
                    2 => engine.invoke_agent(op.into(), args.to_string(), None, None),
                    3 => engine.invoke_agent_for_document(
                        document_id.clone(),
                        op.into(),
                        args.to_string(),
                        None,
                        None,
                    ),
                    4 => engine.invoke_agent_request(full.to_string()),
                    _ => engine
                        .invoke_agent_request_for_document(document_id.clone(), full.to_string()),
                }
                .unwrap()
            };
            let rejected: serde_json::Value = serde_json::from_str(&invoke()).unwrap();
            assert_ne!(rejected["outcome"], "success", "mode {mode}: {rejected}");
            assert_eq!(engine.document_id(), document_id);
            assert_eq!(engine.last_native_resource_refusal(), before);
            job.finish(Ok(()), Vec::new(), None).unwrap();
            let accepted: serde_json::Value = serde_json::from_str(&invoke()).unwrap();
            assert_eq!(accepted["outcome"], "success", "mode {mode}: {accepted}");
            assert_ne!(engine.document_id(), document_id);
            assert!(engine.last_native_resource_refusal().is_none());
            engine.finish_native_frame(request, Some(&error));
            assert!(engine.last_native_resource_refusal().is_none());
        }
    }

    #[test]
    fn same_document_package_reopen_invalidates_old_native_frame() {
        use serde_json::json;
        let engine = Engine::new();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("same-document.bcarto");
        engine.save_package(path.to_string_lossy().into()).unwrap();
        let document_id = engine.document_id();
        let request = engine.begin_native_frame();
        let error = core::SessionError::Render(carto_render::RenderError::NativeResourceRefused {
            reason: "held model".into(),
            scope_id: 7,
            capacity_epoch: 8,
        });
        engine.finish_native_frame(request, Some(&error));
        engine
            .grant_scope_json(
                json!({
                    "operations": ["document.package.open"],
                    "targets": [path],
                    "effects": ["staged_destructive_edit"],
                    "max_bytes": null,
                    "revision": engine.revision(),
                })
                .to_string(),
            )
            .unwrap();
        let result: serde_json::Value = serde_json::from_str(
            &engine
                .invoke_agent_request_for_document(
                    document_id.clone(),
                    json!({
                        "operation_id":"document.package.open", "arguments":{"path":path},
                    })
                    .to_string(),
                )
                .unwrap(),
        )
        .unwrap();
        assert_eq!(result["outcome"], "success", "{result}");
        assert_eq!(engine.document_id(), document_id);
        assert!(engine.last_native_resource_refusal().is_none());
        engine.finish_native_frame(request, Some(&error));
        assert!(engine.last_native_resource_refusal().is_none());
    }

    #[test]
    fn native_hook_global_owner_and_real_canvas_refusal_are_process_isolated() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "native_resources::tests::native_hook_child",
                "--nocapture",
            ])
            .env("CARTO_NATIVE_RESOURCE_TEST_CHILD", "1")
            .status()
            .unwrap();
        assert!(status.success());
    }

    #[test]
    fn native_hook_child() {
        if std::env::var("CARTO_NATIVE_RESOURCE_TEST_CHILD").as_deref() != Ok("1") {
            return;
        }
        use carto_render::metal::offscreen::Offscreen;
        let source = Arc::new(Source::default());
        install_process_native_resources(source.clone()).unwrap();
        assert!(install_process_native_resources(Arc::new(Source::default())).is_err());
        assert!(source.observer.lock().unwrap().is_some());
        let engine = Engine::new();
        assert!(install_process_native_resources(Arc::new(Source::default())).is_err());
        let Some(gpu) = Offscreen::for_test("native_hook_child") else {
            return;
        };
        let texture = gpu.texture(32, 32);
        let target = gpu.target(&texture);
        let handle = |ptr: *const std::ffi::c_void| ptr.expose_provenance() as u64;
        let frame = || {
            engine.render_into_texture(
                handle(target.device),
                handle(target.queue),
                handle(target.texture),
                32,
                32,
                1.,
                engine.view_extent(),
                crate::CanvasFrame::Settled,
            )
        };
        frame().unwrap();
        engine.session.lock().unwrap().wait_for_scene();
        frame().unwrap();
        let retained_frame = gpu.read_rgba(&texture);
        assert!(
            !source.live.lock().unwrap().is_empty(),
            "renderer cache has an actual host reservation"
        );
        source.refused.store(true, Ordering::Release);
        assert!(
            frame()
                .unwrap_err()
                .to_string()
                .contains("local model budget retained")
        );
        assert_eq!(
            gpu.read_rgba(&texture),
            retained_frame,
            "refusal preserves the last visible pixels"
        );
        let receipt = engine.last_native_resource_refusal().unwrap();
        assert_ne!(receipt.scope_id, 0);
        assert_eq!(receipt.capacity_epoch, 9);
        source.refused.store(false, Ordering::Release);
        // The native notifier is called off the reservation stack, without an
        // engine lock or actor hop. Recovery invalidates its old frame receipt.
        source
            .observer
            .lock()
            .unwrap()
            .clone()
            .unwrap()
            .capacity_changed();
        frame().unwrap();
        assert!(engine.last_native_resource_refusal().is_none());
        drop(engine);
        // The production renderer and terrain scheduler are process-owned,
        // so their cache/metadata grants outlive this document. Replacing the
        // renderer's queue drains the old context and its physical GPU work.
        let replacement = Offscreen::for_test("native_hook_replacement_queue").unwrap();
        let replacement_texture = replacement.texture(2, 2);
        let replacement_target = replacement.target(&replacement_texture);
        unsafe {
            carto_render::metal::with_shared_renderer(
                replacement_target.device,
                replacement_target.queue,
                |_| Ok(()),
            )
        }
        .unwrap();
        let preview: Vec<_> = source
            .live
            .lock()
            .unwrap()
            .values()
            .filter(|(_, kind)| *kind == NativeResourceKind::Preview)
            .copied()
            .collect();
        assert!(
            preview.is_empty(),
            "old cache/frame/GPU guards retire when the queue is replaced; the replacement has not drawn or allocated its cache yet"
        );
    }
}
