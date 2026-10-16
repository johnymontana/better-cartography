//! Streams an analytic source; real read/warp and process RSS are separate #320 measurements.
use super::*;
use crate::{TerrainMemoryBudget, provider::filled_buffer};
use carto_core::Crs;
use serde::Serialize;
pub struct ProceduralElevation {
    grid: ProcessingGrid,
}
impl ProceduralElevation {
    pub fn new(grid: ProcessingGrid) -> Self {
        Self { grid }
    }
}
impl ElevationProvider for ProceduralElevation {
    fn grid(&self) -> &ProcessingGrid {
        &self.grid
    }
    fn read(&mut self, w: GridWindow, c: &TerrainReadControl) -> Result<BudgetedTerrainTile> {
        let n = w
            .checked_cells()
            .ok_or_else(|| invalid("procedural window overflow"))?;
        let memory = c.reserve_bytes(n as u64 * 6)?;
        let mut values = filled_buffer(n, 0.0f32)?;
        let mut valid = filled_buffer(n, false)?;
        for row in 0..w.height {
            c.check_cancelled()?;
            for col in 0..w.width {
                let x = w.x + col as i64;
                let y = w.y + row as i64;
                let i = (row * w.width + col) as usize;
                if x >= 0 && y >= 0 && (x as u64) < self.grid.width && (y as u64) < self.grid.height
                {
                    values[i] = ((x as f64 * 0.007).sin() * 300.0
                        + (y as f64 * 0.011).cos() * 170.0
                        - 120.0) as f32;
                    valid[i] = true;
                }
            }
        }
        BudgetedTerrainTile::new(
            TerrainTile {
                window: w,
                values: TerrainValues::Elevation(values),
                valid,
                filled: filled_buffer(n, false)?,
            },
            memory,
        )
    }
}
pub fn classic_pipeline(p: crate::HillshadeParams, color: bool) -> TerrainPipeline {
    let a = TerrainNodeId::new();
    let b = TerrainNodeId::new();
    let mut nodes = vec![TerrainNode {
        id: a,
        enabled: true,
        bypass: None,
        operation: TerrainOperation::Classic {
            elevation: TerrainInput::OriginalElevation,
            algorithm: ClassicAlgorithm::LegacyHornLambertV0,
            azimuth_deg: p.azimuth_deg,
            altitude_deg: p.altitude_deg,
            z_factor: p.z_factor,
        },
    }];
    if color {
        nodes.push(TerrainNode {
            id: b,
            enabled: true,
            bypass: None,
            operation: TerrainOperation::ShadeToColorV1 {
                shade: TerrainInput::Node { id: a },
            },
        });
    }
    TerrainPipeline {
        version: PIPELINE_VERSION,
        nodes,
        output: TerrainInput::Node {
            id: if color { b } else { a },
        },
    }
}
#[derive(Debug, Serialize)]
pub struct BenchmarkReport {
    pub width: u64,
    pub height: u64,
    pub tile_size: u32,
    pub cells: u64,
    pub tiles: u64,
    pub elapsed_ns: u64,
    pub source_ns: u64,
    pub node_wall_ns: u64,
    pub cpu_ns: u64,
    pub upload_ns: u64,
    pub gpu_ns: u64,
    pub readback_ns: u64,
    pub sink_ns: u64,
    pub peak_terrain_bytes: u64,
    pub budget_bytes: u64,
    pub metal_nodes: u64,
    pub cpu_nodes: u64,
    pub checksum: f64,
    pub kernel_identity: String,
    pub process_memory_note: String,
}
pub fn run(
    width: u64,
    height: u64,
    tile_size: u32,
    backend: Backend,
    budget_bytes: u64,
    physical_ram: u64,
) -> Result<BenchmarkReport> {
    let budget = TerrainMemoryBudget::new(budget_bytes, physical_ram)?;
    run_with_control(
        width,
        height,
        tile_size,
        backend,
        &budget.control(),
        |_, _| {},
    )
}

/// Use the caller's cancellation and accounting for every tile. The progress
/// callback runs after a completed tile and can request cancellation before the
/// next one; a stopped run never returns a partial report as success.
pub fn run_with_control(
    width: u64,
    height: u64,
    tile_size: u32,
    backend: Backend,
    control: &TerrainReadControl,
    mut progress: impl FnMut(u64, u64),
) -> Result<BenchmarkReport> {
    control.check_cancelled()?;
    if tile_size == 0 || tile_size > 1024 {
        return Err(invalid("benchmark tile size must be 1..1024"));
    }
    let grid = ProcessingGrid {
        crs: Crs::Epsg { code: 2056 },
        origin: [2600000.0, 1200000.0],
        resolution_m: 30.0,
        width,
        height,
    };
    let plan = CompiledTerrainPlan::procedural(
        &classic_pipeline(crate::HillshadeParams::default(), true),
        &grid,
        TerrainQuality::Final,
        "analytic-sinusoids-r1",
    )?;
    let mut provider = ProceduralElevation::new(grid);
    let mut executor = TerrainExecutor::new(backend, 0);
    let mut r = BenchmarkReport {
        width,
        height,
        tile_size,
        cells: width
            .checked_mul(height)
            .ok_or_else(|| invalid("benchmark dimensions overflow"))?,
        tiles: 0,
        elapsed_ns: 0,
        source_ns: 0,
        node_wall_ns: 0,
        cpu_ns: 0,
        upload_ns: 0,
        gpu_ns: 0,
        readback_ns: 0,
        sink_ns: 0,
        peak_terrain_bytes: 0,
        budget_bytes: control.max_bytes(),
        metal_nodes: 0,
        cpu_nodes: 0,
        checksum: 0.0,
        kernel_identity: compiled_kernel_identity().into(),
        process_memory_note: concat!(
            "Terrain leases only; baseline app/GDAL/OS RSS measured separately under #320. ",
            "Source stage is procedural generation, not native read/warp."
        )
        .into(),
    };
    let total = width
        .div_ceil(tile_size as u64)
        .checked_mul(height.div_ceil(tile_size as u64))
        .ok_or_else(|| invalid("benchmark tile count overflows"))?;
    let start = Instant::now();
    for y in (0..height).step_by(tile_size as usize) {
        for x in (0..width).step_by(tile_size as usize) {
            control.check_cancelled()?;
            let w = GridWindow {
                x: x as i64,
                y: y as i64,
                width: (width - x).min(tile_size as u64) as u32,
                height: (height - y).min(tile_size as u64) as u32,
            };
            let result = executor.execute_window(&plan, &mut provider, w, control)?;
            r.tiles += 1;
            r.source_ns += result.stats.source_ns;
            for n in &result.stats.nodes {
                r.node_wall_ns += n.wall_ns;
                r.cpu_ns += n.cpu_ns;
                r.upload_ns += n.upload_ns;
                r.gpu_ns += n.gpu_ns;
                r.readback_ns += n.readback_ns;
                match n.backend {
                    ActualBackend::Metal => r.metal_nodes += 1,
                    ActualBackend::Cpu => r.cpu_nodes += 1,
                    _ => {}
                }
            }
            let sink = Instant::now();
            if let TerrainValues::Color(values) = &result.tile.values {
                for (v, valid) in values.iter().zip(&result.tile.valid) {
                    if *valid {
                        r.checksum += v[0] as f64;
                    }
                }
            }
            r.sink_ns += ns(sink);
            progress(r.tiles, total);
            control.check_cancelled()?;
        }
    }
    r.elapsed_ns = ns(start);
    r.peak_terrain_bytes = control.peak_bytes();
    Ok(r)
}
