use super::*;
use crate::executor::{CellInsets, illumination_cpu};
use crate::illumination::{
    HorizonSkyViewKernelV1, HorizonSupportV1, LocalLightKernelV1,
    metal_admission::{self, HeightRange},
};

#[repr(C)]
#[derive(Clone, Copy)]
struct Entry {
    dx: i32,
    dy: i32,
    weights: [i32; 3],
    fraction: [f32; 2],
    inverse_distance: [f32; 2],
}
#[repr(C)]
#[derive(Default)]
struct IlluminationParams {
    iw: u32,
    ih: u32,
    ow: u32,
    oh: u32,
    ox: i32,
    oy: i32,
    first: u32,
    count: u32,
    mode: u32,
    table_count: u32,
    radial_count: u32,
    directions: u32,
    quantum_exponent: i32,
    factor_hi: [f32; 3],
    factor_lo: [f32; 3],
    curvature_scale: f32,
    base_azimuth: f32,
    sin_altitude: f32,
    cos_altitude: f32,
    z_factor: f32,
    turn_radians: f32,
    inverse_horn: [f32; 2],
}
const _: () = assert!(size_of::<Entry>() == 36 && size_of::<IlluminationParams>() == 108);
const COMMAND_CONTRIBUTORS: u64 = 1_048_576;
const COMMAND_CELLS: usize = 65_536;

fn table_buffer(
    count: usize,
    control: &TerrainReadControl,
) -> Result<(Vec<Entry>, crate::TerrainMemoryReservation), ExecutionError> {
    let memory = control.reserve_bytes((count * size_of::<Entry>()) as u64)?;
    let table = crate::provider::buffer::<Entry>(count)?;
    if (table.capacity() * size_of::<Entry>()) as u64 > memory.bytes() {
        return Err(crate::TerrainReadError::BudgetExceeded {
            requested: (table.capacity() * size_of::<Entry>()) as u64,
            available: memory.bytes(),
        }
        .into());
    }
    Ok((table, memory))
}

