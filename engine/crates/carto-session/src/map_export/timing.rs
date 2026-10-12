//! Opt-in fixed-size spans around the ordinary immutable export. No per-strip
//! trace or alternate renderer. Inclusive spans are explicitly nested.
use crate::{SessionError, terrain_render::WarpStats};
use carto_terrain::{TerrainMemoryReservation, TerrainReadControl};
use serde::Serialize;
use std::{
    sync::{Arc, Mutex},
    time::Instant,
};

#[derive(Debug, Default, Clone, Copy, Serialize)]
pub struct MapExportTimings {
    pub capture_attempts: u64,
    pub prepare_attempts: u64,
    pub run_attempts: u64,
    pub committed_runs: u64,
    pub failed_or_cancelled_runs: u64,
    pub capture_ns: u64,
    pub prepare_ns: u64,
    pub terrain_prepare_ns: u64,
    pub scene_build_ns: u64,
    pub snapshot_finish_ns: u64,
    pub worker_open_ns: u64,
    pub run_ns: u64,
    pub terrain_render_ns: u64,
    pub composition_ns: u64,
    pub encoder_write_ns: u64,
    pub encoder_finish_ns: u64,
    /// JPEG's shared writer pulls strips itself. This span includes terrain,
    /// composition and encoding; no subtraction is claimed to be encoder CPU.
    pub jpeg_stream_inclusive_ns: u64,
    /// SVG stream serializes vector XML and image PNGs while pulling terrain.
    pub svg_stream_inclusive_ns: u64,
    pub sidecars_ns: u64,
    /// Includes file synchronization, publication lock, rename/rollback.
    pub publication_ns: u64,
    /// Completed warps only; failed work is still in terrain_render_ns/run_ns.
    pub warp: crate::terrain_render::WarpTimings,
    pub completed_warps: u64,
    pub completed_strips: u64,
    pub cpu_nodes: u64,
    pub metal_nodes: u64,
    pub cached_nodes: u64,
    /// Deduplicated reason strings plus omitted reasons, summed per completed
    /// warp. This is not the number of CPU-fallback node executions.
    pub fallback_reason_observations: u64,
    pub saturated: bool,
    /// Shared terrain ledger, not total process RSS. High-water is cumulative
    /// for the process/control ledger and is never reset between requests.
    pub ledger_limit_bytes: u64,
    pub ledger_live_bytes: u64,
    pub ledger_high_water_bytes: u64,
}
#[derive(Clone, Copy)]
pub(super) enum Phase {
    Capture,
    Prepare,
    TerrainPrepare,
    SceneBuild,
    SnapshotFinish,
    WorkerOpen,
    Run,
    TerrainRender,
    Composition,
    EncoderWrite,
    EncoderFinish,
    JpegStream,
    SvgStream,
    Sidecars,
    Publication,
}
struct State {
    values: Mutex<MapExportTimings>,
    _lease: TerrainMemoryReservation,
}
#[derive(Clone)]
pub(super) struct Timings(Arc<State>);
impl Timings {
    pub fn new(control: &TerrainReadControl) -> Result<Self, SessionError> {
        let lease = control.reserve_bytes(std::mem::size_of::<State>() as u64 + 128)?;
        Ok(Self(Arc::new(State {
            values: Mutex::new(MapExportTimings::default()),
            _lease: lease,
        })))
    }
    pub fn snapshot(&self) -> MapExportTimings {
        *self
            .0
            .values
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    fn update(&self, f: impl FnOnce(&mut MapExportTimings)) {
        f(&mut self
            .0
            .values
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner));
    }
    pub fn completed_warp(&self, stats: &WarpStats) {
        self.update(|v| {
            let mut saturated = v.saturated || stats.timings.saturated;
            macro_rules! sum {
                ($dst:expr, $src:expr) => {
                    add(&mut $dst, $src, &mut saturated);
                };
            }
            sum!(v.completed_warps, 1);
            sum!(v.cpu_nodes, stats.cpu_nodes);
            sum!(v.metal_nodes, stats.metal_nodes);
            sum!(v.cached_nodes, stats.cached_nodes);
            sum!(
                v.fallback_reason_observations,
                stats.fallback_reasons.as_slice().len() as u64
            );
            sum!(
                v.fallback_reason_observations,
                stats.omitted_fallback_reasons
            );
            sum!(v.warp.source_ns, stats.timings.source_ns);
            sum!(v.warp.crop_ns, stats.timings.crop_ns);
            sum!(v.warp.node_wall_ns, stats.timings.node_wall_ns);
            sum!(v.warp.cpu_ns, stats.timings.cpu_ns);
            sum!(v.warp.upload_ns, stats.timings.upload_ns);
            sum!(v.warp.gpu_ns, stats.timings.gpu_ns);
            sum!(v.warp.readback_ns, stats.timings.readback_ns);
            sum!(v.warp.warp_ns, stats.timings.warp_ns);
            v.warp.saturated |= saturated;
            v.saturated = saturated;
        });
    }
    pub fn strip(&self) {
        self.update(|v| add(&mut v.completed_strips, 1, &mut v.saturated));
    }
    pub fn outcome(&self, committed: bool) {
        self.update(|v| {
            add(
                if committed {
                    &mut v.committed_runs
                } else {
                    &mut v.failed_or_cancelled_runs
                },
                1,
                &mut v.saturated,
            )
        });
    }
    fn record(&self, phase: Phase, ns: u64, overflow: bool) {
        self.update(|v| {
            v.saturated |= overflow;
            let field = match phase {
                Phase::Capture => {
                    add(&mut v.capture_attempts, 1, &mut v.saturated);
                    &mut v.capture_ns
                }
                Phase::Prepare => {
                    add(&mut v.prepare_attempts, 1, &mut v.saturated);
                    &mut v.prepare_ns
                }
                Phase::Run => {
                    add(&mut v.run_attempts, 1, &mut v.saturated);
                    &mut v.run_ns
                }
                Phase::TerrainPrepare => &mut v.terrain_prepare_ns,
                Phase::SceneBuild => &mut v.scene_build_ns,
                Phase::SnapshotFinish => &mut v.snapshot_finish_ns,
                Phase::WorkerOpen => &mut v.worker_open_ns,
                Phase::TerrainRender => &mut v.terrain_render_ns,
                Phase::Composition => &mut v.composition_ns,
                Phase::EncoderWrite => &mut v.encoder_write_ns,
                Phase::EncoderFinish => &mut v.encoder_finish_ns,
                Phase::JpegStream => &mut v.jpeg_stream_inclusive_ns,
                Phase::SvgStream => &mut v.svg_stream_inclusive_ns,
                Phase::Sidecars => &mut v.sidecars_ns,
                Phase::Publication => &mut v.publication_ns,
            };
            add(field, ns, &mut v.saturated);
        });
    }
}
fn add(target: &mut u64, value: u64, saturated: &mut bool) {
    match target.checked_add(value) {
        Some(sum) => *target = sum,
        None => {
            *target = u64::MAX;
            *saturated = true;
        }
    }
}
/// No clock read, allocation or lock at scope exit when measurement is off.
pub(super) struct Span(Option<(Timings, Phase, Instant)>);
impl Span {
    pub fn new(timing: Option<Timings>, phase: Phase) -> Self {
        Self(timing.map(|t| (t, phase, Instant::now())))
    }
}
impl Drop for Span {
    fn drop(&mut self) {
        if let Some((timing, phase, start)) = self.0.take() {
            let ns = start.elapsed().as_nanos();
            timing.record(
                phase,
                ns.min(u128::from(u64::MAX)) as u64,
                ns > u128::from(u64::MAX),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nested_phase_accounting_is_fixed_saturating_and_keeps_failures() {
        let control = TerrainReadControl::new(1 << 20).unwrap();
        let timing = Timings::new(&control).unwrap();
        timing.record(Phase::Run, 100, false);
        timing.record(Phase::TerrainRender, 70, false);
        timing.record(Phase::EncoderWrite, 10, false);
        timing.outcome(false);
        let v = timing.snapshot();
        assert_eq!(
            (
                v.run_attempts,
                v.run_ns,
                v.terrain_render_ns,
                v.encoder_write_ns
            ),
            (1, 100, 70, 10)
        );
        assert_eq!((v.committed_runs, v.failed_or_cancelled_runs), (0, 1));
        timing.record(Phase::EncoderWrite, u64::MAX, false);
        assert!(timing.snapshot().saturated);
        assert_eq!(timing.snapshot().encoder_write_ns, u64::MAX);
    }
}
