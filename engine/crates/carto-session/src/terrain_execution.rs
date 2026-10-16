//! Read-only executor adapter. Preparation and execution run off the session lock;
//! no document, layer or history mutation is performed by this module.
use carto_core::terrain::*;
use carto_data::terrain::{NativeElevationProvider, PreparedElevationSources};
pub use carto_terrain::executor::benchmark::{BenchmarkReport, run as benchmark};
pub use carto_terrain::executor::{Backend, CompiledKernelInfo, compiled_kernel_info};
pub use carto_terrain::executor::{
    CompiledTerrainPlan, ExecutionStats, TerrainExecution, TerrainExecutor,
    compiled_kernel_identity,
};
pub use carto_terrain::{TerrainMemoryBudget, physical_memory_bytes};
use carto_terrain::{TerrainReadControl, TerrainReadError};

pub fn compile_prepared(
    prepared: &PreparedElevationSources,
    pipeline: TerrainPipeline,
    map_scale: f64,
    quality: TerrainQuality,
) -> Result<CompiledTerrainPlan, TerrainReadError> {
    let sources: Vec<_> = prepared
        .sources()
        .iter()
        .map(|s| s.source.clone())
        .collect();
    let mut managed_files = Vec::new();
    let mut retain = |file: &ManagedTerrainFile| {
        if !managed_files.contains(file) {
            managed_files.push(file.clone());
        }
    };
    for source in &sources {
        if let TerrainLocation::Managed { file } = &source.location {
            retain(file);
        }
        if let Some(preparation) = &source.preparation {
            retain(&preparation.dependency_manifest);
            for resource in &preparation.horizontal_operation.grids {
                if let Some(file) = &resource.managed_file {
                    retain(file);
                }
            }
        }
    }
    let document = TerrainDocument {
        version: TERRAIN_VERSION,
        sources,
        processing: Some(TerrainProcessing {
            grid: prepared.grid().clone(),
            selection: ProcessingSelection::Explicit,
        }),
        preprocessing: Some(prepared.preprocessing().clone()),
        map_scale_denominator: Some(map_scale),
        pipeline,
        managed_files,
        legacy_notes: vec![],
        legacy: None,
    };
    CompiledTerrainPlan::compile(&document, quality, |crs| {
        // These facts originate in successful native preparation, not EPSG guessing.
        if crs == &prepared.grid().crs {
            Ok(TerrainCrsFacts {
                projected: true,
                metres_per_unit: Some(1.0),
            })
        } else if prepared
            .sources()
            .iter()
            .any(|s| s.source.horizontal_crs.as_ref() == Some(crs))
        {
            Ok(TerrainCrsFacts {
                projected: false,
                metres_per_unit: None,
            })
        } else {
            Err("CRS was not inspected by this prepared snapshot".into())
        }
    })
}
/// Streams bounded color tiles to a caller-owned sink; the sink may retain tiles
/// only while their leases fit the same control budget.
pub fn execute_prepared_classic(
    prepared: &PreparedElevationSources,
    tile_size: u32,
    backend: Backend,
    control: &TerrainReadControl,
    sink: impl FnMut(TerrainExecution) -> Result<(), TerrainReadError>,
) -> Result<(), TerrainReadError> {
    execute_prepared_pipeline(
        prepared,
        carto_terrain::executor::benchmark::classic_pipeline(
            carto_terrain::HillshadeParams::default(),
            true,
        ),
        tile_size,
        backend,
        control,
        sink,
    )
}

/// Execute an explicit typed color graph. Legacy defaults are retained by the
/// wrapper above; selecting physical V1 or Mark is always an explicit graph edit.
pub fn execute_prepared_pipeline(
    prepared: &PreparedElevationSources,
    pipeline: TerrainPipeline,
    tile_size: u32,
    backend: Backend,
    control: &TerrainReadControl,
    sink: impl FnMut(TerrainExecution) -> Result<(), TerrainReadError>,
) -> Result<(), TerrainReadError> {
    execute_prepared_pipeline_with_options(
        prepared,
        pipeline,
        tile_size,
        backend,
        TerrainExecutionOptions::default(),
        control,
        sink,
    )
}

