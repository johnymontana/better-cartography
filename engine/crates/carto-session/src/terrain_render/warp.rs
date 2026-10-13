//! Bounded display-only warp of the fixed processing Color grid.
//!
//! V1 uses a nine-point sampled-domain approximation, not exact projection-domain
//! clipping: a patch whose nine probes are all invalid is transparent. Mixed
//! patches subdivide to depth 12; unresolved leaves may discard at most 1/1024
//! of an output pixel. Unsampled valid islands are not guaranteed. Finite folds
//! and unresolved curvature are errors, never missing coverage. Color weights
//! always use the complete output-pixel area, including transparent support.
use std::{sync::Arc, time::Instant};

use carto_core::{
    display_list::ImagePixels,
    terrain::{GridWindow, TerrainValues},
};
use carto_data::terrain::TerrainDisplayTransform;
use carto_render::terrain_scene::TerrainOutputGrid;
use carto_terrain::{
    BudgetedTerrainTile, ElevationProvider, TerrainMemoryReservation, TerrainReadControl,
    TerrainReadError,
    color_sampling::{ColorSamplerV1, ColorSamplingLimits, linear_premultiplied_to_rgba8},
    executor::{ActualBackend, CompiledTerrainPlan, ExecutionStats, TerrainExecutor},
    masks::VectorMaskProvider,
};
use serde::{Serialize, Serializer};

type Result<T> = std::result::Result<T, TerrainReadError>;
type Point = [f64; 2];
const WINDOW_SIDE: u32 = 128;
const CACHE_WINDOWS: usize = 8;
const OUTPUT_BLOCK: u32 = 16;
const MAX_OUTPUT_PIXELS: u64 = 16_777_216;
const DOMAIN_DEPTH: u8 = 12;
const FINITE_DEPTH: u8 = 6;
const CURVATURE_PIXELS: f64 = 0.05;
const PIXEL_AREA_UNITS: u64 = 1 << (2 * DOMAIN_DEPTH);
const MAX_UNRESOLVED_UNITS: u64 = PIXEL_AREA_UNITS / 1024;
const MAX_FALLBACKS: usize = 8;
const MAX_REASON_BYTES: usize = 4096;
// Fixed adaptive stack, eight Arc/window entries, bounded diagnostics and their
// temporary copies. Returned diagnostics retain this lease across status clones.
const METADATA_BYTES: u64 = 64 * 1024;

/// Work caps, independent of physical processing resolution or graph radii.
/// They may be lowered for an interactive/job policy; exceeding one is an error.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct WarpLimits {
    pub max_cells_per_footprint: u64,
    pub max_total_contributions: u64,
    pub max_transform_samples: u64,
    pub max_executed_windows: u64,
    pub max_patches_per_pixel: u64,
}
impl Default for WarpLimits {
    fn default() -> Self {
        Self {
            max_cells_per_footprint: 65_536,
            max_total_contributions: 256_000_000,
            max_transform_samples: 512_000_000,
            max_executed_windows: 65_536,
            max_patches_per_pixel: 65_536,
        }
    }
}
impl WarpLimits {
    fn validate(self) -> Result<()> {
        if self.max_cells_per_footprint == 0
            || self.max_total_contributions == 0
            || self.max_transform_samples < 9
            || self.max_executed_windows == 0
            || self.max_patches_per_pixel == 0
        {
            return Err(invalid(
                "terrain display work limits must be nonzero (at least nine transform probes)",
            ));
        }
        Ok(())
    }
}

#[derive(Debug)]
struct FallbackStorage {
    reasons: Vec<String>,
    _lease: Arc<TerrainMemoryReservation>,
}
#[derive(Debug, Clone)]
pub struct WarpFallbackReasons(Arc<FallbackStorage>);
impl WarpFallbackReasons {
    pub fn as_slice(&self) -> &[String] {
        &self.0.reasons
    }
}
impl Serialize for WarpFallbackReasons {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        self.0.reasons.serialize(serializer)
    }
}
/// Fixed aggregate timings, not a per-window trace. Source includes native
/// read + processing-grid warp. Node CPU is elapsed wall time, not OS CPU time.
/// `warp_ns` includes these nested spans: do not add them into a total.
#[derive(Debug, Default, Clone, Copy, Serialize)]
pub struct WarpTimings {
    pub source_ns: u64,
    pub crop_ns: u64,
    pub node_wall_ns: u64,
    pub cpu_ns: u64,
    pub upload_ns: u64,
    pub gpu_ns: u64,
    pub readback_ns: u64,
    pub warp_ns: u64,
    pub saturated: bool,
}
impl WarpTimings {
    fn add(target: &mut u64, value: u64, saturated: &mut bool) {
        match target.checked_add(value) {
            Some(sum) => *target = sum,
            None => {
                *target = u64::MAX;
                *saturated = true;
            }
        }
    }
    fn capture(&mut self, stats: &ExecutionStats) {
        Self::add(&mut self.source_ns, stats.source_ns, &mut self.saturated);
        Self::add(&mut self.crop_ns, stats.crop_ns, &mut self.saturated);
        for node in &stats.nodes {
            Self::add(&mut self.node_wall_ns, node.wall_ns, &mut self.saturated);
            Self::add(&mut self.cpu_ns, node.cpu_ns, &mut self.saturated);
            Self::add(&mut self.upload_ns, node.upload_ns, &mut self.saturated);
            Self::add(&mut self.gpu_ns, node.gpu_ns, &mut self.saturated);
            Self::add(&mut self.readback_ns, node.readback_ns, &mut self.saturated);
        }
    }
}

pub(super) fn elapsed_ns(start: Instant) -> u64 {
    start.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64
}

