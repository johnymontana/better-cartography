//! Bounded native passes for elevation filters. One command has at most 8M
//! neighbour visits; cancellation is checked between commands and passes.
use super::*;
use crate::generalization::{BilateralSupportV1, DiffusionSupportV1};

#[repr(C)]
struct GeneralizationParams {
    iw: u32,
    ih: u32,
    ow: u32,
    oh: u32,
    ox: i32,
    oy: i32,
    first: u32,
    count: u32,
    mode: u32,
    radius: u32,
    sigma_cells: f32,
    range_sigma: f32,
    lambda: f32,
    gradient_threshold: f32,
    resolution: f32,
}
const _: () = assert!(size_of::<GeneralizationParams>() == 60);

impl MetalBackend {
    pub(super) fn execute_generalization(
        &mut self,
        operation: &TerrainOperation,
        input: &TerrainTile,
        window: GridWindow,
        grid: &ProcessingGrid,
        control: &TerrainReadControl,
        timing: &mut NodeTiming,
    ) -> Result<BudgetedTerrainTile, ExecutionError> {
        control.check_cancelled()?;
        let TerrainValues::Elevation(values) = &input.values else {
            return Err("generalization requires elevation".into());
        };
        let mut gaussian = None;
        let (mode, radius, sigma, range, lambda, threshold, passes) = match operation {
            TerrainOperation::GaussianV1 {
                sigma_m,
                truncate_sigma,
                ..
            } => {
                let support = crate::gaussian::GaussianSupportV1::resolve(
                    *sigma_m,
                    *truncate_sigma,
                    grid.resolution_m,
                )?;
                gaussian = Some(crate::gaussian::GaussianKernelV1::new(support, control)?);
                (2, support.radius_cells(), 1., 1., 0., 1., 2)
            }
            TerrainOperation::BilateralV1 {
                spatial_sigma_m,
                range_sigma_m,
                truncate_sigma,
                ..
            } => {
                let s = BilateralSupportV1::resolve(
                    *spatial_sigma_m,
                    *range_sigma_m,
                    *truncate_sigma,
                    grid.resolution_m,
                )?;
                (0, s.radius, s.sigma_cells, s.range_sigma_m, 0.0, 1.0, 1)
            }
            TerrainOperation::PeronaMalikV1 {
                diffusion_sigma_m,
                gradient_threshold,
                ..
            } => {
                let s = DiffusionSupportV1::resolve(
                    *diffusion_sigma_m,
                    *gradient_threshold,
                    grid.resolution_m,
                )?;
                (1, 1, 1.0, 1.0, s.lambda, s.gradient_threshold, s.steps)
            }
            _ => return Err("unsupported generalization operation".into()),
        };
        if !(1e-8..=1e8).contains(&grid.resolution_m)
            || !(1e-8..=1e8).contains(&threshold)
            || !(1e-8..=1e8).contains(&sigma)
            || !(1e-8..=1e12).contains(&range)
            || (mode == 1 && !(1e-20..=0.2).contains(&lambda))
            || values
                .iter()
                .zip(&input.valid)
                .any(|(v, valid)| *valid && (*v != 0.0 && !(1e-20..=1e10).contains(&v.abs())))
        {
            return Err("generalization exceeds admitted Metal precision range; use CPU for extreme samples/parameters".into());
        }
        let source_count = input
            .window
            .checked_cells()
            .ok_or("invalid generalization source window")?;
        if source_count > i32::MAX as usize || input.window.width > i32::MAX as u32 {
            return Err("generalization local index range exceeded".into());
        }
        if values.len() != source_count
            || input.valid.len() != source_count
            || input.filled.len() != source_count
        {
            return Err("generalization input lengths do not match window".into());
        }
        let lengths = [
            source_count * 4,
            source_count,
            source_count,
            source_count * 4,
            source_count,
            source_count,
            gaussian.as_ref().map_or(4, |k| k.weights().len() * 4),
        ];
        let options = MTLResourceOptions::StorageModeShared;
        let bounds: Vec<_> = lengths
            .iter()
            .map(|&len| {
                self.device
                    .heapBufferSizeAndAlignWithLength_options(len, options)
                    .size
                    .max(len.div_ceil(65536) * 65536)
            })
            .collect();
        let total = bounds
            .iter()
            .try_fold(0u64, |a, &b| a.checked_add(b as u64))
            .ok_or("GPU generalization allocation overflow")?;
        let _memory = control.reserve_bytes(total)?;
        objc2::rc::autoreleasepool(|_| {
            let mut buffers = Vec::with_capacity(7);
            for (&length, &bound) in lengths.iter().zip(&bounds) {
                control.check_cancelled()?;
                let buffer = self
                    .device
                    .newBufferWithLength_options(length, options)
                    .ok_or("GPU generalization allocation failure")?;
                if MTLResource::allocatedSize(&*buffer) > bound {
                    return Err("GPU allocation exceeds admitted size bound".into());
                }
                buffers.push(buffer);
                if self.allocation_failure {
                    return Err("injected GPU allocation failure after first buffer".into());
                }
            }
            let upload = Instant::now();
            unsafe {
                std::ptr::copy_nonoverlapping(
                    values.as_ptr(),
                    buffers[0].contents().as_ptr().cast::<f32>(),
                    source_count,
                );
                if let Some(kernel) = &gaussian {
                    let weights = buffers[6].contents().as_ptr().cast::<f32>();
                    for (i, &weight) in kernel.weights().iter().enumerate() {
                        *weights.add(i) = weight as f32;
                    }
                }
                let valid = buffers[1].contents().as_ptr().cast::<u8>();
                let filled = buffers[2].contents().as_ptr().cast::<u8>();
                for i in 0..source_count {
                    if i.is_multiple_of(65536) {
                        control.check_cancelled()?;
                    }
                    *valid.add(i) = u8::from(input.valid[i]);
                    *filled.add(i) = u8::from(input.filled[i]);
                }
            }
            timing.upload_ns += ns(upload);
            let mut source_window = input.window;
            let mut source_base = 0;
            let work_per_cell = if mode == 0 {
                (u64::from(radius) * 2 + 1).pow(2)
            } else if mode == 2 {
                u64::from(radius) * 2 + 1
            } else {
                5
            };
            let batch_limit = (8_388_608u64 / work_per_cell).clamp(1, 1_048_576) as usize;
            for pass in 0..passes {
                let target = if mode == 2 && pass == 0 {
                    let top = (window.y - i64::from(radius)).max(0);
                    let bottom = (window.y + i64::from(window.height) + i64::from(radius))
                        .min(grid.height as i64);
                    GridWindow {
                        x: window.x,
                        y: top,
                        width: window.width,
                        height: u32::try_from(bottom - top)
                            .map_err(|_| "Gaussian intermediate height overflow")?,
                    }
                } else {
                    super::super::super::CellInsets::radius(if mode == 1 {
                        passes - pass - 1
                    } else {
                        0
                    })
                    .expand(window, grid)?
                };
                let n = target
                    .checked_cells()
                    .ok_or("invalid generalization target")?;
                let output_base = 3 - source_base;
                for first in (0..n).step_by(batch_limit) {
                    control.check_cancelled()?;
                    let count = (n - first).min(batch_limit);
                    let params = GeneralizationParams {
                        iw: source_window.width,
                        ih: source_window.height,
                        ow: target.width,
                        oh: target.height,
                        ox: i32::try_from(target.x - source_window.x)
                            .map_err(|_| "GPU coordinate overflow")?,
                        oy: i32::try_from(target.y - source_window.y)
                            .map_err(|_| "GPU coordinate overflow")?,
                        first: u32::try_from(first).map_err(|_| "GPU output offset overflow")?,
                        count: count as u32,
                        mode: if mode == 2 { 2 + pass } else { mode },
                        radius,
                        sigma_cells: sigma as f32,
                        range_sigma: range as f32,
                        lambda: lambda as f32,
                        gradient_threshold: threshold as f32,
                        resolution: grid.resolution_m as f32,
                    };
                    objc2::rc::autoreleasepool(|_| -> Result<(), ExecutionError> {
                        let command = self
                            .queue
                            .commandBuffer()
                            .ok_or("GPU command buffer allocation failure")?;
                        let encoder = command
                            .computeCommandEncoder()
                            .ok_or("GPU encoder allocation failure")?;
                        encoder.setComputePipelineState(&self.generalization);
                        unsafe {
                            for k in 0..3 {
                                encoder.setBuffer_offset_atIndex(
                                    Some(&buffers[source_base + k]),
                                    0,
                                    k,
                                );
                                encoder.setBuffer_offset_atIndex(
                                    Some(&buffers[output_base + k]),
                                    0,
                                    3 + k,
                                );
                            }
                            encoder.setBuffer_offset_atIndex(Some(&buffers[6]), 0, 7);
                            encoder.setBytes_length_atIndex(
                                NonNull::from(&params).cast(),
                                size_of::<GeneralizationParams>(),
                                6,
                            );
                        }
                        let group = self
                            .generalization
                            .threadExecutionWidth()
                            .min(self.generalization.maxTotalThreadsPerThreadgroup());
                        encoder.dispatchThreads_threadsPerThreadgroup(
                            MTLSize {
                                width: count,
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
                            return Err("injected failure after Metal command completion".into());
                        }
                        if command.status() != MTLCommandBufferStatus::Completed {
                            return Err(command
                                .error()
                                .map(|e| e.to_string())
                                .unwrap_or_else(|| "Metal generalization command failed".into())
                                .into());
                        }
                        timing.gpu_ns +=
                            ((command.GPUEndTime() - command.GPUStartTime()).max(0.0) * 1e9) as u64;
                        Ok(())
                    })?;
                }
                source_window = target;
                source_base = output_base;
            }
            let readback = Instant::now();
            let (mut tile, memory) = cpu::allocate(window, false, control)?;
            cpu::scalar_type(&mut tile, TerrainValueType::Elevation);
            let TerrainValues::Elevation(output) = &mut tile.values else {
                unreachable!()
            };
            let n = output.len();
            unsafe {
                std::ptr::copy_nonoverlapping(
                    buffers[source_base].contents().as_ptr().cast::<f32>(),
                    output.as_mut_ptr(),
                    n,
                );
                let valid = buffers[source_base + 1].contents().as_ptr().cast::<u8>();
                let filled = buffers[source_base + 2].contents().as_ptr().cast::<u8>();
                for i in 0..n {
                    if i.is_multiple_of(65536) {
                        control.check_cancelled()?;
                    }
                    tile.valid[i] = *valid.add(i) != 0;
                    tile.filled[i] = *filled.add(i) != 0;
                }
            }
            timing.readback_ns += ns(readback);
            timing.backend = ActualBackend::Metal;
            control.check_cancelled()?;
            BudgetedTerrainTile::new(tile, memory).map_err(Into::into)
        })
    }
}