/// Cartographic semantics shared by CLI and future canvas/export adapters.
/// DPI and viewport zoom are intentionally absent.
#[derive(Debug, Clone, Copy)]
pub struct TerrainExecutionOptions {
    pub map_scale_denominator: f64,
    pub quality: TerrainQuality,
}
impl Default for TerrainExecutionOptions {
    fn default() -> Self {
        Self {
            map_scale_denominator: 25000.0,
            quality: TerrainQuality::Final,
        }
    }
}
pub fn execute_prepared_pipeline_with_options(
    prepared: &PreparedElevationSources,
    pipeline: TerrainPipeline,
    tile_size: u32,
    backend: Backend,
    options: TerrainExecutionOptions,
    control: &TerrainReadControl,
    sink: impl FnMut(TerrainExecution) -> Result<(), TerrainReadError>,
) -> Result<(), TerrainReadError> {
    execute_prepared_pipeline_with_masks_and_options(
        prepared,
        pipeline,
        &mut carto_terrain::masks::NoVectorMasks,
        tile_size,
        backend,
        options,
        control,
        sink,
    )
}

/// Compatibility wrapper with the original explicit default scale and quality.
/// Document adapters use `execute_prepared_pipeline_with_masks_and_options` to
/// supply their persisted cartographic settings and prepared mask dependencies.
pub fn execute_prepared_pipeline_with_masks(
    prepared: &PreparedElevationSources,
    pipeline: TerrainPipeline,
    masks: &mut dyn carto_terrain::masks::VectorMaskProvider,
    tile_size: u32,
    backend: Backend,
    control: &TerrainReadControl,
    sink: impl FnMut(TerrainExecution) -> Result<(), TerrainReadError>,
) -> Result<(), TerrainReadError> {
    execute_prepared_pipeline_with_masks_and_options(
        prepared,
        pipeline,
        masks,
        tile_size,
        backend,
        TerrainExecutionOptions::default(),
        control,
        sink,
    )
}

/// Read-only mask-aware adapter with persisted scale and selected quality.
/// Callers capture/validate Session mask dependency proofs separately; inputs
/// retain their pinned transform and geometry. The two public compatibility
/// wrappers delegate here so masks cannot silently drop scale or quality.
#[allow(clippy::too_many_arguments)]
pub fn execute_prepared_pipeline_with_masks_and_options(
    prepared: &PreparedElevationSources,
    pipeline: TerrainPipeline,
    masks: &mut dyn carto_terrain::masks::VectorMaskProvider,
    tile_size: u32,
    backend: Backend,
    options: TerrainExecutionOptions,
    control: &TerrainReadControl,
    mut sink: impl FnMut(TerrainExecution) -> Result<(), TerrainReadError>,
) -> Result<(), TerrainReadError> {
    if !options.map_scale_denominator.is_finite() || options.map_scale_denominator <= 0.0 {
        return Err(TerrainReadError::InvalidConfiguration(
            "map scale must be positive and finite".into(),
        ));
    }
    if tile_size == 0 || tile_size > 1024 {
        return Err(TerrainReadError::InvalidConfiguration(
            "tile size must be 1..1024".into(),
        ));
    }
    let plan = compile_prepared(
        prepared,
        pipeline,
        options.map_scale_denominator,
        options.quality,
    )?;
    let mut provider = NativeElevationProvider::open(prepared, control)?;
    let mut executor = TerrainExecutor::new(backend, 0);
    for y in (0..prepared.grid().height).step_by(tile_size as usize) {
        for x in (0..prepared.grid().width).step_by(tile_size as usize) {
            control.check_cancelled()?;
            let window = GridWindow {
                x: x as i64,
                y: y as i64,
                width: (prepared.grid().width - x).min(tile_size as u64) as u32,
                height: (prepared.grid().height - y).min(tile_size as u64) as u32,
            };
            let result =
                executor.execute_window_with_masks(&plan, &mut provider, masks, window, control)?;
            control.check_cancelled()?;
            sink(result)?;
        }
    }
    Ok(())
}

/// One streamed run of a typed terrain graph (or the legacy classic graph)
/// over a prepared DEM, without document edits: `carto terrain run` and
/// `terrain.pipeline.run` (#328).
#[derive(Debug, Clone)]
pub struct TerrainRunRequest {
    /// The DEM, with its explicit vertical unit.
    pub source: carto_data::terrain::TerrainSourceRequest,
    /// `None` keeps the legacy classic default graph.
    pub pipeline: Option<TerrainPipeline>,
    /// The stored cartographic scale, independent of cell size, zoom and DPI.
    pub map_scale_denominator: f64,
    pub grid: ProcessingGrid,
    pub tile_size: u32,
    pub backend: Backend,
}

/// Run `request` under `budget` (whose control is `control`) and report
/// tiles, valid cells, a checksum, stage timings and peak memory, as JSON
/// (the fields `carto terrain run` prints). Malformed graphs and scales
/// fail before any source is inspected.
pub fn run_terrain_pipeline(
    request: TerrainRunRequest,
    budget: &TerrainMemoryBudget,
    control: &TerrainReadControl,
) -> Result<serde_json::Value, crate::SessionError> {
    run_terrain_pipeline_with(
        request,
        budget,
        control,
        &carto_data::terrain::TerrainResolver::default(),
    )
}

