//! Tiled typed execution. Results retain their memory lease; no document is mutated.
pub mod benchmark;
mod cpu;
mod illumination_cpu;
mod metal;
mod plan;
pub mod scheduler;
mod tint_cpu;
mod tone_cpu;
use crate::{BudgetedTerrainTile, ElevationProvider, TerrainReadControl, TerrainReadError};
use carto_core::terrain::*;
pub use plan::{CellInsets, CompiledTerrainPlan, required_windows};
use serde::Serialize;
use std::{
    collections::{LinkedList, VecDeque},
    sync::Arc,
    time::Instant,
};
pub type Result<T> = std::result::Result<T, TerrainReadError>;
pub(crate) fn invalid(message: impl Into<String>) -> TerrainReadError {
    TerrainReadError::InvalidConfiguration(message.into())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Backend {
    Cpu,
    Auto,
    RequireMetal,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum ActualBackend {
    Cpu,
    Metal,
    Bypass,
    Cache,
}
#[derive(Debug, Clone, Serialize)]
pub struct NodeTiming {
    pub node: String,
    pub backend: ActualBackend,
    pub fallback: Option<String>,
    pub wall_ns: u64,
    pub cpu_ns: u64,
    pub upload_ns: u64,
    pub gpu_ns: u64,
    pub readback_ns: u64,
    pub output_bytes: u64,
}
#[derive(Debug, Default, Clone, Serialize)]
pub struct ExecutionStats {
    pub source_ns: u64,
    pub crop_ns: u64,
    pub nodes: Vec<NodeTiming>,
    pub peak_terrain_bytes: u64,
    pub cache_hits: u64,
}
pub struct TerrainExecution {
    pub tile: Arc<BudgetedTerrainTile>,
    pub stats: ExecutionStats,
    _metadata: crate::TerrainMemoryReservation,
}
impl TerrainExecution {
    pub fn reserved_bytes(&self) -> u64 {
        self.tile.reserved_bytes() + self._metadata.bytes()
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
struct CacheKey {
    identity: [u8; 32],
    window: [i64; 4],
}
struct Cached {
    key: CacheKey,
    tile: Arc<BudgetedTerrainTile>,
    metadata: crate::TerrainMemoryReservation,
}
/// Worker-owned executor and optional LRU. Cached tiles retain the job ledger;
/// never share this instance across unrelated memory budgets.
pub struct TerrainExecutor {
    backend: Backend,
    cache_limit: u64,
    cache: LinkedList<Cached>,
    cache_bytes: u64,
    metal: Option<metal::MetalBackend>,
    metal_error: Option<String>,
    ledger: Option<TerrainReadControl>,
}
impl TerrainExecutor {
    pub fn new(backend: Backend, cache_bytes: u64) -> Self {
        let (metal, metal_error) = if backend == Backend::Cpu {
            (None, None)
        } else {
            match metal::MetalBackend::new() {
                Ok(v) => (Some(v), None),
                Err(e) => (None, Some(e)),
            }
        };
        Self {
            backend,
            cache_limit: cache_bytes,
            cache: LinkedList::new(),
            cache_bytes: 0,
            metal,
            metal_error,
            ledger: None,
        }
    }
    /// Deterministic allocation-failure injection exercises the actual fallback path.
    pub fn inject_gpu_allocation_failure(&mut self, enabled: bool) {
        if let Some(metal) = self.metal.as_mut() {
            metal.inject_allocation_failure(enabled);
        }
        self.clear_cache();
    }
    /// Exercise completed-command cleanup and equivalent CPU fallback.
    #[doc(hidden)]
    pub fn inject_gpu_command_failure(&mut self, enabled: bool) {
        if let Some(metal) = self.metal.as_mut() {
            metal.inject_command_failure(enabled);
        }
        self.clear_cache();
    }
    /// Deterministic cancellation after a real command is submitted, before its
    /// completion wait. No output may escape this path, even in Auto mode.
    #[doc(hidden)]
    pub fn inject_gpu_cancellation_after_submit(&mut self, enabled: bool) {
        if let Some(metal) = self.metal.as_mut() {
            metal.inject_cancellation_after_submit(enabled);
        }
        self.clear_cache();
    }
    pub fn metal_unavailable_reason(&self) -> Option<&str> {
        self.metal_error.as_deref()
    }
    pub fn metal_available(&self) -> bool {
        self.metal.is_some()
    }
    pub fn clear_cache(&mut self) {
        self.cache.clear();
        self.cache_bytes = 0;
    }
    pub fn execute_window(
        &mut self,
        plan: &CompiledTerrainPlan,
        provider: &mut dyn ElevationProvider,
        window: GridWindow,
        control: &TerrainReadControl,
    ) -> Result<TerrainExecution> {
        self.execute_window_with_masks(
            plan,
            provider,
            &mut crate::masks::NoVectorMasks,
            window,
            control,
        )
    }
    pub fn execute_window_with_masks(
        &mut self,
        plan: &CompiledTerrainPlan,
        provider: &mut dyn ElevationProvider,
        masks: &mut dyn crate::masks::VectorMaskProvider,
        window: GridWindow,
        control: &TerrainReadControl,
    ) -> Result<TerrainExecution> {
        self.execute_window_with_resources(
            plan,
            provider,
            masks,
            &mut crate::retouch::NoTerrainRetouch,
            window,
            control,
        )
    }
    /// Document artwork and polygon masks share the caller's execution ledger.
    /// Resource revisions participate only in nodes that actually consume them.
    #[allow(clippy::too_many_arguments)]
    pub fn execute_window_with_resources(
        &mut self,
        plan: &CompiledTerrainPlan,
        provider: &mut dyn ElevationProvider,
        masks: &mut dyn crate::masks::VectorMaskProvider,
        retouch: &mut dyn crate::retouch::TerrainRetouchProvider,
        window: GridWindow,
        control: &TerrainReadControl,
    ) -> Result<TerrainExecution> {
        control.check_cancelled()?;
        retouch.validate_grid(plan.grid())?;
        if self.backend == Backend::RequireMetal && plan.requires_canonical_cpu_preparation() {
            return Err(invalid(
                "this sensitive transfer or hard-threshold graph requires canonical CPU preparation; RequireMetal cannot execute it; choose CPU or Auto",
            ));
        }
        masks.validate_grid(plan.grid())?;
        if provider.grid() != plan.grid() {
            return Err(invalid("provider grid differs from compiled plan"));
        }
        if self
            .ledger
            .as_ref()
            .is_some_and(|v| !v.same_budget(control))
        {
            self.clear_cache();
        }
        self.ledger = Some(control.clone());
        let result = self.execute_once(plan, provider, masks, retouch, window, control, true);
        if matches!(result, Err(TerrainReadError::BudgetExceeded { .. })) && !self.cache.is_empty()
        {
            self.clear_cache();
            // Retry without optional caching: intermediate branch entries must not
            // recreate the memory pressure that caused this retry.
            self.execute_once(plan, provider, masks, retouch, window, control, false)
        } else {
            result
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn execute_once(
        &mut self,
        plan: &CompiledTerrainPlan,
        provider: &mut dyn ElevationProvider,
        masks: &mut dyn crate::masks::VectorMaskProvider,
        retouch: &mut dyn crate::retouch::TerrainRetouchProvider,
        window: GridWindow,
        control: &TerrainReadControl,
        cache_results: bool,
    ) -> Result<TerrainExecution> {
        let metadata = control.reserve_bytes((plan.steps.len() as u64 + 1) * 4096)?;
        let needed = plan.required_windows(window)?;
        let mut stats = ExecutionStats::default();
        let mut digests = vec![[0u8; 32]; needed.len()];
        digests[0] = plan.elevation_identity;
        let mut values: Vec<Option<Arc<BudgetedTerrainTile>>> = vec![None; needed.len()];
        let mut consumers = vec![0usize; needed.len()];
        for (i, edges) in plan.edges.iter().enumerate() {
            if needed[i].is_some() {
                for &(input, _) in edges {
                    consumers[input] += 1;
                }
            }
        }
        consumers[plan.output] += 1;
        if let Some(source_window) = needed[0] {
            let start = Instant::now();
            let tile = provider.read(source_window, control)?;
            if tile.window != source_window || !matches!(tile.values, TerrainValues::Elevation(_)) {
                return Err(invalid("provider returned incorrect elevation window/type"));
            }
            values[0] = Some(Arc::new(tile));
            stats.source_ns = ns(start);
        }
        for (step_index, step) in plan.steps.iter().enumerate() {
            let i = step_index + 1;
            let Some(w) = needed[i] else { continue };
            control.check_cancelled()?;
            let external = if step.node.enabled {
                if let TerrainOperation::VectorMaskV1 { layer, filter } = &step.node.operation {
                    Some(
                        masks
                            .revision(*layer, filter.as_deref())
                            .ok_or_else(|| invalid("vector mask has not been prepared"))?,
                    )
                } else if let TerrainOperation::RetouchShadeV1 { edits, .. }
                | TerrainOperation::PaintedMaskV1 { edits } = &step.node.operation
                {
                    Some(
                        retouch
                            .revision(*edits)
                            .ok_or_else(|| invalid("retouch artwork has not been prepared"))?,
                    )
                } else {
                    None
                }
            } else {
                None
            };
            let intended = if external.is_some() {
                step.node.operation.algorithm_id()
            } else if step.canonical_cpu || self.backend == Backend::Cpu {
                "cpu-reference/1"
            } else {
                "metal/1"
            };
            let mut key = CacheKey {
                identity: plan.node_identity(i, &digests, external, intended),
                window: [w.x, w.y, w.width.into(), w.height.into()],
            };
            let start = Instant::now();
            let mut timing = NodeTiming {
                node: step.node.id.0.to_string(),
                backend: ActualBackend::Cpu,
                fallback: None,
                wall_ns: 0,
                cpu_ns: 0,
                upload_ns: 0,
                gpu_ns: 0,
                readback_ns: 0,
                output_bytes: 0,
            };
            let cached = self.cache.iter().position(|c| c.key == key).map(|at| {
                let mut tail = self.cache.split_off(at);
                let entry = tail.pop_front().expect("cache position");
                self.cache.append(&mut tail);
                let tile = Arc::clone(&entry.tile);
                self.cache.push_front(entry);
                tile
            });
            let result = if let Some(tile) = cached {
                stats.cache_hits += 1;
                timing.backend = ActualBackend::Cache;
                tile
            } else {
                let inputs = step
                    .inputs
                    .iter()
                    .map(|index| {
                        values[*index]
                            .as_ref()
                            .ok_or_else(|| invalid("missing live dependency"))
                    })
                    .collect::<Result<Vec<_>>>()?;
                let tiles: Vec<&TerrainTile> =
                    inputs.iter().map(|tile| &***tile as &TerrainTile).collect();
                let tile = if !step.node.enabled {
                    let input = inputs
                        .first()
                        .ok_or_else(|| invalid("missing bypass dependency"))?;
                    timing.backend = ActualBackend::Bypass;
                    if input.window == w {
                        Arc::clone(input)
                    } else {
                        Arc::new(cpu::crop(input, w, control)?)
                    }
                } else if let TerrainOperation::VectorMaskV1 { layer, filter } =
                    &step.node.operation
                {
                    let started = Instant::now();
                    let tile = masks.read(*layer, filter.as_deref(), w, control)?;
                    if tile.window != w || !matches!(tile.values, TerrainValues::Mask(_)) {
                        return Err(invalid(
                            "vector provider returned incorrect mask window/type",
                        ));
                    }
                    timing.cpu_ns = ns(started);
                    Arc::new(tile)
                } else if let TerrainOperation::RetouchShadeV1 { edits, .. }
                | TerrainOperation::PaintedMaskV1 { edits } = &step.node.operation
                {
                    let started = Instant::now();
                    let field = retouch.read(*edits, w, control)?;
                    if field.window() != w {
                        return Err(invalid("retouch provider returned incorrect window"));
                    }
                    let tile =
                        if matches!(step.node.operation, TerrainOperation::PaintedMaskV1 { .. }) {
                            field.into_mask(control)?
                        } else {
                            field.apply_shade(
                                tiles
                                    .first()
                                    .ok_or_else(|| invalid("missing retouch shade input"))?,
                                control,
                            )?
                        };
                    timing.cpu_ns = ns(started);
                    Arc::new(tile)
                } else {
                    if step.canonical_cpu && self.backend != Backend::Cpu {
                        timing.fallback = Some(
                            "canonical CPU preparation for sensitive transfer precision or exact hard-threshold classification".into(),
                        );
                    }
                    let gpu = if self.backend == Backend::Cpu || step.canonical_cpu {
                        None
                    } else {
                        Some(if let Some(metal) = self.metal.as_mut() {
                            let resolved =
                                illumination_cpu::resolved_operation(&step.operation, plan.quality);
                            metal.execute(
                                resolved.as_ref(),
                                &tiles,
                                w,
                                &plan.grid,
                                control,
                                &mut timing,
                            )
                        } else {
                            Err(self
                                .metal_error
                                .clone()
                                .unwrap_or_else(|| "Metal unavailable".into())
                                .into())
                        })
                    };
                    match gpu {
                        Some(Ok(tile)) => Arc::new(tile),
                        Some(Err(error)) => {
                            control.check_cancelled()?;
                            let reason = match error {
                                metal::ExecutionError::Terrain(error) => {
                                    if self.backend == Backend::RequireMetal
                                        || matches!(error, TerrainReadError::Cancelled)
                                        || (matches!(
                                            error,
                                            TerrainReadError::BudgetExceeded { .. }
                                        ) && !self.cache.is_empty())
                                    {
                                        return Err(error);
                                    }
                                    // With no optional cache left, Auto may still use the
                                    // equivalent CPU kernel when native buffers cannot fit.
                                    error.to_string()
                                }
                                metal::ExecutionError::Backend(reason) => reason,
                            };
                            if self.backend == Backend::RequireMetal {
                                return Err(invalid(format!(
                                    "required Metal execution failed: {reason}"
                                )));
                            }
                            timing.fallback = Some(reason.chars().take(1024).collect());
                            timing.backend = ActualBackend::Cpu;
                            Arc::new(cpu::execute(
                                &step.operation,
                                &tiles,
                                w,
                                plan,
                                control,
                                &mut timing,
                            )?)
                        }
                        None => Arc::new(cpu::execute(
                            &step.operation,
                            &tiles,
                            w,
                            plan,
                            control,
                            &mut timing,
                        )?),
                    }
                };
                control.check_cancelled()?;
                // Account for linked entries and their node links too. Optional
                // caching never changes admission of an otherwise valid result.
                let entry_bytes = (2 * size_of::<Cached>()) as u64;
                let cache_cost = tile.reserved_bytes() + entry_bytes;
                if timing.backend == ActualBackend::Cpu && external.is_none() {
                    key.identity = plan.node_identity(i, &digests, external, "cpu-reference/1");
                }
                if cache_results
                    && (timing.fallback.is_none() || step.canonical_cpu)
                    && cache_cost <= self.cache_limit
                {
                    while self.cache_bytes + cache_cost > self.cache_limit {
                        if let Some(old) = self.cache.pop_back() {
                            self.cache_bytes -= old.tile.reserved_bytes() + old.metadata.bytes();
                        } else {
                            break;
                        }
                    }
                    if let Ok(metadata) = control.reserve_bytes(entry_bytes) {
                        self.cache_bytes += cache_cost;
                        self.cache.push_front(Cached {
                            key: key.clone(),
                            tile: Arc::clone(&tile),
                            metadata,
                        });
                    }
                }
                tile
            };
            digests[i] = key.identity;
            timing.wall_ns = ns(start);
            timing.output_bytes = result.reserved_bytes();
            stats.nodes.push(timing);
            values[i] = Some(result);
            for &(input, _) in &plan.edges[i] {
                consumers[input] -= 1;
                if consumers[input] == 0 {
                    values[input] = None;
                }
            }
        }
        control.check_cancelled()?;
        let result = values[plan.output]
            .take()
            .ok_or_else(|| invalid("plan produced no output"))?;
        let start = Instant::now();
        let tile = if result.window == window {
            result
        } else {
            Arc::new(cpu::crop(&result, window, control)?)
        };
        stats.crop_ns = ns(start);
        stats.peak_terrain_bytes = control.peak_bytes();
        Ok(TerrainExecution {
            tile,
            stats,
            _metadata: metadata,
        })
    }
}
pub(crate) fn ns(start: Instant) -> u64 {
    start.elapsed().as_nanos().min(u64::MAX as u128) as u64
}
pub fn compiled_kernel_identity() -> &'static str {
    metal::KERNEL_ID
}

#[derive(Debug, Clone, Serialize)]
pub struct CompiledKernelInfo {
    pub sha256: String,
    pub build_id: String,
    pub bytes: u64,
}
/// Hash the actual embedded resource at runtime, so the FFI packaging path
/// retains it even before the native authoring UI starts executing terrain.
pub fn compiled_kernel_info() -> CompiledKernelInfo {
    use sha2::{Digest, Sha256};
    let bytes = metal::kernel_bytes();
    CompiledKernelInfo {
        sha256: format!("{:x}", Sha256::digest(bytes)),
        build_id: compiled_kernel_identity().into(),
        bytes: bytes.len() as u64,
    }
}
