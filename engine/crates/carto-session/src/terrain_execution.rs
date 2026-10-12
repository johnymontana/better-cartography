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
        source_managed_files: managed_files.clone(),
        retouch: vec![],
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
/// Document-aware compiler: retains creative resource identities instead of
/// rebuilding an elevation-only document from the native source snapshot.
pub fn compile_prepared_document(
    prepared: &PreparedElevationSources,
    document: &TerrainDocument,
    quality: TerrainQuality,
) -> Result<CompiledTerrainPlan, TerrainReadError> {
    if document
        .processing
        .as_ref()
        .is_none_or(|p| &p.grid != prepared.grid())
        || document.preprocessing.as_ref() != Some(prepared.preprocessing())
        || document.sources.len() != prepared.sources().len()
        || document
            .sources
            .iter()
            .zip(prepared.sources())
            .any(|(a, b)| a != &b.source)
    {
        return Err(TerrainReadError::SourceChanged(
            "document and prepared physical sources disagree".into(),
        ));
    }
    CompiledTerrainPlan::compile(document, quality, |crs| {
        if crs == &prepared.grid().crs {
            Ok(TerrainCrsFacts {
                projected: true,
                metres_per_unit: Some(1.),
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
            Err("CRS was not inspected by the prepared snapshot".into())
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