/// [`run_terrain_pipeline`] resolving remote inputs through `resolver`.
fn run_terrain_pipeline_with(
    request: TerrainRunRequest,
    budget: &TerrainMemoryBudget,
    control: &TerrainReadControl,
    resolver: &carto_data::terrain::TerrainResolver,
) -> Result<serde_json::Value, crate::SessionError> {
    use carto_data::terrain::{TerrainPrepareRequest, prepare_elevation_sources};
    if let Some(pipeline) = &request.pipeline {
        pipeline.validate().map_err(|errors| {
            crate::SessionError::Other(format!("invalid terrain pipeline: {errors:?}"))
        })?;
    }
    if !request.map_scale_denominator.is_finite() || request.map_scale_denominator <= 0.0 {
        return Err(crate::SessionError::Other(
            "map scale must be positive and finite".into(),
        ));
    }
    let prepare = TerrainPrepareRequest {
        sources: vec![request.source],
        grid: request.grid,
        preprocessing: TerrainPreprocessing {
            resampling: TerrainResampling::FootprintCubicV1(FootprintCubicV1 {
                max_axis_samples: 256,
                max_contributors: 65536,
                max_stencil_residual_px: 0.01,
            }),
            void_fill: None,
        },
    };
    let started = std::time::Instant::now();
    let prepared = prepare_elevation_sources(&prepare, resolver, control)?;
    let preparation_ns = started.elapsed().as_nanos();
    let mut checksum = 0.0f64;
    let mut cells = 0u64;
    let mut tiles = 0u64;
    let mut source_ns = 0u64;
    let mut gpu_ns = 0u64;
    let mut fallbacks = Vec::new();
    let sink = |result: TerrainExecution| {
        tiles += 1;
        source_ns += result.stats.source_ns;
        for node in result.stats.nodes {
            gpu_ns += node.gpu_ns;
            if let Some(reason) = node.fallback
                && !fallbacks.contains(&reason)
            {
                fallbacks.push(reason);
            }
        }
        if let TerrainValues::Color(values) = &result.tile.values {
            for (value, valid) in values.iter().zip(&result.tile.valid) {
                if *valid {
                    cells += 1;
                    checksum += value[0] as f64;
                }
            }
        }
        Ok(())
    };
    if let Some(pipeline) = request.pipeline {
        execute_prepared_pipeline_with_options(
            &prepared,
            pipeline,
            request.tile_size,
            request.backend,
            TerrainExecutionOptions {
                map_scale_denominator: request.map_scale_denominator,
                quality: TerrainQuality::Final,
            },
            control,
            sink,
        )?;
    } else {
        execute_prepared_classic(&prepared, request.tile_size, request.backend, control, sink)?;
    }
    Ok(serde_json::json!({
        "map_scale_denominator": request.map_scale_denominator,
        "quality": "final",
        "tiles": tiles,
        "valid_cells": cells,
        "checksum": checksum,
        "preparation_ns": preparation_ns,
        "source_read_warp_ns": source_ns,
        "gpu_ns": gpu_ns,
        "peak_terrain_bytes": control.peak_bytes(),
        "budget_bytes": budget.limit(),
        "fallbacks": fallbacks,
        "kernel_identity": compiled_kernel_identity(),
    }))
}

/// A cancellation of `control` reported as one, whatever error the lower
/// layer turned it into.
fn cancelled_or(control: &TerrainReadControl, e: crate::SessionError) -> crate::SessionError {
    if control.check_cancelled().is_err() {
        crate::SessionError::Cancelled
    } else {
        e
    }
}

/// Agent benchmarks are a bounded interactive diagnostic. The standalone CLI's
/// explicit benchmark retains the larger qualification workloads.
pub const AGENT_BENCHMARK_DEFAULT_SIZE: u64 = 1024;
pub const AGENT_BENCHMARK_MAX_SIZE: u64 = 2048;
pub const AGENT_BENCHMARK_MAX_TILES: u64 = 4096;

pub(crate) fn validate_agent_benchmark(
    width: u64,
    height: u64,
    tile_size: u32,
) -> Result<(), TerrainReadError> {
    if width == 0
        || height == 0
        || width > AGENT_BENCHMARK_MAX_SIZE
        || height > AGENT_BENCHMARK_MAX_SIZE
    {
        return Err(TerrainReadError::InvalidConfiguration(format!(
            "agent benchmark dimensions must be 1..{AGENT_BENCHMARK_MAX_SIZE}"
        )));
    }
    if tile_size == 0 || tile_size > 1024 {
        return Err(TerrainReadError::InvalidConfiguration(
            "benchmark tile size must be 1..1024".into(),
        ));
    }
    if width.div_ceil(tile_size as u64) * height.div_ceil(tile_size as u64)
        > AGENT_BENCHMARK_MAX_TILES
    {
        return Err(TerrainReadError::InvalidConfiguration(format!(
            "agent benchmark must use at most {AGENT_BENCHMARK_MAX_TILES} tiles; increase tile_size"
        )));
    }
    Ok(())
}