#[derive(Debug, Clone, Serialize)]
pub struct WarpStats {
    pub limits: WarpLimits,
    pub timings: WarpTimings,
    pub output_pixels: u64,
    pub transform_samples: u64,
    pub candidate_contributions: u64,
    pub executed_windows: u64,
    pub window_cache_hits: u64,
    pub executor_cache_hits: u64,
    pub adaptive_leaves: u64,
    pub max_depth: u8,
    pub sampled_outside_leaves: u64,
    pub unresolved_domain_pixels: u64,
    pub max_discarded_pixel_fraction: f64,
    pub cpu_nodes: u64,
    pub metal_nodes: u64,
    pub bypass_nodes: u64,
    pub cached_nodes: u64,
    pub fallback_reasons: WarpFallbackReasons,
    pub omitted_fallback_reasons: u64,
}
/// Synthetic controller fixtures retain the same diagnostic-storage lease as a
/// worker-produced result, without invoking source preparation or rendering.
#[cfg(test)]
pub(super) fn empty_stats(control: &TerrainReadControl) -> Result<WarpStats> {
    Ok(WarpStats {
        limits: WarpLimits::default(),
        timings: WarpTimings::default(),
        output_pixels: 0,
        transform_samples: 0,
        candidate_contributions: 0,
        executed_windows: 0,
        window_cache_hits: 0,
        executor_cache_hits: 0,
        adaptive_leaves: 0,
        max_depth: 0,
        sampled_outside_leaves: 0,
        unresolved_domain_pixels: 0,
        max_discarded_pixel_fraction: 0.,
        cpu_nodes: 0,
        metal_nodes: 0,
        bypass_nodes: 0,
        cached_nodes: 0,
        omitted_fallback_reasons: 0,
        fallback_reasons: WarpFallbackReasons(Arc::new(FallbackStorage {
            reasons: Vec::new(),
            _lease: Arc::new(control.reserve_bytes(METADATA_BYTES)?),
        })),
    })
}

pub(super) struct WarpedTerrainImage {
    pub pixels: ImagePixels,
    pub stats: WarpStats,
}

fn unsupported(message: &str) -> TerrainReadError {
    TerrainReadError::UnsupportedFootprint(message.into())
}
fn invalid(message: &str) -> TerrainReadError {
    TerrainReadError::InvalidConfiguration(message.into())
}
fn allocation(error: std::collections::TryReserveError) -> TerrainReadError {
    TerrainReadError::AllocationFailed(error.to_string())
}

pub(super) fn render(
    plan: &CompiledTerrainPlan,
    provider: &mut dyn ElevationProvider,
    masks: &mut dyn VectorMaskProvider,
    executor: &mut TerrainExecutor,
    transform: &TerrainDisplayTransform,
    output: TerrainOutputGrid,
    control: &TerrainReadControl,
) -> Result<WarpedTerrainImage> {
    render_with_limits(
        plan,
        provider,
        masks,
        executor,
        transform,
        output,
        control,
        WarpLimits::default(),
    )
}

// Keep the existing worker seam plus one explicit policy argument; replacing
// it with a borrowing facade would obscure this small off-thread adapter.
#[allow(clippy::too_many_arguments)]
pub(super) fn render_with_limits(
    plan: &CompiledTerrainPlan,
    provider: &mut dyn ElevationProvider,
    masks: &mut dyn VectorMaskProvider,
    executor: &mut TerrainExecutor,
    transform: &TerrainDisplayTransform,
    output: TerrainOutputGrid,
    control: &TerrainReadControl,
    limits: WarpLimits,
) -> Result<WarpedTerrainImage> {
    let warp_started = Instant::now();
    limits.validate()?;
    control.check_cancelled()?;
    output.validate().map_err(|e| invalid(&e.to_string()))?;
    if provider.grid() != plan.grid() {
        return Err(invalid("terrain display provider and compiled grid differ"));
    }
    let bounds = GridWindow {
        x: 0,
        y: 0,
        width: u32::try_from(plan.grid().width)
            .map_err(|_| unsupported("terrain display grid width exceeds u32"))?,
        height: u32::try_from(plan.grid().height)
            .map_err(|_| unsupported("terrain display grid height exceeds u32"))?,
    };
    let count = u64::from(output.width) * u64::from(output.height);
    if count > MAX_OUTPUT_PIXELS {
        return Err(unsupported(
            "terrain image exceeds its 16,777,216-pixel limit",
        ));
    }
    // A previously warm optional executor cache must not determine whether the
    // mandatory output allocation fits. No image is published on either failure.
    let allocate = || -> Result<_> {
        let metadata = Arc::new(control.reserve_bytes(METADATA_BYTES)?);
        let (pixels, owner) = allocate_pixels(count as usize, control)?;
        let sampler = ColorSamplerV1::new(
            ColorSamplingLimits {
                max_cells_per_footprint: limits.max_cells_per_footprint,
                max_total_contributions: limits.max_total_contributions,
            },
            control,
        )?;
        Ok((metadata, pixels, owner, sampler))
    };
    let (metadata, mut pixels, owner, mut sampler) = match allocate() {
        Err(TerrainReadError::BudgetExceeded { .. }) => {
            executor.clear_cache();
            allocate()?
        }
        result => result?,
    };
    let mut reader = WindowReader::new(
        plan,
        provider,
        masks,
        executor,
        control,
        metadata.clone(),
        limits,
    )?;
    let mut adaptive = AdaptiveStats::default();
    for by in (0..output.height).step_by(OUTPUT_BLOCK as usize) {
        for bx in (0..output.width).step_by(OUTPUT_BLOCK as usize) {
            for y in by..(by + OUTPUT_BLOCK).min(output.height) {
                for x in bx..(bx + OUTPUT_BLOCK).min(output.width) {
                    control.check_cancelled()?;
                    let value = pixel(
                        [
                            f64::from(output.offset[0]) + f64::from(x),
                            f64::from(output.offset[1]) + f64::from(y),
                        ],
                        &mut |p| {
                            let world = [
                                output.origin[0] + p[0] * output.step[0],
                                output.origin[1] - p[1] * output.step[1],
                            ];
                            transform.map_to_pixel(world)
                        },
                        &mut |quad, centre, filter| match filter {
                            Filter::Area => sampler
                                .sample_area_in_bounds(quad, bounds, |x, y| reader.read(x, y)),
                            Filter::Bilinear => {
                                sampler.sample_bilinear(centre, |x, y| reader.read(x, y))
                            }
                        },
                        &mut adaptive,
                        control,
                        limits,
                    )?;
                    let i = (y as usize * output.width as usize + x as usize) * 4;
                    pixels[i..i + 4].copy_from_slice(&linear_premultiplied_to_rgba8(value)?);
                }
            }
        }
    }
    control.check_cancelled()?;
    let mut stats = reader.finish(count, sampler.contributions(), adaptive);
    stats.timings.warp_ns = elapsed_ns(warp_started);
    Ok(WarpedTerrainImage {
        pixels: ImagePixels::with_terrain_owner(pixels, owner, plan.quality()),
        stats,
    })
}

