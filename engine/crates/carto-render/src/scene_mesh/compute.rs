//! Development-only Metal preview. Retain pipelines, never source or frame
//! buffers. The caller owns the GPU slot and scratch reservation through
//! both completion fences, conversion to the shared pick map and pool drain.
mod bins;

use super::{RenderError, ResolvedSurface, SceneCamera, SurfaceGrid};
use objc2::{rc::Retained, runtime::ProtocolObject};
use objc2_foundation::NSString;
use objc2_metal::{
    MTLBuffer, MTLCommandBuffer, MTLCommandBufferStatus, MTLCommandEncoder, MTLCommandQueue,
    MTLCompileOptions, MTLComputeCommandEncoder, MTLComputePipelineState,
    MTLCreateSystemDefaultDevice, MTLDevice, MTLLibrary, MTLMathMode, MTLResource,
    MTLResourceOptions, MTLSize,
};
use std::{ptr::NonNull, sync::OnceLock};

type Buffer = Retained<ProtocolObject<dyn MTLBuffer>>;
type Pipeline = Retained<ProtocolObject<dyn MTLComputePipelineState>>;

struct Context {
    device: Retained<ProtocolObject<dyn MTLDevice>>,
    project: Pipeline,
    preview: Pipeline,
}

fn gpu(message: &str) -> RenderError {
    RenderError::Gpu(message.into())
}

fn check(cancelled: &dyn Fn() -> bool) -> Result<(), RenderError> {
    if cancelled() {
        Err(RenderError::Build("Scene preview cancelled.".into()))
    } else {
        Ok(())
    }
}

impl Context {
    fn get() -> Result<&'static Self, RenderError> {
        static CACHE: OnceLock<Context> = OnceLock::new();
        if let Some(context) = CACHE.get() {
            return Ok(context);
        }
        let device =
            MTLCreateSystemDefaultDevice().ok_or_else(|| gpu("No Metal device available"))?;
        let options = MTLCompileOptions::new();
        options.setMathMode(MTLMathMode::Safe);
        let source = NSString::from_str(include_str!("compute/preview.metal"));
        let library = device
            .newLibraryWithSource_options_error(&source, Some(&options))
            .map_err(|e| gpu(&e.to_string()))?;
        let make = |name: &str| {
            let function = library
                .newFunctionWithName(&NSString::from_str(name))
                .ok_or_else(|| gpu("Missing Metal scene kernel"))?;
            device
                .newComputePipelineStateWithFunction_error(&function)
                .map_err(|e| gpu(&e.to_string()))
        };
        let context = Self {
            project: make("projectGrid")?,
            preview: make("preview")?,
            device,
        };
        // Never cache a failure. A later request may retry.
        Ok(CACHE.get_or_init(|| context))
    }

    fn buffer(&self, bytes: usize) -> Result<Buffer, RenderError> {
        let buf = self
            .device
            .newBufferWithLength_options(bytes, MTLResourceOptions::StorageModeShared)
            .ok_or_else(|| gpu("Metal scene buffer allocation failed"))?;
        if MTLResource::allocatedSize(&*buf) > bytes.next_multiple_of(65536) {
            return Err(gpu("Metal scene allocation exceeds the preview budget"));
        }
        Ok(buf)
    }
}

// All arguments are private to this module. Each dispatch uses the argument
// order in preview.metal and a grid exactly matching the destination buffers.
fn dispatch<const N: usize>(
    queue: &ProtocolObject<dyn MTLCommandQueue>,
    pipeline: &Pipeline,
    size: [u32; 2],
    buffers: &[&Buffer],
    params: &[[u32; 4]; N],
    cancelled: &dyn Fn() -> bool,
) -> Result<(), RenderError> {
    check(cancelled)?;
    let commands = queue
        .commandBuffer()
        .ok_or_else(|| gpu("Cannot prepare Metal command"))?;
    let encoder = commands
        .computeCommandEncoder()
        .ok_or_else(|| gpu("Cannot encode Metal preview"))?;
    encoder.setComputePipelineState(pipeline);
    // SAFETY: The two callers pass 3 or 6 live shared buffers at offset
    // zero and a 96 or 16 byte constant. Metal copies the constant now.
    unsafe {
        for (i, buffer) in buffers.iter().enumerate() {
            encoder.setBuffer_offset_atIndex(Some(buffer), 0, i);
        }
        encoder.setBytes_length_atIndex(
            NonNull::from(params).cast(),
            size_of_val(params),
            buffers.len(),
        );
    }
    encoder.dispatchThreads_threadsPerThreadgroup(
        MTLSize {
            width: size[0] as usize,
            height: size[1] as usize,
            depth: 1,
        },
        MTLSize {
            width: 16,
            height: 8,
            depth: 1,
        },
    );
    encoder.endEncoding();
    check(cancelled)?;
    commands.commit();
    commands.waitUntilCompleted();
    check(cancelled)?;
    if commands.status() != MTLCommandBufferStatus::Completed {
        return Err(gpu("Metal terrain computation did not complete"));
    }
    Ok(())
}