impl crate::Session {
    /// [`run_terrain_pipeline`] as one inline terrain job (#328,
    /// `terrain.pipeline.run`, label "Run terrain pipeline", stage `run`,
    /// result the report) under a budget of `budget_bytes`. Cancelling the
    /// job cancels the run; nothing in the document changes either way. A
    /// retried idempotency key returns the existing job. It reads local
    /// inputs only: a URL, including a VRT's remote child, is refused.
    pub fn run_terrain_pipeline_job(
        &self,
        run: TerrainRunRequest,
        budget_bytes: u64,
        request: crate::JobRequest,
    ) -> Result<crate::Started<serde_json::Value>, crate::SessionError> {
        let budget = TerrainMemoryBudget::new(budget_bytes, physical_memory_bytes()?)?;
        let control = budget.control();
        #[cfg(test)]
        let control = self.terrain_job_test_control.clone().unwrap_or(control);
        let cancel = control.clone();
        let mut spec = crate::JobSpec::import("terrain.pipeline.run", request)
            .labelled("Run terrain pipeline")
            .on_cancel(move || cancel.cancel())
            .run_inline();
        spec.kind = crate::JobKind::Terrain;
        let job =
            match self.register_job_with_read_cancellation(spec, control.cancellation_token())? {
                crate::JobTicket::New(job) => job,
                crate::JobTicket::Existing(record) => return Ok(crate::Started::Existing(record)),
            };
        if let Err(e) = job.start_unless_cancelled(&|| control.check_cancelled().is_err()) {
            return Err(cancelled_or(&control, e));
        }
        job.progress("run", 0, None);
        // Local inputs only (#328): a linked VRT's remote child is refused
        // before any network access.
        let resolver = carto_data::terrain::TerrainResolver {
            package_dir: None,
            url_resolver: Some(crate::terrain::local_only_url_resolver()),
        };
        let result = run_terrain_pipeline_with(run, &budget, &control, &resolver)
            .map_err(|e| cancelled_or(&control, e));
        let value = result.as_ref().ok().cloned();
        job.finish(result, Vec::new(), value)
            .map(crate::Started::New)
    }

    /// The procedural classic benchmark ([`benchmark`]) as one inline
    /// terrain job (#328, `terrain.benchmark.run`, label "Terrain
    /// benchmark", stage `run`, result the report). Dimensions and tile count
    /// are bounded by the agent manifest. Cancellation reaches the shared
    /// control between tiles and during source/kernel work; no partial report
    /// is reported as successful.
    pub fn terrain_benchmark_job(
        &self,
        (width, height): (u64, u64),
        tile_size: u32,
        backend: Backend,
        budget_bytes: u64,
        request: crate::JobRequest,
    ) -> Result<crate::Started<BenchmarkReport>, crate::SessionError> {
        validate_agent_benchmark(width, height, tile_size)?;
        let budget = TerrainMemoryBudget::new(budget_bytes, physical_memory_bytes()?)?;
        let control = budget.control();
        #[cfg(test)]
        let control = self.terrain_job_test_control.clone().unwrap_or(control);
        let cancel = control.clone();
        let mut spec = crate::JobSpec::import("terrain.benchmark.run", request)
            .labelled("Terrain benchmark")
            .on_cancel(move || cancel.cancel())
            .run_inline();
        spec.kind = crate::JobKind::Terrain;
        let job =
            match self.register_job_with_read_cancellation(spec, control.cancellation_token())? {
                crate::JobTicket::New(job) => job,
                crate::JobTicket::Existing(record) => return Ok(crate::Started::Existing(record)),
            };
        if let Err(error) = job.start_unless_cancelled(&|| control.check_cancelled().is_err()) {
            return Err(cancelled_or(&control, error));
        }
        job.progress("run", 0, None);
        let result = carto_terrain::executor::benchmark::run_with_control(
            width,
            height,
            tile_size,
            backend,
            &control,
            |completed, total| {
                job.progress("run", completed, Some(total));
            },
        )
        .map_err(crate::SessionError::from)
        .map_err(|error| cancelled_or(&control, error));
        let value = result
            .as_ref()
            .ok()
            .and_then(|report| serde_json::to_value(report).ok());
        job.finish(result, Vec::new(), value)
            .map(crate::Started::New)
    }
}