struct PixelOwner {
    _base: TerrainMemoryReservation,
    _extra: Option<TerrainMemoryReservation>,
}
fn allocate_pixels(
    count: usize,
    control: &TerrainReadControl,
) -> Result<(Vec<u8>, Arc<PixelOwner>)> {
    let bytes = count
        .checked_mul(4)
        .ok_or_else(|| unsupported("image allocation overflows"))?;
    // Includes ImagePixels' vector/storage Arc boxes and this owner.
    let base = control.reserve_bytes(bytes as u64 + 512)?;
    let mut pixels = Vec::new();
    pixels.try_reserve_exact(bytes).map_err(allocation)?;
    let extra = if pixels.capacity() > bytes {
        Some(control.reserve_bytes((pixels.capacity() - bytes) as u64)?)
    } else {
        None
    };
    pixels.resize(bytes, 0);
    Ok((
        pixels,
        Arc::new(PixelOwner {
            _base: base,
            _extra: extra,
        }),
    ))
}

struct CachedWindow {
    window: GridWindow,
    tile: Arc<BudgetedTerrainTile>,
    used: u64,
}
#[derive(Default)]
struct WindowStats {
    timings: WarpTimings,
    executed: u64,
    hits: u64,
    executor_hits: u64,
    backends: [u64; 4],
    omitted: u64,
}
struct WindowReader<'a> {
    plan: &'a CompiledTerrainPlan,
    provider: &'a mut dyn ElevationProvider,
    masks: &'a mut dyn VectorMaskProvider,
    executor: &'a mut TerrainExecutor,
    control: &'a TerrainReadControl,
    cache: [Option<CachedWindow>; CACHE_WINDOWS],
    clock: u64,
    stats: WindowStats,
    reasons: Vec<String>,
    metadata: Arc<TerrainMemoryReservation>,
    limits: WarpLimits,
}
impl<'a> WindowReader<'a> {
    fn new(
        plan: &'a CompiledTerrainPlan,
        provider: &'a mut dyn ElevationProvider,
        masks: &'a mut dyn VectorMaskProvider,
        executor: &'a mut TerrainExecutor,
        control: &'a TerrainReadControl,
        metadata: Arc<TerrainMemoryReservation>,
        limits: WarpLimits,
    ) -> Result<Self> {
        let mut reasons = Vec::new();
        reasons
            .try_reserve_exact(MAX_FALLBACKS)
            .map_err(allocation)?;
        Ok(Self {
            plan,
            provider,
            masks,
            executor,
            control,
            cache: std::array::from_fn(|_| None),
            clock: 0,
            stats: WindowStats::default(),
            reasons,
            metadata,
            limits,
        })
    }
    fn read(&mut self, x: i64, y: i64) -> Result<Option<[f32; 4]>> {
        self.control.check_cancelled()?;
        if x < 0
            || y < 0
            || x as u64 >= self.plan.grid().width
            || y as u64 >= self.plan.grid().height
        {
            return Ok(None);
        }
        self.clock += 1; // Bounded by the admitted donor/candidate limit.
        let corner = [
            x / i64::from(WINDOW_SIDE) * i64::from(WINDOW_SIDE),
            y / i64::from(WINDOW_SIDE) * i64::from(WINDOW_SIDE),
        ];
        if let Some(entry) = self
            .cache
            .iter_mut()
            .flatten()
            .find(|e| e.window.x == corner[0] && e.window.y == corner[1])
        {
            entry.used = self.clock;
            self.stats.hits += 1;
            return donor(entry, x, y);
        }
        let slot = self
            .cache
            .iter()
            .position(Option::is_none)
            .unwrap_or_else(|| {
                self.cache
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, e)| e.as_ref().map(|e| e.used))
                    .map(|(i, _)| i)
                    .unwrap_or(0)
            });
        // Evict before admission, so retaining the old entry cannot change fit.
        self.cache[slot] = None;
        let window = GridWindow {
            x: corner[0],
            y: corner[1],
            width: (self.plan.grid().width - corner[0] as u64).min(u64::from(WINDOW_SIDE)) as u32,
            height: (self.plan.grid().height - corner[1] as u64).min(u64::from(WINDOW_SIDE)) as u32,
        };
        let result = self.execute(window);
        let result = match result {
            Err(TerrainReadError::BudgetExceeded { .. }) => {
                self.cache.fill_with(|| None);
                self.executor.clear_cache();
                self.execute(window)?
            }
            other => other?,
        };
        if !matches!(&result.tile.values, TerrainValues::Color(_)) {
            return Err(invalid("terrain display pipeline output must be Color"));
        }
        self.capture_stats(&result.stats)?;
        let entry = CachedWindow {
            window,
            tile: result.tile,
            used: self.clock,
        };
        let value = donor(&entry, x, y)?;
        self.cache[slot] = Some(entry);
        Ok(value)
    }
    fn execute(&mut self, window: GridWindow) -> Result<carto_terrain::executor::TerrainExecution> {
        if self.stats.executed >= self.limits.max_executed_windows {
            return Err(unsupported(
                "terrain display exceeds its window-execution limit",
            ));
        }
        self.stats.executed += 1;
        self.executor.execute_window_with_masks(
            self.plan,
            self.provider,
            self.masks,
            window,
            self.control,
        )
    }
    fn capture_stats(&mut self, stats: &ExecutionStats) -> Result<()> {
        self.stats.timings.capture(stats);
        self.stats.executor_hits += stats.cache_hits;
        for node in &stats.nodes {
            let i = match node.backend {
                ActualBackend::Cpu => 0,
                ActualBackend::Metal => 1,
                ActualBackend::Bypass => 2,
                ActualBackend::Cache => 3,
            };
            self.stats.backends[i] += 1;
            if let Some(reason) = &node.fallback {
                let mut end = reason.len().min(MAX_REASON_BYTES);
                while !reason.is_char_boundary(end) {
                    end -= 1;
                }
                let reason = &reason[..end];
                if self.reasons.iter().any(|r| r == reason) {
                    continue;
                }
                if self.reasons.len() == MAX_FALLBACKS {
                    self.stats.omitted += 1;
                    continue;
                }
                let mut text = String::new();
                text.try_reserve_exact(reason.len()).map_err(allocation)?;
                let capacity = self.reasons.iter().map(String::capacity).sum::<usize>()
                    + text.capacity()
                    + self.reasons.capacity() * size_of::<String>();
                // Leave at least 24 KiB of the fixed metadata lease for the
                // adaptive stack, window entries and bounded native/Arc glue.
                if capacity > 40 * 1024 {
                    return Err(TerrainReadError::BudgetExceeded {
                        requested: capacity as u64,
                        available: 40 * 1024,
                    });
                }
                text.push_str(reason);
                self.reasons.push(text);
            }
        }
        Ok(())
    }
    fn finish(self, count: u64, contributions: u64, adaptive: AdaptiveStats) -> WarpStats {
        WarpStats {
            limits: self.limits,
            timings: self.stats.timings,
            output_pixels: count,
            transform_samples: adaptive.samples,
            candidate_contributions: contributions,
            executed_windows: self.stats.executed,
            window_cache_hits: self.stats.hits,
            executor_cache_hits: self.stats.executor_hits,
            adaptive_leaves: adaptive.leaves,
            max_depth: adaptive.depth,
            sampled_outside_leaves: adaptive.outside,
            unresolved_domain_pixels: adaptive.unresolved_pixels,
            max_discarded_pixel_fraction: adaptive.max_discarded,
            cpu_nodes: self.stats.backends[0],
            metal_nodes: self.stats.backends[1],
            bypass_nodes: self.stats.backends[2],
            cached_nodes: self.stats.backends[3],
            fallback_reasons: WarpFallbackReasons(Arc::new(FallbackStorage {
                reasons: self.reasons,
                _lease: self.metadata,
            })),
            omitted_fallback_reasons: self.stats.omitted,
        }
    }
}
fn donor(entry: &CachedWindow, x: i64, y: i64) -> Result<Option<[f32; 4]>> {
    let i =
        (y - entry.window.y) as usize * entry.window.width as usize + (x - entry.window.x) as usize;
    if !entry.tile.valid[i] {
        return Ok(None);
    }
    match &entry.tile.values {
        TerrainValues::Color(values) => Ok(Some(values[i])),
        _ => Err(invalid("cached terrain display output is not Color")),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Filter {
    Area,
    Bilinear,
}
#[derive(Clone, Copy)]
struct Patch {
    corner: Point,
    size: f64,
    depth: u8,
    filter: Option<Filter>,
}
#[derive(Default)]
struct AdaptiveStats {
    samples: u64,
    leaves: u64,
    depth: u8,
    outside: u64,
    unresolved_pixels: u64,
    max_discarded: f64,
}
#[derive(Clone, Copy, Default)]
struct Sum {
    value: f64,
    correction: f64,
}
impl Sum {
    fn add(&mut self, value: f64) {
        let next = self.value + value;
        self.correction += if self.value.abs() >= value.abs() {
            (self.value - next) + value
        } else {
            (value - next) + self.value
        };
        self.value = next;
    }
    fn total(self) -> f64 {
        self.value + self.correction
    }
}
// Probe order: TL,TR,BR,BL,top,right,bottom,left,centre.
const PROBES: [Point; 9] = [
    [0., 0.],
    [1., 0.],
    [1., 1.],
    [0., 1.],
    [0.5, 0.],
    [1., 0.5],
    [0.5, 1.],
    [0., 0.5],
    [0.5, 0.5],
];
fn pixel(
    corner: Point,
    map: &mut impl FnMut(Point) -> Result<Option<Point>>,
    sample: &mut impl FnMut([Point; 4], Point, Filter) -> Result<[f64; 4]>,
    stats: &mut AdaptiveStats,
    control: &TerrainReadControl,
    limits: WarpLimits,
) -> Result<[f64; 4]> {
    let initial = Patch {
        corner,
        size: 1.,
        depth: 0,
        filter: None,
    };
    let mut stack = [initial; 3 * DOMAIN_DEPTH as usize + 1];
    let mut length = 1;
    let mut patches = 0u64;
    let mut discarded = 0u64;
    let mut sums = [Sum::default(); 4];
    let mut orientation_seen = None;
    while length > 0 {
        control.check_cancelled()?;
        length -= 1;
        let mut patch = stack[length];
        patches += 1;
        if patches > limits.max_patches_per_pixel
            || stats.samples > limits.max_transform_samples - 9
        {
            return Err(unsupported(
                "terrain display exceeds its adaptive transform-work limit",
            ));
        }
        let mut points = [None; 9];
        for (i, offset) in PROBES.iter().enumerate() {
            control.check_cancelled()?;
            stats.samples += 1;
            points[i] = map([
                patch.corner[0] + offset[0] * patch.size,
                patch.corner[1] + offset[1] * patch.size,
            ])?;
            if points[i].is_some_and(|p| !p.iter().all(|v| v.is_finite())) {
                return Err(TerrainReadError::InvalidTransform(
                    "nonfinite finite-domain terrain sample".into(),
                ));
            }
        }
        stats.depth = stats.depth.max(patch.depth);
        let present = points.iter().filter(|v| v.is_some()).count();
        let units = 1u64 << (2 * (DOMAIN_DEPTH - patch.depth));
        if present == 0 {
            stats.outside += 1;
            stats.leaves += 1;
            continue;
        }
        if present == 9 {
            let p = points.map(|v| v.unwrap_or([0.; 2]));
            let finite = finite_patch(&p)?;
            let local_filter = full_pixel_filter(&p, patch.size)?;
            patch.filter = Some(
                if patch.filter == Some(Filter::Area) || local_filter == Filter::Area {
                    Filter::Area
                } else {
                    Filter::Bilinear
                },
            );
            if finite {
                let direction = orientation([p[0], p[1], p[2], p[3]]);
                if orientation_seen.is_some() && orientation_seen != direction {
                    return Err(unsupported(
                        "terrain display finite leaves reverse orientation across a fold",
                    ));
                }
                orientation_seen = direction;
                let color = sample(
                    [p[0], p[1], p[2], p[3]],
                    p[8],
                    patch.filter.unwrap_or(Filter::Area),
                )?;
                let weight = units as f64 / PIXEL_AREA_UNITS as f64;
                for (sum, component) in sums.iter_mut().zip(color) {
                    sum.add(component * weight);
                }
                stats.leaves += 1;
                continue;
            }
            if patch.depth >= FINITE_DEPTH {
                return Err(unsupported(
                    "terrain display curvature or fold remains unresolved at depth 6",
                ));
            }
        } else if patch.depth == DOMAIN_DEPTH {
            discarded += units;
            if discarded > MAX_UNRESOLVED_UNITS {
                return Err(unsupported(
                    "unresolved terrain projection boundary exceeds 1/1024 output-pixel area",
                ));
            }
            stats.leaves += 1;
            continue;
        }
        let size = patch.size * 0.5;
        // Reverse push produces stable TL,TR,BL,BR traversal. At most 3D+1 live
        // patches: no heap queue proportional to the total subdivision count.
        for offset in [[1., 1.], [0., 1.], [1., 0.], [0., 0.]] {
            stack[length] = Patch {
                corner: [
                    patch.corner[0] + offset[0] * size,
                    patch.corner[1] + offset[1] * size,
                ],
                size,
                depth: patch.depth + 1,
                filter: patch.filter,
            };
            length += 1;
        }
    }
    control.check_cancelled()?;
    if discarded > 0 {
        stats.unresolved_pixels += 1;
        stats.max_discarded = stats
            .max_discarded
            .max(discarded as f64 / PIXEL_AREA_UNITS as f64);
    }
    let mut color = sums.map(Sum::total);
    let epsilon = 64. * f64::EPSILON;
    if !color.iter().all(|v| v.is_finite() && *v >= -epsilon)
        || color[3] > 1. + epsilon
        || color[..3].iter().any(|v| *v > color[3] + epsilon)
    {
        return Err(unsupported(
            "terrain display color coverage is not canonical",
        ));
    }
    color[3] = color[3].clamp(0., 1.);
    let alpha = color[3];
    for component in &mut color[..3] {
        *component = component.clamp(0., alpha);
    }
    Ok(color)
}
fn cross(a: Point, b: Point) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}
fn sub(a: Point, b: Point) -> Point {
    [a[0] - b[0], a[1] - b[1]]
}
fn orientation(q: [Point; 4]) -> Option<bool> {
    let mut orientation = None;
    for i in 0..4 {
        let cross = cross(
            sub(q[(i + 1) % 4], q[i]),
            sub(q[(i + 2) % 4], q[(i + 1) % 4]),
        );
        if !cross.is_finite() || cross == 0. {
            return None;
        }
        let sign = cross > 0.;
        if orientation.is_some_and(|prior| prior != sign) {
            return None;
        }
        orientation = Some(sign);
    }
    orientation
}
fn finite_patch(p: &[Point; 9]) -> Result<bool> {
    let Some(sign) = orientation([p[0], p[1], p[2], p[3]]) else {
        return Ok(false);
    };
    for indices in [[0, 4, 8, 7], [4, 1, 5, 8], [8, 5, 2, 6], [7, 8, 6, 3]] {
        if orientation(indices.map(|i| p[i])) != Some(sign) {
            return Ok(false);
        }
    }
    let expected = [
        mid(p[0], p[1]),
        mid(p[1], p[2]),
        mid(p[3], p[2]),
        mid(p[0], p[3]),
        mid(mid(p[0], p[1]), mid(p[3], p[2])),
    ];
    for (actual, expected) in p[4..].iter().zip(expected) {
        for (actual, expected) in actual.iter().zip(expected) {
            let error = (actual - expected).abs();
            if !error.is_finite() {
                return Err(unsupported("terrain display residual overflows"));
            }
            if error > CURVATURE_PIXELS {
                return Ok(false);
            }
        }
    }
    Ok(true)
}
fn mid(a: Point, b: Point) -> Point {
    [a[0] + (b[0] - a[0]) * 0.5, a[1] + (b[1] - a[1]) * 0.5]
}
fn full_pixel_filter(p: &[Point; 9], patch_size: f64) -> Result<Filter> {
    // Largest singular value of a conservative pair of full-pixel side vectors.
    // Unlike leaf size this remains a reduction filter after subdivision. Use
    // every opposing edge/midline pair to capture anisotropic minification.
    let mut reduction = false;
    for (horizontal, vertical) in [
        (sub(p[1], p[0]), sub(p[3], p[0])),
        (sub(p[2], p[3]), sub(p[2], p[1])),
        (sub(p[5], p[7]), sub(p[6], p[4])),
    ] {
        let h = horizontal.map(|v| v / patch_size);
        let v = vertical.map(|v| v / patch_size);
        let a = h[0] * h[0] + h[1] * h[1];
        let d = v[0] * v[0] + v[1] * v[1];
        let b = h[0] * v[0] + h[1] * v[1];
        let lambda = (a + d + (a - d).hypot(2. * b)) * 0.5;
        if !lambda.is_finite() {
            return Err(unsupported("terrain display Jacobian is not representable"));
        }
        reduction |= lambda > 1.;
    }
    Ok(if reduction {
        Filter::Area
    } else {
        Filter::Bilinear
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::{Crs, terrain::*};
    use carto_terrain::{executor::Backend, masks::NoVectorMasks};

    fn control() -> TerrainReadControl {
        TerrainReadControl::new(32 << 20).unwrap()
    }
    fn constant() -> [f64; 4] {
        [0.25, 0.125, 0., 0.5]
    }
    fn close(a: [f64; 4], b: [f64; 4]) {
        for (a, b) in a.into_iter().zip(b) {
            assert!((a - b).abs() < 1e-12, "{a} != {b}");
        }
    }
    #[test]
    fn affine_filter_uses_full_pixel_scale_and_adaptive_weights_preserve_color() {
        let control = control();
        for (scale, expected) in [
            (0.5, Filter::Bilinear),
            (1., Filter::Bilinear),
            (2., Filter::Area),
        ] {
            let mut stats = AdaptiveStats::default();
            let color = pixel(
                [0., 0.],
                &mut |p| Ok(Some(p.map(|v| v * scale))),
                &mut |_, _, filter| {
                    assert_eq!(filter, expected);
                    Ok(constant())
                },
                &mut stats,
                &control,
                WarpLimits::default(),
            )
            .unwrap();
            assert_eq!(color, constant());
            assert_eq!(stats.samples, 9);
            assert_eq!(stats.leaves, 1);
        }
        let mut stats = AdaptiveStats::default();
        let color = pixel(
            [0., 0.],
            &mut |p| Ok(Some([4. * p[0], 4. * p[1] + 3. * p[0] * p[0]])),
            &mut |_, _, filter| {
                assert_eq!(
                    filter,
                    Filter::Area,
                    "subdivision must not change reduction into magnification"
                );
                Ok(constant())
            },
            &mut stats,
            &control,
            WarpLimits::default(),
        )
        .unwrap();
        close(color, constant());
        assert!(stats.leaves > 1 && stats.depth > 0);
    }

    #[test]
    fn diagonal_domain_boundary_keeps_complete_pixel_denominator() {
        let mut stats = AdaptiveStats::default();
        let color = pixel(
            [0., 0.],
            &mut |p| Ok((p[0] + p[1] < 1.).then_some(p)),
            &mut |_, _, _| Ok([1.; 4]),
            &mut stats,
            &control(),
            WarpLimits::default(),
        )
        .unwrap();
        let deficit = 0.5 - color[3];
        assert!((0.0..=1. / 1024.).contains(&deficit));
        assert!(stats.max_discarded > 0. && stats.max_discarded <= 1. / 1024.);
        assert!(deficit <= stats.max_discarded);
        assert_eq!(stats.depth, DOMAIN_DEPTH);
        assert_eq!(stats.unresolved_pixels, 1);
        assert_eq!(color, [color[3]; 4]);
    }

    #[test]
    fn sampled_outside_is_transparent_but_complex_unresolved_boundaries_fail() {
        let mut stats = AdaptiveStats::default();
        assert_eq!(
            pixel(
                [0., 0.],
                &mut |_| Ok(None),
                &mut |_, _, _| panic!("outside read"),
                &mut stats,
                &control(),
                WarpLimits::default()
            )
            .unwrap(),
            [0.; 4]
        );
        assert_eq!(stats.outside, 1);
        // An adversarial domain alternates at every sampled dyadic scale, so
        // each patch genuinely remains mixed. A fixed set of stripes would be
        // an invalid oracle here: all-nine-invalid/valid patches may skip hidden
        // interfaces under the explicitly declared sampled-domain approximation.
        // Raising work admission must not waive the unresolved-area ceiling.
        let limits = WarpLimits {
            max_patches_per_pixel: 200_000,
            ..WarpLimits::default()
        };
        let error = pixel(
            [0., 0.],
            &mut |p| {
                let depth = u32::from(DOMAIN_DEPTH) + 1;
                let numerator = (p[0] * f64::from(1u32 << depth)).round() as u32;
                let dyadic_depth = depth - numerator.trailing_zeros().min(depth);
                Ok(dyadic_depth.is_multiple_of(2).then_some(p))
            },
            &mut |_, _, _| Ok([1.; 4]),
            &mut AdaptiveStats::default(),
            &control(),
            limits,
        )
        .unwrap_err();
        assert!(error.to_string().contains("1/1024"), "{error}");
    }

    #[test]
    fn finite_folds_curvature_and_nonfinite_values_never_become_transparency() {
        let control = control();
        for mode in 0..3 {
            let error = pixel(
                [0., 0.],
                &mut |p| {
                    Ok(Some(match mode {
                        0 => [p[0], (p[1] - 0.5).powi(2)],
                        1 => [p[0], p[1] + 1e8 * p[0] * p[0]],
                        _ => [f64::NAN, p[1]],
                    }))
                },
                &mut |_, _, _| Ok([1.; 4]),
                &mut AdaptiveStats::default(),
                &control,
                WarpLimits::default(),
            )
            .unwrap_err();
            assert!(matches!(
                error,
                TerrainReadError::UnsupportedFootprint(_) | TerrainReadError::InvalidTransform(_)
            ));
        }
    }

    #[test]
    fn work_admission_and_cancellation_stop_before_unbounded_callbacks() {
        let limits = WarpLimits {
            max_transform_samples: 9,
            ..WarpLimits::default()
        };
        let mut calls = 0;
        let error = pixel(
            [0., 0.],
            &mut |p| {
                calls += 1;
                Ok((p[0] < 0.6).then_some(p))
            },
            &mut |_, _, _| panic!("mixed root cannot sample"),
            &mut AdaptiveStats::default(),
            &control(),
            limits,
        )
        .unwrap_err();
        assert_eq!(calls, 9);
        assert!(matches!(error, TerrainReadError::UnsupportedFootprint(_)));
        let c = control();
        let token = c.cancellation_token().clone();
        let mut calls = 0;
        let error = pixel(
            [0., 0.],
            &mut |p| {
                calls += 1;
                token.store(true, std::sync::atomic::Ordering::Release);
                Ok(Some(p))
            },
            &mut |_, _, _| panic!("cancelled read"),
            &mut AdaptiveStats::default(),
            &c,
            WarpLimits::default(),
        )
        .unwrap_err();
        assert_eq!(calls, 1);
        assert!(matches!(error, TerrainReadError::Cancelled));
    }

    #[test]
    fn output_bytes_and_status_clones_keep_their_allocation_leases() {
        let c = control();
        let (bytes, owner) = allocate_pixels(10, &c).unwrap();
        let pixels = ImagePixels::with_owner(bytes, owner);
        let clone = pixels.clone();
        assert!(c.used_bytes() >= 552);
        drop(pixels);
        assert!(c.used_bytes() >= 552);
        drop(clone);
        assert_eq!(c.used_bytes(), 0);
        let lease = Arc::new(c.reserve_bytes(METADATA_BYTES).unwrap());
        let reasons = WarpFallbackReasons(Arc::new(FallbackStorage {
            reasons: vec!["CPU fixture".into()],
            _lease: lease,
        }));
        let clone = reasons.clone();
        drop(reasons);
        assert_eq!(c.used_bytes(), METADATA_BYTES);
        assert_eq!(
            serde_json::to_value(&clone).unwrap(),
            serde_json::json!(["CPU fixture"])
        );
        drop(clone);
        assert_eq!(c.used_bytes(), 0);
        let c = TerrainReadControl::new(551).unwrap();
        assert!(matches!(
            allocate_pixels(10, &c),
            Err(TerrainReadError::BudgetExceeded { .. })
        ));
        assert_eq!(c.used_bytes(), 0);
    }

    struct Flat {
        grid: ProcessingGrid,
        reads: usize,
    }
    impl ElevationProvider for Flat {
        fn grid(&self) -> &ProcessingGrid {
            &self.grid
        }
        fn read(&mut self, w: GridWindow, c: &TerrainReadControl) -> Result<BudgetedTerrainTile> {
            self.reads += 1;
            let n = w.checked_cells().unwrap();
            let memory = c.reserve_bytes(n as u64 * 6)?;
            BudgetedTerrainTile::new(
                TerrainTile {
                    window: w,
                    values: TerrainValues::Elevation(vec![10.; n]),
                    valid: vec![true; n],
                    filled: vec![false; n],
                },
                memory,
            )
        }
    }
    fn fixture() -> (Flat, CompiledTerrainPlan) {
        fixture_size(257, 129)
    }
    fn fixture_size(width: u64, height: u64) -> (Flat, CompiledTerrainPlan) {
        let provider = Flat {
            grid: ProcessingGrid {
                crs: Crs::Epsg { code: 2056 },
                origin: [2600000., 1200000.],
                resolution_m: 1.,
                width,
                height,
            },
            reads: 0,
        };
        let node = TerrainNode {
            id: TerrainNodeId::new(),
            enabled: true,
            bypass: None,
            operation: TerrainOperation::Classic {
                elevation: TerrainInput::OriginalElevation,
                algorithm: ClassicAlgorithm::HornLambertV1,
                azimuth_deg: 315.,
                altitude_deg: 45.,
                z_factor: 1.,
            },
        };
        let color = TerrainNode {
            id: TerrainNodeId::new(),
            enabled: true,
            bypass: None,
            operation: TerrainOperation::ShadeToColorV1 {
                shade: TerrainInput::Node { id: node.id },
            },
        };
        let pipeline = TerrainPipeline {
            version: PIPELINE_VERSION,
            output: TerrainInput::Node { id: color.id },
            nodes: vec![node, color],
        };
        let plan = CompiledTerrainPlan::procedural(
            &pipeline,
            &provider.grid,
            TerrainQuality::Final,
            "warp-fixture",
        )
        .unwrap();
        (provider, plan)
    }

    #[test]
    fn native_identity_display_uses_global_windows_and_retains_only_published_storage() {
        let c = control();
        let (mut provider, plan) = fixture();
        let transform =
            TerrainDisplayTransform::prepare(plan.grid(), &plan.grid().crs, &c).unwrap();
        let baseline = c.used_bytes();
        let output = TerrainOutputGrid {
            width: 257,
            height: 129,
            origin: plan.grid().origin,
            step: [1.; 2],
            offset: [0, 0],
            dest: [0., 0., 257., 129.],
        };
        let mut executor = TerrainExecutor::new(Backend::Cpu, 0);
        let image = render(
            &plan,
            &mut provider,
            &mut NoVectorMasks,
            &mut executor,
            &transform,
            output,
            &c,
        )
        .unwrap();
        assert_eq!(image.stats.executed_windows, 6);
        assert_eq!(image.stats.metal_nodes, 0);
        assert!(image.stats.cpu_nodes > 0);
        assert_eq!(image.stats.max_depth, 0);
        assert_eq!(
            &image.pixels[..4],
            &[0, 0, 0, 0],
            "strict Horn edge has missing support"
        );
        let middle = (64 * 257 + 128) * 4;
        assert_eq!(image.pixels[middle + 3], 255);
        let cloned = image.pixels.clone();
        drop(image);
        assert!(c.used_bytes() > baseline);
        drop(cloned);
        executor.clear_cache();
        assert_eq!(c.used_bytes(), baseline);
    }

    #[test]
    fn color_windows_evict_on_capacity_and_budget_without_changing_results() {
        for bytes in [2 << 20, 16 << 20] {
            let c = TerrainReadControl::new(bytes).unwrap();
            let (mut provider, plan) = fixture_size(128 * 10, 128);
            let metadata = Arc::new(c.reserve_bytes(METADATA_BYTES).unwrap());
            let mut executor = TerrainExecutor::new(Backend::Cpu, 0);
            let mut masks = NoVectorMasks;
            let mut reader = WindowReader::new(
                &plan,
                &mut provider,
                &mut masks,
                &mut executor,
                &c,
                metadata,
                WarpLimits::default(),
            )
            .unwrap();
            let expected = reader.read(16, 16).unwrap();
            assert!(expected.is_some());
            assert_eq!(reader.read(-1, 16).unwrap(), None);
            for column in (1..10).chain([0, 9, 3, 1]) {
                assert_eq!(reader.read(column * 128 + 16, 16).unwrap(), expected);
            }
            assert!(
                reader.stats.executed > 10,
                "capacity or budget must evict an old window"
            );
            assert!(c.peak_bytes() <= bytes);
            drop(reader);
            executor.clear_cache();
            assert_eq!(c.used_bytes(), 0);
        }
    }

    #[test]
    fn equal_earth_rim_is_a_bounded_sampled_boundary_not_a_blank_world_failure() {
        let c = control();
        let grid = ProcessingGrid {
            crs: Crs::Epsg { code: 3857 },
            origin: [-21000000., 21000000.],
            resolution_m: 1000.,
            width: 42000,
            height: 42000,
        };
        let transform =
            TerrainDisplayTransform::prepare(&grid, &Crs::Epsg { code: 8857 }, &c).unwrap();
        let y = 4_000_000.;
        let mut inside = 0.;
        let mut outside = 40_000_000.;
        assert!(transform.map_to_pixel([inside, y]).unwrap().is_some());
        assert!(
            transform.map_to_pixel([outside, y]).unwrap().is_none(),
            "fixture must cross actual PROJ domain rim"
        );
        for _ in 0..40 {
            let mid = (inside + outside) * 0.5;
            if transform.map_to_pixel([mid, y]).unwrap().is_some() {
                inside = mid;
            } else {
                outside = mid;
            }
        }
        let rim = (inside + outside) * 0.5;
        let mut stats = AdaptiveStats::default();
        let color = pixel(
            [0., 0.],
            &mut |p| {
                transform.map_to_pixel([rim + (p[0] - 0.5) * 10_000., y + (p[1] - 0.5) * 10_000.])
            },
            &mut |_, _, _| Ok([1.; 4]),
            &mut stats,
            &c,
            WarpLimits::default(),
        )
        .unwrap();
        assert!((0.1..0.9).contains(&color[3]), "rim alpha {}", color[3]);
        assert!(stats.max_discarded <= 1. / 1024.);
        assert!(stats.depth <= DOMAIN_DEPTH);
    }
}

#[cfg(test)]
mod timing_tests {
    use super::*;
    use carto_terrain::executor::NodeTiming;
    #[test]
    fn aggregate_timings_preserve_nested_stages_and_signal_overflow() {
        let stats = ExecutionStats {
            source_ns: 2,
            crop_ns: 3,
            nodes: vec![NodeTiming {
                node: "test".into(),
                backend: ActualBackend::Metal,
                fallback: None,
                wall_ns: 101,
                cpu_ns: 5,
                upload_ns: 7,
                gpu_ns: 11,
                readback_ns: 13,
                output_bytes: 64,
            }],
            ..ExecutionStats::default()
        };
        let mut timings = WarpTimings::default();
        timings.capture(&stats);
        timings.capture(&stats);
        assert_eq!(
            (timings.source_ns, timings.crop_ns, timings.node_wall_ns),
            (4, 6, 202)
        );
        assert_eq!(
            (
                timings.cpu_ns,
                timings.upload_ns,
                timings.gpu_ns,
                timings.readback_ns
            ),
            (10, 14, 22, 26)
        );
        assert_eq!(
            timings.warp_ns, 0,
            "inclusive warp span is sampled independently"
        );
        assert!(!timings.saturated);
        timings.source_ns = u64::MAX;
        timings.capture(&stats);
        assert_eq!(timings.source_ns, u64::MAX);
        assert!(timings.saturated);
    }
}