// The shader reads (column, original height, row). Absorb the metre
// spacing into the basis and subtract the target in f64. The pivot cancels
// because terrain and target use the same height treatment.
fn matrix(
    grid: SurfaceGrid<'_>,
    camera: SceneCamera,
    width: u32,
    height: u32,
) -> Result<[[f32; 4]; 6], RenderError> {
    let (s, c) = camera.heading_deg.to_radians().sin_cos();
    let (down, forward) = if camera.depression_deg == 90. {
        (1., 0.)
    } else {
        camera.depression_deg.to_radians().sin_cos()
    };
    let k = f64::from(width) / camera.width_m;
    let east = grid.west_m - camera.target_e_m;
    let south = camera.target_n_m - grid.north_m;
    let h = -camera.target_h_m;
    let mut result = [[0.; 4]; 6];
    for (i, [x, y, z, offset]) in [
        [k * c, 0., k * s, f64::from(width) * 0.5],
        [
            -k * s * down,
            -k * camera.exaggeration * forward,
            k * c * down,
            f64::from(height) * 0.5,
        ],
        [s * forward, -camera.exaggeration * down, -c * forward, 0.],
    ]
    .into_iter()
    .enumerate()
    {
        let coefficients = [
            x * grid.step_m,
            y,
            z * grid.step_m,
            offset + x * east + y * h + z * south,
        ];
        for (j, v) in coefficients.into_iter().enumerate() {
            if !v.is_finite() || v.abs() > 1e9 {
                return Err(gpu("Camera exceeds Metal projection precision"));
            }
            let high = v as f32;
            result[i * 2][j] = high;
            result[i * 2 + 1][j] = (v - f64::from(high)) as f32;
        }
    }
    Ok(result)
}

pub(super) fn solve(
    grid: SurfaceGrid<'_>,
    camera: SceneCamera,
    width: u32,
    height: u32,
    cancelled: &dyn Fn() -> bool,
) -> Result<ResolvedSurface, RenderError> {
    check(cancelled)?;
    grid.preview_bytes(width, height)
        .map_err(RenderError::Geometry)?;
    camera.validate().map_err(RenderError::Geometry)?;
    objc2::rc::autoreleasepool(|_| {
        let ctx = Context::get()?;
        check(cancelled)?;
        let queue = ctx
            .device
            .newCommandQueue()
            .ok_or_else(|| gpu("Cannot allocate Metal preview queue"))?;
        let n = grid.elevations_m.len();
        let heights = ctx.buffer(n * 4)?;
        // SAFETY: Newly allocated shared storage holds exactly n f32s.
        // Missing values are never referenced by a face.
        unsafe {
            let out = heights.contents().as_ptr().cast::<f32>();
            for (i, h) in grid.elevations_m.iter().enumerate() {
                out.add(i).write(h.unwrap_or_default());
            }
        }
        let film = ctx.buffer(n * 16)?;
        let low = ctx.buffer(n * 8)?;
        let transform = matrix(grid, camera, width, height)?;
        dispatch(
            &queue,
            &ctx.project,
            [grid.width, grid.height],
            &[&heights, &film, &low],
            &transform.map(|row| row.map(f32::to_bits)),
            cancelled,
        )?;
        // SAFETY: The successful fence completed one float4 write for every
        // grid point. The following pass only reads film.
        let vertices =
            unsafe { std::slice::from_raw_parts(film.contents().as_ptr().cast::<[f32; 4]>(), n) };
        if vertices
            .iter()
            .any(|p| !(p[0].abs() <= 65536. && p[1].abs() <= 65536. && p[2].abs() <= 131072.))
        {
            return Err(gpu("Terrain exceeds Metal projection precision"));
        }
        let faces = bins::build(grid, vertices, width, height, cancelled)?;
        let bins = ctx.buffer(faces.words.len() * 4)?;
        let colors = grid.colors(cancelled).map_err(RenderError::Geometry)?;
        let input = ctx.buffer(colors.len())?;
        // SAFETY: Both fresh shared buffers have precisely the indicated
        // byte counts and are not submitted until the copies finish.
        unsafe {
            std::ptr::copy_nonoverlapping(
                faces.words.as_ptr(),
                bins.contents().as_ptr().cast(),
                faces.words.len(),
            );
            std::ptr::copy_nonoverlapping(
                colors.as_ptr(),
                input.contents().as_ptr().cast(),
                colors.len(),
            );
        }
        let count = (width * height) as usize;
        let hits = ctx.buffer(count * 8)?;
        let output = ctx.buffer(count * 4)?;
        let params = [grid.width, faces.columns, width, 0u32];
        dispatch(
            &queue,
            &ctx.preview,
            [width, height],
            &[&film, &low, &bins, &input, &hits, &output],
            &[params],
            cancelled,
        )?;
        // SAFETY: preview writes a uint2 and uchar4 for every pixel,
        // including gaps, and both completed buffers remain live here.
        let (pairs, rgba) = unsafe {
            (
                std::slice::from_raw_parts(hits.contents().as_ptr().cast::<[u32; 2]>(), count),
                std::slice::from_raw_parts(output.contents().as_ptr().cast::<u8>(), count * 4)
                    .to_vec(),
            )
        };
        let picks = pairs
            .iter()
            .map(|&[id, bits]| (id, f64::from(f32::from_bits(bits))));
        ResolvedSurface::from_preview(
            camera,
            width,
            height,
            faces.triangles,
            rgba,
            picks,
            cancelled,
        )
        .map_err(RenderError::Gpu)
    })
}