impl MetalBackend {
    pub(super) fn execute_illumination(
        &mut self,
        op: &TerrainOperation,
        inputs: &[&TerrainTile],
        window: GridWindow,
        grid: &ProcessingGrid,
        control: &TerrainReadControl,
        timing: &mut NodeTiming,
    ) -> Result<BudgetedTerrainTile, ExecutionError> {
        control.check_cancelled()?;
        if matches!(op, TerrainOperation::LocalCurvatureLightV1 { .. }) {
            let p = illumination_cpu::local_parameters(op)?;
            if !p.adjusted() {
                // Inactive local adjustment is precisely the existing physical
                // Classic operation, including its native admission and edges.
                let classic = TerrainOperation::Classic {
                    elevation: TerrainInput::OriginalElevation,
                    algorithm: ClassicAlgorithm::HornLambertV1,
                    azimuth_deg: p.azimuth_deg,
                    altitude_deg: p.altitude_deg,
                    z_factor: p.z_factor,
                };
                return self.execute(&classic, inputs, window, grid, control, timing);
            }
        }
        let [input] = inputs else {
            return Err("illumination requires one elevation input".into());
        };
        let TerrainValues::Elevation(values) = &input.values else {
            return Err("illumination requires physical elevation".into());
        };
        let count = |w: GridWindow| -> Result<usize, ExecutionError> {
            let n = w.checked_cells().ok_or("invalid illumination window")?;
            if n > i32::MAX as usize || w.width > i32::MAX as u32 || w.height > i32::MAX as u32 {
                return Err("illumination local index range exceeded".into());
            }
            Ok(n)
        };
        let (ni, no) = (count(input.window)?, count(window)?);
        if values.len() != ni || input.valid.len() != ni || input.filled.len() != ni {
            return Err("invalid illumination input lengths".into());
        }
        let offset = |a: i64, b: i64| {
            a.checked_sub(b)
                .and_then(|v| i32::try_from(v).ok())
                .ok_or("illumination offset overflow")
        };
        let (ox, oy) = (
            offset(window.x, input.window.x)?,
            offset(window.y, input.window.y)?,
        );
        let mut heights = HeightRange::empty();
        for (i, &value) in values.iter().enumerate() {
            if i.is_multiple_of(65536) {
                control.check_cancelled()?;
            }
            if input.valid[i] {
                heights.add(value)?;
            }
        }
        let heights = heights.finish();
        let mut params = IlluminationParams {
            iw: input.window.width,
            ih: input.window.height,
            ow: window.width,
            oh: window.height,
            ox,
            oy,
            ..Default::default()
        };
        let (table, _table_memory, support, contributors) = match op {
            TerrainOperation::LocalCurvatureLightV1 { .. } => {
                let p = illumination_cpu::local_parameters(op)?;
                let kernel = LocalLightKernelV1::new(p, grid.resolution_m, control)?;
                let admitted = metal_admission::local(&kernel, p, grid.resolution_m, heights)?;
                debug_assert!(
                    admitted.normalized_error_bound < metal_admission::NORMALIZED_ERROR_LIMIT
                );
                params.quantum_exponent = admitted.quantum_exponent;
                params.factor_hi = admitted.factors.map(|v| v[0]);
                params.factor_lo = admitted.factors.map(|v| v[1]);
                params.curvature_scale = p.curvature_scale_per_m as f32;
                params.base_azimuth =
                    crate::shading::wrapped_azimuth(p.azimuth_deg)?.to_radians() as f32;
                let (sin, cos) = p.altitude_deg.to_radians().sin_cos();
                params.sin_altitude = sin as f32;
                params.cos_altitude = cos as f32;
                params.z_factor = p.z_factor as f32;
                params.turn_radians = (p.max_turn_deg.to_radians() * p.strength) as f32;
                params.inverse_horn = metal_admission::split(
                    2.0f64.powi(admitted.quantum_exponent) / (8.0 * grid.resolution_m),
                )?;
                let (mut table, memory) = table_buffer(kernel.coefficients().len(), control)?;
                for (i, (dx, dy, weights)) in kernel.coefficients().enumerate() {
                    if i.is_multiple_of(256) {
                        control.check_cancelled()?;
                    }
                    table.push(Entry {
                        dx,
                        dy,
                        weights: weights.map(|v| v as i32),
                        fraction: [0.; 2],
                        inverse_distance: [0.; 2],
                    });
                }
                (
                    table,
                    memory,
                    CellInsets::radius(kernel.support().radius_cells()),
                    kernel.support().contributors_per_output(),
                )
            }
            TerrainOperation::HorizonSkyViewV1 {
                radius_m,
                preview,
                final_sampling,
                ..
            } => {
                if preview != final_sampling {
                    return Err(
                        "native sky-view requires an explicitly resolved quality schedule".into(),
                    );
                }
                let kernel = HorizonSkyViewKernelV1::new(
                    HorizonSupportV1::resolve(*radius_m, *final_sampling, grid.resolution_m)?,
                    control,
                )?;
                metal_admission::horizon(heights, kernel.samples()[0].distance_m)?;
                params.mode = 1;
                params.radial_count = u32::from(kernel.support().radial_count());
                params.directions = u32::from(kernel.support().sampling().directions);
                let (mut table, memory) = table_buffer(kernel.samples().len(), control)?;
                for (i, s) in kernel.samples().iter().enumerate() {
                    if i.is_multiple_of(256) {
                        control.check_cancelled()?;
                    }
                    table.push(Entry {
                        dx: s.dx,
                        dy: s.dy,
                        weights: [0; 3],
                        fraction: s.fraction,
                        inverse_distance: metal_admission::split(1.0 / s.distance_m)?,
                    });
                }
                let [left, right, top, bottom] = kernel.support().insets();
                (
                    table,
                    memory,
                    CellInsets {
                        left,
                        right,
                        top,
                        bottom,
                    },
                    kernel.support().contributors_per_output(),
                )
            }
            _ => return Err("unsupported illumination operation".into()),
        };
        let needed = support.expand(window, grid)?;
        if needed.x < input.window.x
            || needed.y < input.window.y
            || needed.x + i64::from(needed.width) > input.window.x + i64::from(input.window.width)
            || needed.y + i64::from(needed.height) > input.window.y + i64::from(input.window.height)
        {
            return Err("illumination input is missing declared support".into());
        }
        params.table_count = table.len() as u32;
        let batch = (COMMAND_CONTRIBUTORS / contributors)
            .max(1)
            .min(COMMAND_CELLS as u64) as usize;
        let lengths = [
            ni * 4,
            ni,
            ni,
            no * 4,
            no,
            no,
            table.len() * size_of::<Entry>(),
            4,
        ];
        let options = MTLResourceOptions::StorageModeShared;
        let bounds = lengths.map(|len| {
            self.device
                .heapBufferSizeAndAlignWithLength_options(len, options)
                .size
                .max(len.div_ceil(65536) * 65536)
        });
        let total = bounds
            .iter()
            .try_fold(0u64, |a, &b| a.checked_add(b as u64))
            .ok_or("illumination allocation overflow")?;
        let _native_memory = control.reserve_bytes(total)?;
        objc2::rc::autoreleasepool(|_| {
            let mut buffers = Vec::with_capacity(8);
            for (&len, &bound) in lengths.iter().zip(&bounds) {
                control.check_cancelled()?;
                let b = self
                    .device
                    .newBufferWithLength_options(len, options)
                    .ok_or("illumination GPU allocation failed")?;
                if MTLResource::allocatedSize(&*b) > bound {
                    return Err("illumination native allocation exceeded bound".into());
                }
                buffers.push(b);
                if self.allocation_failure {
                    return Err("injected illumination allocation failure".into());
                }
            }
            let upload = Instant::now();
            unsafe {
                for first in (0..ni).step_by(65536) {
                    control.check_cancelled()?;
                    let count = 65536.min(ni - first);
                    std::ptr::copy_nonoverlapping(
                        values.as_ptr().add(first),
                        buffers[0].contents().as_ptr().cast::<f32>().add(first),
                        count,
                    );
                    let valid = buffers[1].contents().as_ptr().cast::<u8>();
                    let filled = buffers[2].contents().as_ptr().cast::<u8>();
                    for i in first..first + count {
                        *valid.add(i) = u8::from(input.valid[i]);
                        *filled.add(i) = u8::from(input.filled[i]);
                    }
                }
                for first in (0..table.len()).step_by(256) {
                    control.check_cancelled()?;
                    std::ptr::copy_nonoverlapping(
                        table.as_ptr().add(first),
                        buffers[6].contents().as_ptr().cast::<Entry>().add(first),
                        256.min(table.len() - first),
                    );
                }
                *buffers[7].contents().as_ptr().cast::<u32>() = 0;
            }
            timing.upload_ns += ns(upload);
            for first in (0..no).step_by(batch) {
                control.check_cancelled()?;
                params.first = first as u32;
                params.count = batch.min(no - first) as u32;
                objc2::rc::autoreleasepool(|_| -> Result<(), ExecutionError> {
                    let command = self
                        .queue
                        .commandBuffer()
                        .ok_or("illumination command allocation failed")?;
                    let encoder = command
                        .computeCommandEncoder()
                        .ok_or("illumination encoder allocation failed")?;
                    encoder.setComputePipelineState(&self.illumination);
                    unsafe {
                        for (slot, buffer) in buffers.iter().enumerate() {
                            encoder.setBuffer_offset_atIndex(Some(buffer), 0, slot);
                        }
                        encoder.setBytes_length_atIndex(
                            NonNull::from(&params).cast(),
                            size_of::<IlluminationParams>(),
                            8,
                        );
                    }
                    let group = self
                        .illumination
                        .threadExecutionWidth()
                        .min(self.illumination.maxTotalThreadsPerThreadgroup());
                    encoder.dispatchThreads_threadsPerThreadgroup(
                        MTLSize {
                            width: params.count as usize,
                            height: 1,
                            depth: 1,
                        },
                        MTLSize {
                            width: group,
                            height: 1,
                            depth: 1,
                        },
                    );
                    encoder.endEncoding();
                    control.check_cancelled()?;
                    command.commit();
                    if self.cancel_after_submit {
                        control.cancel();
                    }
                    command.waitUntilCompleted();
                    control.check_cancelled()?;
                    if self.command_failure {
                        return Err("injected illumination command failure".into());
                    }
                    if command.status() != MTLCommandBufferStatus::Completed {
                        return Err(format!(
                            "illumination Metal command failed: {:?}",
                            command.error()
                        )
                        .into());
                    }
                    if unsafe { *buffers[7].contents().as_ptr().cast::<u32>() } != 0 {
                        return Err("illumination native arithmetic exceeded its admitted finite/normal range".into());
                    }
                    let seconds = command.GPUEndTime() - command.GPUStartTime();
                    if seconds.is_finite() && seconds >= 0. {
                        timing.gpu_ns += (seconds * 1e9) as u64;
                    }
                    Ok(())
                })?;
            }
            let readback = Instant::now();
            let (mut tile, memory) = cpu::allocate(window, false, control)?;
            let TerrainValues::ScalarShade(out) = &mut tile.values else {
                unreachable!()
            };
            unsafe {
                let valid = buffers[4].contents().as_ptr().cast::<u8>();
                let filled = buffers[5].contents().as_ptr().cast::<u8>();
                for first in (0..no).step_by(65536) {
                    control.check_cancelled()?;
                    let count = 65536.min(no - first);
                    std::ptr::copy_nonoverlapping(
                        buffers[3].contents().as_ptr().cast::<f32>().add(first),
                        out.as_mut_ptr().add(first),
                        count,
                    );
                    for i in first..first + count {
                        tile.valid[i] = *valid.add(i) != 0;
                        tile.filled[i] = *filled.add(i) != 0;
                    }
                }
            }
            timing.readback_ns += ns(readback);
            timing.backend = ActualBackend::Metal;
            control.check_cancelled()?;
            BudgetedTerrainTile::new(tile, memory).map_err(Into::into)
        })
    }
}
