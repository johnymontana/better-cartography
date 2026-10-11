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
#[cfg(target_os = "macos")]
mod native {
    use super::super::{ActualBackend, NodeTiming, cpu, ns};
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
    }
    const _: () = assert!(size_of::<Params>() == 64);
    type Device = Retained<ProtocolObject<dyn MTLDevice>>;
    type Pipeline = Retained<ProtocolObject<dyn MTLComputePipelineState>>;
    pub struct MetalBackend {
        device: Device,
        queue: Retained<ProtocolObject<dyn MTLCommandQueue>>,
        classic: Pipeline,
        color: Pipeline,
        allocation_failure: bool,
        command_failure: bool,
        cancel_after_submit: bool,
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
            let queue = device
                .newCommandQueueWithMaxCommandBufferCount(1)
                .ok_or("Metal queue allocation failed")?;
            Ok(Self {
                device,
                queue,
                classic,
                color,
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
            input: &TerrainTile,
            window: GridWindow,
            grid: &ProcessingGrid,
            control: &TerrainReadControl,
            timing: &mut NodeTiming,
        ) -> Result<BudgetedTerrainTile, String> {
            let checked = || control.check_cancelled().map_err(|e| e.to_string());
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
            let (az, alt, z) = match op {
                TerrainOperation::Classic {
                    algorithm: ClassicAlgorithm::LegacyHornLambertV0,
                    azimuth_deg,
                    altitude_deg,
                    z_factor,
                    ..
                } => (*azimuth_deg, *altitude_deg, *z_factor),
                TerrainOperation::ShadeToColorV1 { .. } => (0.0, 0.0, 1.0),
                _ => return Err("unsupported GPU algorithm".into()),
            };
            let inv = 1.0 / (8.0 * grid.resolution_m);
            if !is_color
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
            let az = (360.0 - az + 90.0).to_radians();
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
                cos_z: zen.cos() as f32,
                sin_z: zen.sin() as f32,
                cos_a: az.cos() as f32,
                sin_a: az.sin() as f32,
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
            let _gpu_memory = control.reserve_bytes(total).map_err(|e| e.to_string())?;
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
                let pipeline = if is_color { &self.color } else { &self.classic };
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
                        .unwrap_or_else(|| "Metal command failed".into()));
                }
                timing.gpu_ns =
                    ((command.GPUEndTime() - command.GPUStartTime()).max(0.0) * 1e9) as u64;
                let readback = Instant::now();
                let (mut tile, memory) =
                    cpu::allocate(window, is_color, control).map_err(|e| e.to_string())?;
                unsafe {
                    match &mut tile.values {
                        TerrainValues::Color(v) => std::ptr::copy_nonoverlapping(
                            buffers[3].contents().as_ptr().cast::<[f32; 4]>(),
                            v.as_mut_ptr(),
                            n,
                        ),
                        TerrainValues::ScalarShade(v) => std::ptr::copy_nonoverlapping(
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
                BudgetedTerrainTile::new(tile, memory).map_err(|e| e.to_string())
            })
        }
    }
}
#[cfg(target_os = "macos")]
pub use native::MetalBackend;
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
        _: &carto_core::terrain::TerrainTile,
        _: carto_core::terrain::GridWindow,
        _: &carto_core::terrain::ProcessingGrid,
        _: &crate::TerrainReadControl,
        _: &mut super::NodeTiming,
    ) -> Result<crate::BudgetedTerrainTile, String> {
        Err("Metal unavailable on this platform".into())
    }
}
