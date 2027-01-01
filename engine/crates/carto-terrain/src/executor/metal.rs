#[cfg(target_os = "macos")]
#[path = "metal_masks.rs"]
mod masks;
pub fn kernel_bytes() -> &'static [u8] {
    #[cfg(target_os = "macos")]
    {
        include_bytes!(concat!(env!("OUT_DIR"), "/terrain.metallib"))
    }
    #[cfg(not(target_os = "macos"))]
    {
        &[]
    }
}
pub const KERNEL_ID: &str = env!("CARTO_TERRAIN_KERNEL_ID");

/// Terrain admission/cancellation errors must retain their type so the executor
/// can evict optional caches before deciding whether a backend fallback is needed.
#[derive(Debug)]
pub(crate) enum ExecutionError {
    Terrain(crate::TerrainReadError),
    Backend(String),
}
impl From<crate::TerrainReadError> for ExecutionError {
    fn from(value: crate::TerrainReadError) -> Self {
        Self::Terrain(value)
    }
}
impl From<String> for ExecutionError {
    fn from(value: String) -> Self {
        Self::Backend(value)
    }
}
impl From<&str> for ExecutionError {
    fn from(value: &str) -> Self {
        Self::Backend(value.into())
    }
}
#[cfg(target_os = "macos")]
mod native {
    mod generalization;
    mod illumination;
    mod tint;
    mod tone;
    use super::super::{ActualBackend, NodeTiming, cpu, ns};
    use super::ExecutionError;
    use crate::{BudgetedTerrainTile, TerrainReadControl};
    use carto_core::terrain::*;
    use dispatch2::DispatchData;
    use objc2::{rc::Retained, runtime::ProtocolObject};
    use objc2_foundation::NSString;
    use objc2_metal::*;
    use std::{ptr::NonNull, time::Instant};
    #[repr(C)]
    struct Params {
        iw: u32,
        ih: u32,
        ow: u32,
        oh: u32,
        ox: i32,
        oy: i32,
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
        inv_denom: f32,
        z: f32,
        cos_z: f32,
        sin_z: f32,
        cos_a: f32,
        sin_a: f32,
        mode: u32,
    }
    const _: () = assert!(size_of::<Params>() == 68);
    type Device = Retained<ProtocolObject<dyn MTLDevice>>;
    type Pipeline = Retained<ProtocolObject<dyn MTLComputePipelineState>>;
    pub struct MetalBackend {
        pub(super) device: Device,
        pub(super) queue: Retained<ProtocolObject<dyn MTLCommandQueue>>,
        classic: Pipeline,
        color: Pipeline,
        physical: Pipeline,
        equal_four: Pipeline,
        combine: Pipeline,
        pub(super) mask_point: Pipeline,
        pub(super) mask_horizontal: Pipeline,
        pub(super) mask_vertical: Pipeline,
        tone_scalar: Pipeline,
        tone_blend: Pipeline,
        generalization: Pipeline,
        tint: Pipeline,
        illumination: Pipeline,
        modulate: Pipeline,
        pub(super) allocation_failure: bool,
        pub(super) command_failure: bool,
        pub(super) cancel_after_submit: bool,
    }
    impl MetalBackend {
        pub fn new() -> Result<Self, String> {
            objc2::rc::autoreleasepool(|_| Self::initialize())
        }
        fn initialize() -> Result<Self, String> {
            let device = MTLCreateSystemDefaultDevice().ok_or("no Metal device")?;
            let data = DispatchData::from_static_bytes(super::kernel_bytes());
            let library = device
                .newLibraryWithData_error(&data)
                .map_err(|e| e.to_string())?;
            let make = |name: &str| -> Result<Pipeline, String> {
                let function = library
                    .newFunctionWithName(&NSString::from_str(name))
                    .ok_or_else(|| format!("missing terrain kernel {name}"))?;
                device
                    .newComputePipelineStateWithFunction_error(&function)
                    .map_err(|e| e.to_string())
            };
            let classic = make("classic")?;
            let color = make("shade_color")?;
            let physical = make("physical_shading")?;
            let equal_four = make("legacy_equal_four")?;
            let combine = make("combine_shade")?;
            let mask_point = make("mask_point")?;
            let mask_horizontal = make("mask_feather_horizontal")?;
            let mask_vertical = make("mask_feather_vertical")?;
            let tone_scalar = make("tone_scalar")?;
            let tone_blend = make("tone_blend")?;
            let generalization = make("elevation_generalization")?;
            let tint = make("terrain_tint")?;
            let illumination = make("terrain_illumination")?;
            let modulate = make("terrain_modulate_color")?;
            let queue = device
                .newCommandQueueWithMaxCommandBufferCount(1)
                .ok_or("Metal queue allocation failed")?;
            Ok(Self {
                device,
                queue,
                classic,
                color,
                physical,
                equal_four,
                combine,
                mask_point,
                mask_horizontal,
                mask_vertical,
                tone_scalar,
                tone_blend,
                generalization,
                tint,
                illumination,
                modulate,
                allocation_failure: false,
                command_failure: false,
                cancel_after_submit: false,
            })
        }
        pub fn inject_allocation_failure(&mut self, enabled: bool) {
            self.allocation_failure = enabled;
        }
        pub fn inject_command_failure(&mut self, enabled: bool) {
            self.command_failure = enabled;
        }
        pub fn inject_cancellation_after_submit(&mut self, enabled: bool) {
            self.cancel_after_submit = enabled;
        }
        pub fn execute(
            &mut self,
            op: &TerrainOperation,
            inputs: &[&TerrainTile],
            window: GridWindow,
            grid: &ProcessingGrid,
            control: &TerrainReadControl,
            timing: &mut NodeTiming,
        ) -> Result<BudgetedTerrainTile, ExecutionError> {
            if super::super::illumination_cpu::owns(op) {
                return self.execute_illumination(op, inputs, window, grid, control, timing);
            }
            if matches!(op, TerrainOperation::ModulateColorV1 { .. }) {
                return self.execute_modulate(op, inputs, window, control, timing);
            }
            if matches!(op, TerrainOperation::TintV1 { .. }) {
                return self.execute_tint(op, inputs, window, control, timing);
            }
            if super::masks::supports(op) {
                return super::masks::execute(self, op, inputs, window, grid, control, timing);
            }
            if super::super::tone_cpu::owns(op) {
                return self.execute_tone(op, inputs, window, grid, control, timing);
            }
            if let TerrainOperation::CombineShadeV1 { inputs: weights } = op {
                return self.execute_combine(weights, inputs, window, control, timing);
            }
            let input = inputs.first().ok_or("missing Metal input")?;
            if matches!(
                op,
                TerrainOperation::GaussianV1 { .. }
                    | TerrainOperation::BilateralV1 { .. }
                    | TerrainOperation::PeronaMalikV1 { .. }
            ) {
                return self.execute_generalization(op, input, window, grid, control, timing);
            }
            let checked = || control.check_cancelled();
            checked()?;
            let scalar = match &input.values {
                TerrainValues::Elevation(v) | TerrainValues::ScalarShade(v) => v,
                _ => return Err("unsupported GPU input type".into()),
            };
            // Fixed dispatch cap also bounds cancellation latency; larger requested tiles
            // use equivalent CPU execution in Auto, never a lower-quality GPU result.
            if window.width as u64 * window.height as u64 > 1024 * 1024 {
                return Err("GPU batch exceeds 1M-cell dispatch cap".into());
            }
            let is_color = matches!(op, TerrainOperation::ShadeToColorV1 { .. });
            let (az, alt, z, mode) = match op {
                TerrainOperation::Classic {
                    algorithm,
                    azimuth_deg,
                    altitude_deg,
                    z_factor,
                    ..
                } => (
                    if *algorithm == ClassicAlgorithm::HornLambertV1 {
                        crate::shading::wrapped_azimuth(*azimuth_deg)?
                    } else {
                        *azimuth_deg
                    },
                    *altitude_deg,
                    *z_factor,
                    if *algorithm == ClassicAlgorithm::LegacyHornLambertV0 {
                        0
                    } else {
                        2
                    },
                ),
                TerrainOperation::Multidirectional {
                    algorithm,
                    altitude_deg,
                    z_factor,
                    ..
                } => (
                    0.0,
                    *altitude_deg,
                    *z_factor,
                    if *algorithm == MultidirectionalAlgorithm::LegacyEqualFourV0 {
                        1
                    } else {
                        3
                    },
                ),
                TerrainOperation::SlopeDegreesV1 { .. } => (0.0, 45.0, 1.0, 4),
                TerrainOperation::AspectDegreesV1 { .. } => (0.0, 45.0, 1.0, 5),
                TerrainOperation::ShadeToColorV1 { .. } => (0.0, 0.0, 1.0, 6),
                _ => return Err("unsupported GPU algorithm".into()),
            };
            let inv = 1.0 / (8.0 * grid.resolution_m);
            if (2..=5).contains(&mode) {
                if !(1e-10..=1e10).contains(&grid.resolution_m)
                    || !(1e-10..=1e10).contains(&z)
                    || scalar.iter().zip(&input.valid).any(|(v, valid)| {
                        *valid && (*v != 0.0 && !(1e-10..=1e15).contains(&v.abs()))
                    })
                {
                    return Err("physical Horn V1 exceeds admitted Metal precision range; use CPU for tiny/subnormal samples or extreme cell size/exaggeration".into());
                }
            } else if !is_color
                && (az.abs() > 36000.0
                    || !(1e-20..=1e10).contains(&inv)
                    || !(0.0..=1e10).contains(&z)
                    || scalar
                        .iter()
                        .zip(&input.valid)
                        .any(|(v, valid)| *valid && v.abs() > 1e15))
            {
                return Err("classic parameters exceed admitted GPU precision range".into());
            }
            let i32v =
                |v: i64| i32::try_from(v).map_err(|_| "GPU local coordinate overflow".to_string());
            let zen = (90.0 - alt).to_radians();
            let az = if mode == 0 || mode == 1 {
                (360.0 - az + 90.0).to_radians()
            } else {
                az.to_radians()
            };
            let params = Params {
                iw: input.window.width,
                ih: input.window.height,
                ow: window.width,
                oh: window.height,
                ox: i32v(window.x - input.window.x)?,
                oy: i32v(window.y - input.window.y)?,
                left: i32v((-input.window.x).max(0))?,
                top: i32v((-input.window.y).max(0))?,
                right: i32v(
                    (grid.width as i64 - 1 - input.window.x).min(input.window.width as i64 - 1),
                )?,
                bottom: i32v(
                    (grid.height as i64 - 1 - input.window.y).min(input.window.height as i64 - 1),
                )?,
                inv_denom: inv as f32,
                z: z as f32,
                cos_z: if mode <= 1 {
                    zen.cos()
                } else {
                    alt.to_radians().sin()
                } as f32,
                sin_z: if mode <= 1 {
                    zen.sin()
                } else {
                    alt.to_radians().cos()
                } as f32,
                cos_a: az.cos() as f32,
                sin_a: az.sin() as f32,
                mode,
            };
            let n = window.checked_cells().ok_or("bad GPU dimensions")?;
            let count = scalar.len();
            let lengths = [
                count * 4,
                count,
                count,
                n * if is_color { 16 } else { 4 },
                n,
                n,
            ];
            let options = MTLResourceOptions::StorageModeShared;
            let bounds: Vec<usize> = lengths
                .iter()
                .map(|&len| {
                    let size = self
                        .device
                        .heapBufferSizeAndAlignWithLength_options(len, options)
                        .size;
                    size.max(len.div_ceil(65536) * 65536)
                })
                .collect();
            let total = bounds
                .iter()
                .try_fold(0u64, |a, &b| a.checked_add(b as u64))
                .ok_or("GPU allocation size overflow")?;
            let _gpu_memory = control.reserve_bytes(total)?;
            // Drain command buffers and internal autoreleased Metal objects before
            // releasing their GPU budget, including every early failure path.
            objc2::rc::autoreleasepool(|_| {
                let mut buffers = Vec::with_capacity(6);
                for (&len, &bound) in lengths.iter().zip(&bounds) {
                    let buffer = self
                        .device
                        .newBufferWithLength_options(len, options)
                        .ok_or("GPU allocation failure")?;
                    if MTLResource::allocatedSize(&*buffer) > bound {
                        return Err("GPU allocation exceeds admitted size bound".into());
                    }
                    buffers.push(buffer);
                    if self.allocation_failure {
                        return Err("injected GPU allocation failure after first buffer".into());
                    }
                }
                let upload = Instant::now();
                // Shared buffers still own separate memory from the leased Rust arrays.
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        scalar.as_ptr(),
                        buffers[0].contents().as_ptr().cast::<f32>(),
                        count,
                    );
                    let validity = buffers[1].contents().as_ptr().cast::<u8>();
                    let filled = buffers[2].contents().as_ptr().cast::<u8>();
                    for i in 0..count {
                        *validity.add(i) = u8::from(input.valid[i]);
                        *filled.add(i) = u8::from(input.filled[i]);
                    }
                }
                timing.upload_ns = ns(upload);
                checked()?;
                let command = self
                    .queue
                    .commandBuffer()
                    .ok_or("GPU command buffer allocation failure")?;
                let encoder = command
                    .computeCommandEncoder()
                    .ok_or("GPU encoder allocation failure")?;
                let pipeline = match mode {
                    0 => &self.classic,
                    1 => &self.equal_four,
                    2..=5 => &self.physical,
                    _ => &self.color,
                };
                encoder.setComputePipelineState(pipeline);
                unsafe {
                    for (i, b) in buffers.iter().enumerate() {
                        encoder.setBuffer_offset_atIndex(Some(b), 0, i);
                    }
                    encoder.setBytes_length_atIndex(
                        NonNull::from(&params).cast(),
                        size_of::<Params>(),
                        6,
                    );
                }
                let group = pipeline
                    .threadExecutionWidth()
                    .min(pipeline.maxTotalThreadsPerThreadgroup());
                encoder.dispatchThreads_threadsPerThreadgroup(
                    MTLSize {
                        width: window.width as usize,
                        height: window.height as usize,
                        depth: 1,
                    },
                    MTLSize {
                        width: group,
                        height: 1,
                        depth: 1,
                    },
                );
                encoder.endEncoding();
                checked()?;
                command.commit();
                if self.cancel_after_submit {
                    control.cancel();
                }
                command.waitUntilCompleted();
                // Submitted commands cannot be aborted: buffers/reservation stay alive until
                // completion even if cancellation happened while the GPU was executing.
                checked()?;
                if self.command_failure {
                    return Err("injected failure after Metal command completion".into());
                }
                if command.status() != MTLCommandBufferStatus::Completed {
                    return Err(command
                        .error()
                        .map(|e| e.to_string())
                        .unwrap_or_else(|| "Metal command failed".into())
                        .into());
                }
                timing.gpu_ns =
                    ((command.GPUEndTime() - command.GPUStartTime()).max(0.0) * 1e9) as u64;
                let readback = Instant::now();
                let (mut tile, memory) = cpu::allocate(window, is_color, control)?;
                cpu::scalar_type(&mut tile, op.output_type());
                unsafe {
                    match &mut tile.values {
                        TerrainValues::Color(v) => std::ptr::copy_nonoverlapping(
                            buffers[3].contents().as_ptr().cast::<[f32; 4]>(),
                            v.as_mut_ptr(),
                            n,
                        ),
                        TerrainValues::ScalarShade(v)
                        | TerrainValues::SlopeDegrees(v)
                        | TerrainValues::AspectDegrees(v) => std::ptr::copy_nonoverlapping(
                            buffers[3].contents().as_ptr().cast::<f32>(),
                            v.as_mut_ptr(),
                            n,
                        ),
                        _ => unreachable!(),
                    }
                    let validity = buffers[4].contents().as_ptr().cast::<u8>();
                    let filled = buffers[5].contents().as_ptr().cast::<u8>();
                    for i in 0..n {
                        tile.valid[i] = *validity.add(i) != 0;
                        tile.filled[i] = *filled.add(i) != 0;
                    }
                }
                timing.readback_ns = ns(readback);
                timing.backend = ActualBackend::Metal;
                checked()?;
                BudgetedTerrainTile::new(tile, memory).map_err(Into::into)
            })
        }
        fn execute_combine(
            &mut self,
            weights: &[WeightedShade],
            inputs: &[&TerrainTile],
            window: GridWindow,
            control: &TerrainReadControl,
            timing: &mut NodeTiming,
        ) -> Result<BudgetedTerrainTile, ExecutionError> {
            let checked = || control.check_cancelled();
            checked()?;
            let n = window.checked_cells().ok_or("bad Combine dimensions")?;
            if n > 1024 * 1024 {
                return Err("GPU batch exceeds 1M-cell dispatch cap".into());
            }
            let sum: f64 = weights.iter().map(|w| w.weight).sum();
            let active: Vec<_> = weights.iter().filter(|w| w.weight > 0.0).collect();
            if !sum.is_finite() || sum <= 0.0 || active.len() != inputs.len() {
                return Err("invalid Combine weights/input count".into());
            }
            let count = inputs
                .iter()
                .map(|t| {
                    t.window
                        .checked_cells()
                        .ok_or("bad Combine input dimensions")
                })
                .collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .max()
                .ok_or("missing Combine input")?;
            let lengths = [count * 4, count, count, n * 4, n, n];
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
                .ok_or("GPU allocation overflow")?;
            let _gpu_memory = control.reserve_bytes(total)?;
            objc2::rc::autoreleasepool(|_| {
                let mut buffers = Vec::with_capacity(6);
                for (&len, &bound) in lengths.iter().zip(&bounds) {
                    let b = self
                        .device
                        .newBufferWithLength_options(len, options)
                        .ok_or("GPU Combine allocation failure")?;
                    if MTLResource::allocatedSize(&*b) > bound {
                        return Err("GPU allocation exceeds admitted size bound".into());
                    }
                    buffers.push(b);
                    if self.allocation_failure {
                        return Err("injected GPU allocation failure after first buffer".into());
                    }
                }
                unsafe {
                    std::ptr::write_bytes(buffers[3].contents().as_ptr().cast::<f32>(), 0, n);
                    std::ptr::write_bytes(buffers[4].contents().as_ptr().cast::<u8>(), 1, n);
                    std::ptr::write_bytes(buffers[5].contents().as_ptr().cast::<u8>(), 0, n);
                }
                for (weight, input) in active.iter().zip(inputs) {
                    checked()?;
                    let TerrainValues::ScalarShade(scalar) = &input.values else {
                        return Err("Combine needs scalar shades".into());
                    };
                    let upload = Instant::now();
                    unsafe {
                        std::ptr::copy_nonoverlapping(
                            scalar.as_ptr(),
                            buffers[0].contents().as_ptr().cast::<f32>(),
                            scalar.len(),
                        );
                        let valid = buffers[1].contents().as_ptr().cast::<u8>();
                        let filled = buffers[2].contents().as_ptr().cast::<u8>();
                        for i in 0..scalar.len() {
                            *valid.add(i) = u8::from(input.valid[i]);
                            *filled.add(i) = u8::from(input.filled[i]);
                        }
                    }
                    timing.upload_ns += ns(upload);
                    let params = Params {
                        iw: input.window.width,
                        ih: input.window.height,
                        ow: window.width,
                        oh: window.height,
                        ox: i32::try_from(window.x - input.window.x)
                            .map_err(|_| "Combine local coordinate overflow")?,
                        oy: i32::try_from(window.y - input.window.y)
                            .map_err(|_| "Combine local coordinate overflow")?,
                        left: 0,
                        top: 0,
                        right: 0,
                        bottom: 0,
                        inv_denom: 0.0,
                        z: (weight.weight / sum) as f32,
                        cos_z: 0.0,
                        sin_z: 0.0,
                        cos_a: 0.0,
                        sin_a: 0.0,
                        mode: 7,
                    };
                    // Per-pass pool drains completed commands before reusing the
                    // bounded input buffers, even for all 256 durable inputs.
                    objc2::rc::autoreleasepool(|_| -> Result<(), ExecutionError> {
                        let command = self
                            .queue
                            .commandBuffer()
                            .ok_or("GPU command buffer allocation failure")?;
                        let encoder = command
                            .computeCommandEncoder()
                            .ok_or("GPU encoder allocation failure")?;
                        encoder.setComputePipelineState(&self.combine);
                        unsafe {
                            for (i, b) in buffers.iter().enumerate() {
                                encoder.setBuffer_offset_atIndex(Some(b), 0, i);
                            }
                            encoder.setBytes_length_atIndex(
                                NonNull::from(&params).cast(),
                                size_of::<Params>(),
                                6,
                            );
                        }
                        let group = self
                            .combine
                            .threadExecutionWidth()
                            .min(self.combine.maxTotalThreadsPerThreadgroup());
                        encoder.dispatchThreads_threadsPerThreadgroup(
                            MTLSize {
                                width: window.width as usize,
                                height: window.height as usize,
                                depth: 1,
                            },
                            MTLSize {
                                width: group,
                                height: 1,
                                depth: 1,
                            },
                        );
                        encoder.endEncoding();
                        checked()?;
                        command.commit();
                        if self.cancel_after_submit {
                            control.cancel();
                        }
                        command.waitUntilCompleted();
                        checked()?;
                        if self.command_failure {
                            return Err("injected failure after Metal command completion".into());
                        }
                        if command.status() != MTLCommandBufferStatus::Completed {
                            return Err(command
                                .error()
                                .map(|e| e.to_string())
                                .unwrap_or_else(|| "Metal Combine command failed".into())
                                .into());
                        }
                        timing.gpu_ns +=
                            ((command.GPUEndTime() - command.GPUStartTime()).max(0.0) * 1e9) as u64;
                        Ok(())
                    })?;
                }
                let readback = Instant::now();
                let (mut tile, memory) = cpu::allocate(window, false, control)?;
                let TerrainValues::ScalarShade(values) = &mut tile.values else {
                    unreachable!()
                };
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        buffers[3].contents().as_ptr().cast::<f32>(),
                        values.as_mut_ptr(),
                        n,
                    );
                    let valid = buffers[4].contents().as_ptr().cast::<u8>();
                    let filled = buffers[5].contents().as_ptr().cast::<u8>();
                    for i in 0..n {
                        tile.valid[i] = *valid.add(i) != 0;
                        tile.filled[i] = *filled.add(i) != 0;
                    }
                }
                timing.readback_ns = ns(readback);
                timing.backend = ActualBackend::Metal;
                checked()?;
                BudgetedTerrainTile::new(tile, memory).map_err(Into::into)
            })
        }
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn combine_native_failure_paths_release_buffers_after_completion() {
            let Ok(mut gpu) = MetalBackend::new() else {
                assert!(
                    std::env::var_os("CARTO_REQUIRE_GPU").is_none_or(|v| v != "1"),
                    "Metal required"
                );
                eprintln!("skipped direct Combine native failure paths: no Metal device");
                return;
            };
            let window = GridWindow {
                x: 0,
                y: 0,
                width: 1,
                height: 1,
            };
            let a = TerrainTile {
                window,
                values: TerrainValues::ScalarShade(vec![0.2]),
                valid: vec![true],
                filled: vec![false],
            };
            let b = TerrainTile {
                window,
                values: TerrainValues::ScalarShade(vec![0.8]),
                valid: vec![true],
                filled: vec![true],
            };
            let weights = [
                WeightedShade {
                    input: TerrainInput::OriginalElevation,
                    weight: 1.0,
                },
                WeightedShade {
                    input: TerrainInput::OriginalElevation,
                    weight: 3.0,
                },
            ];
            let mut timing = NodeTiming {
                node: "direct-combine".into(),
                backend: ActualBackend::Cpu,
                fallback: None,
                wall_ns: 0,
                cpu_ns: 0,
                upload_ns: 0,
                gpu_ns: 0,
                readback_ns: 0,
                output_bytes: 0,
            };
            for failure in 0..3 {
                let control = TerrainReadControl::new(1024 * 1024).unwrap();
                gpu.inject_allocation_failure(failure == 0);
                gpu.inject_command_failure(failure == 1);
                gpu.inject_cancellation_after_submit(failure == 2);
                assert!(
                    gpu.execute_combine(&weights, &[&a, &b], window, &control, &mut timing)
                        .is_err()
                );
                assert_eq!(
                    control.used_bytes(),
                    0,
                    "native buffer lease survived failure {failure}"
                );
            }
            gpu.inject_allocation_failure(false);
            gpu.inject_command_failure(false);
            gpu.inject_cancellation_after_submit(false);
            let tight = TerrainReadControl::new(1).unwrap();
            assert!(matches!(
                gpu.execute_combine(&weights, &[&a, &b], window, &tight, &mut timing),
                Err(ExecutionError::Terrain(
                    crate::TerrainReadError::BudgetExceeded { .. }
                ))
            ));
            assert_eq!(tight.used_bytes(), 0);
            let control = TerrainReadControl::new(1024 * 1024).unwrap();
            let result = gpu
                .execute_combine(&weights, &[&a, &b], window, &control, &mut timing)
                .unwrap();
            let TerrainValues::ScalarShade(values) = &result.values else {
                panic!()
            };
            assert!((values[0] - 0.65).abs() < 1e-6);
            assert!(result.valid[0] && result.filled[0]);
            assert_eq!(control.used_bytes(), result.reserved_bytes());
            drop(result);
            assert_eq!(control.used_bytes(), 0);
        }
    }
}
#[cfg(target_os = "macos")]
pub use native::MetalBackend;
/// The stand-in where the Metal executor is not built. `TerrainExecutor` in
/// `Auto` mode then runs every node on the CPU kernels and records this
/// reason in the node's timing; `RequireMetal` fails.
///
/// SPIKE(ios): iOS and its simulator use this stand-in, although they have
/// Metal. A port needs: the kernels compiled per SDK (`build.rs` runs `metal`
/// and `metallib` with `--sdk macosx -mmacosx-version-min` only, and the
/// kernel hash salt names macOS), the `objc2`, `objc2-metal` and `dispatch2`
/// dependencies and every `target_os = "macos"` gate of this crate widened to
/// the Apple targets, `scripts/check-terrain-kernel.py` taught about an iOS
/// slice, and the CPU/Metal parity tests run on a device (the simulator's
/// Metal is a translation layer with its own limits). Until then terrain on
/// iOS is CPU only, and a node that falls back is not kept in the executor's
/// optional node cache unless its step is canonically CPU.
#[cfg(not(target_os = "macos"))]
pub struct MetalBackend;
#[cfg(not(target_os = "macos"))]
impl MetalBackend {
    pub fn new() -> Result<Self, String> {
        Err("Metal unavailable on this platform".into())
    }
    pub fn inject_allocation_failure(&mut self, _: bool) {}
    pub fn inject_command_failure(&mut self, _: bool) {}
    pub fn inject_cancellation_after_submit(&mut self, _: bool) {}
    pub fn execute(
        &mut self,
        _: &carto_core::terrain::TerrainOperation,
        _: &[&carto_core::terrain::TerrainTile],
        _: carto_core::terrain::GridWindow,
        _: &carto_core::terrain::ProcessingGrid,
        _: &crate::TerrainReadControl,
        _: &mut super::NodeTiming,
    ) -> Result<crate::BudgetedTerrainTile, ExecutionError> {
        Err("Metal unavailable on this platform".into())
    }
}
