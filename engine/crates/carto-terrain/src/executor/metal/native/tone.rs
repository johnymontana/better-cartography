use super::*;
use crate::gaussian::{GaussianKernelV1, GaussianSupportV1};

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Window {
    width: u32,
    height: u32,
    ox: i32,
    oy: i32,
}
#[repr(C)]
#[derive(Default)]
struct ToneParams {
    mode: u32,
    first: u32,
    count: u32,
    radius: u32,
    inputs: [Window; 3],
    width: u32,
    height: u32,
    table_count: u32,
    flags: u32,
    edges: [i32; 4],
    args: [f32; 16],
}
const _: () = assert!(size_of::<ToneParams>() == 160);
type Buffer = Retained<ProtocolObject<dyn MTLBuffer>>;
const MAX_CELLS: usize = 1024 * 1024;
const MAX_CONTRIBUTIONS: usize = 8 * 1024 * 1024;

// Split endpoints retain the distinction between a persisted f64 breakpoint
// and the nearest f32 sample. In particular .2f32 is above .2f64: Levels with
// gamma=10 must not turn that positive distance into zero.
fn split(value: f64) -> Result<[f32; 2], ExecutionError> {
    let hi = value as f32;
    let residual = value - f64::from(hi);
    let lo = residual as f32;
    if !value.is_finite()
        || value.abs() > 1e30
        || (value != 0.0 && !hi.is_normal())
        || (residual != 0.0 && !lo.is_normal())
    {
        return Err("tone endpoint exceeds admitted split-float Metal precision range".into());
    }
    Ok([hi, lo])
}
// Known nonzero output parameters must not be silently flushed to zero.
// Clamp[1e-38,1e-38] followed by gamma10 previously produced0 on Metal versus
// 0.00015848932 on CPU. Canonical ancestor cones also protect values produced
// by intermediate arithmetic before another sensitive transfer consumes them.
fn parameter(value: f64) -> Result<f32, ExecutionError> {
    let result = value as f32;
    if !result.is_finite() || (value != 0.0 && !result.is_normal()) {
        return Err("tone parameter requires CPU to preserve subnormal precision".into());
    }
    Ok(result)
}
fn reciprocal(low: f64, high: f64) -> Result<f32, ExecutionError> {
    let inverse = (1.0 / (high - low)) as f32;
    if !inverse.is_normal() || !(1e-30..=1e30).contains(&inverse) {
        return Err("tone interval exceeds admitted Metal precision range".into());
    }
    Ok(inverse)
}
fn range_params(args: &mut [f32; 16], range: [f64; 2]) -> Result<(), ExecutionError> {
    args[..2].copy_from_slice(&split(range[0])?);
    args[2..4].copy_from_slice(&split(range[1])?);
    args[4] = reciprocal(range[0], range[1])?;
    Ok(())
}
fn view(input: GridWindow, output: GridWindow) -> Result<Window, ExecutionError> {
    let offset = |a: i64, b: i64| {
        a.checked_sub(b)
            .and_then(|v| i32::try_from(v).ok())
            .ok_or_else(|| ExecutionError::Backend("tone local coordinate overflow".into()))
    };
    Ok(Window {
        width: input.width,
        height: input.height,
        ox: offset(output.x, input.x)?,
        oy: offset(output.y, input.y)?,
    })
}
fn parameters(window: GridWindow, grid: &ProcessingGrid) -> ToneParams {
    // Only a radius <=256 is inspected; clipping farther-away domain edges
    // avoids imposing an i32 limit on an otherwise valid absolute grid origin.
    let bound = |v: i128| v.clamp(-1024, i128::from(i32::MAX)) as i64;
    let right =
        bound(i128::from(grid.width) - i128::from(window.x)).min(i64::from(window.width) + 1024);
    let bottom =
        bound(i128::from(grid.height) - i128::from(window.y)).min(i64::from(window.height) + 1024);
    ToneParams {
        width: window.width,
        height: window.height,
        edges: [
            bound(-i128::from(window.x)) as i32,
            bound(-i128::from(window.y)) as i32,
            right as i32,
            bottom as i32,
        ],
        ..Default::default()
    }
}
fn cells(window: GridWindow) -> Result<usize, ExecutionError> {
    let n = window.checked_cells().ok_or("invalid Metal tone window")?;
    // Indices are signed in the shader; prohibit overflow before allocating.
    if n > i32::MAX as usize || window.width > i32::MAX as u32 {
        return Err("Metal tone window exceeds local index range".into());
    }
    Ok(n)
}
fn validate_samples(
    input: &TerrainTile,
    control: &TerrainReadControl,
) -> Result<(), ExecutionError> {
    // This admission is only a cheap numeric-domain check. It does not execute
    // the transfer function on CPU or hide work from GPU stage measurements.
    let admitted = |v: f32| v == 0.0 || (v.is_normal() && v.abs() <= 1e30);
    for i in 0..input.valid.len() {
        if i.is_multiple_of(65536) {
            control.check_cancelled()?;
        }
        if !input.valid[i] {
            continue;
        }
        let valid = match &input.values {
            TerrainValues::ScalarShade(v)
            | TerrainValues::Elevation(v)
            | TerrainValues::Mask(v) => admitted(v[i]),
            TerrainValues::Color(v) => v[i].iter().copied().all(admitted),
            _ => false,
        };
        if !valid {
            return Err(
                "tone samples exceed admitted Metal precision range; use CPU for subnormal values"
                    .into(),
            );
        }
    }
    Ok(())
}
fn append_tile(
    lengths: &mut Vec<usize>,
    count: usize,
    color: bool,
) -> Result<[usize; 3], ExecutionError> {
    let first = lengths.len();
    lengths.extend([
        count
            .checked_mul(if color { 16 } else { 4 })
            .ok_or("tone buffer length overflow")?,
        count,
        count,
    ]);
    Ok([first, first + 1, first + 2])
}

impl MetalBackend {
    pub(super) fn execute_tone(
        &mut self,
        op: &TerrainOperation,
        inputs: &[&TerrainTile],
        window: GridWindow,
        grid: &ProcessingGrid,
        control: &TerrainReadControl,
        timing: &mut NodeTiming,
    ) -> Result<BudgetedTerrainTile, ExecutionError> {
        control.check_cancelled()?;
        let n = cells(window)?;
        if n > MAX_CELLS {
            return Err("GPU batch exceeds 1M-cell dispatch cap".into());
        }
        let mut params = parameters(window, grid);
        let mut gaussian = None;
        let mut middle = None;
        let color = matches!(op, TerrainOperation::BlendV1 { .. });
        let expected_inputs = match op {
            TerrainOperation::AerialPerspectiveV1 {
                range_m,
                strength,
                brightness,
                ..
            } => {
                params.mode = 0;
                range_params(&mut params.args, *range_m)?;
                params.args[5] = parameter(*strength)?;
                params.args[6] = parameter(*brightness)?;
                2
            }
            TerrainOperation::CurveV1 { points, .. } => {
                params.mode = 1;
                params.table_count =
                    u32::try_from(points.len()).map_err(|_| "too many curve points")?;
                for (i, point) in points.iter().enumerate() {
                    control.check_cancelled()?;
                    split(point[0])?;
                    parameter(point[1])?;
                    if let Some(next) = points.get(i + 1) {
                        reciprocal(point[0], next[0])?;
                    }
                }
                1
            }
            TerrainOperation::LevelsV1 {
                input_range,
                gamma,
                output_range,
                ..
            } => {
                params.mode = 2;
                range_params(&mut params.args, *input_range)?;
                params.args[5] = (1.0 / gamma) as f32;
                params.args[6] = parameter(output_range[0])?;
                params.args[7] = parameter(output_range[1])?;
                1
            }
            TerrainOperation::ClampShadeV1 { range, .. } => {
                params.mode = 3;
                params.args[0] = parameter(range[0])?;
                params.args[1] = parameter(range[1])?;
                1
            }
            TerrainOperation::BlurShadeV1 {
                sigma_m,
                truncate_sigma,
                ..
            }
            | TerrainOperation::UnsharpShadeV1 {
                sigma_m,
                truncate_sigma,
                ..
            } => {
                let support =
                    GaussianSupportV1::resolve(*sigma_m, *truncate_sigma, grid.resolution_m)?;
                params.radius = support.radius_cells();
                let radius = i64::from(params.radius);
                let top = (window.y - radius).max(0);
                let bottom = (window.y + i64::from(window.height) + radius).min(grid.height as i64);
                let height =
                    u32::try_from(bottom - top).map_err(|_| "invalid blur intermediate window")?;
                middle = Some(GridWindow {
                    x: window.x,
                    y: top,
                    width: window.width,
                    height,
                });
                gaussian = Some(GaussianKernelV1::new(support, control)?);
                params.mode = 5;
                if let TerrainOperation::UnsharpShadeV1 { amount, .. } = op {
                    params.flags = 1;
                    params.args[0] = parameter(*amount)?;
                }
                1
            }
            TerrainOperation::BlendV1 {
                mask,
                mode,
                opacity,
                ..
            } => {
                if *opacity > 0.0 && *opacity < 1e-200 {
                    return Err(
                        "blend opacity exceeds admitted Metal provenance precision range".into(),
                    );
                }
                params.mode = match mode {
                    TerrainBlend::Normal => 0,
                    TerrainBlend::Multiply => 1,
                    TerrainBlend::Screen => 2,
                    TerrainBlend::Overlay => 3,
                };
                params.args[0] = *opacity as f32;
                params.flags = u32::from(mask.is_some())
                    | (u32::from(*opacity > 0.0) << 1)
                    | (u32::from(*opacity == 1.0) << 2);
                if mask.is_some() { 3 } else { 2 }
            }
            _ => return Err("unsupported Metal tone operation".into()),
        };
        if inputs.len() != expected_inputs {
            return Err("invalid Metal tone input count".into());
        }
        for (i, input) in inputs.iter().enumerate() {
            let expected = if color && i < 2 {
                TerrainValueType::Color
            } else if color {
                TerrainValueType::Mask
            } else if matches!(op, TerrainOperation::AerialPerspectiveV1 { .. }) && i == 1 {
                TerrainValueType::Elevation
            } else {
                TerrainValueType::ScalarShade
            };
            let actual = match &input.values {
                TerrainValues::Color(_) => TerrainValueType::Color,
                TerrainValues::Mask(_) => TerrainValueType::Mask,
                TerrainValues::Elevation(_) => TerrainValueType::Elevation,
                TerrainValues::ScalarShade(_) => TerrainValueType::ScalarShade,
                _ => return Err("invalid Metal tone input type".into()),
            };
            if actual != expected {
                return Err("invalid Metal tone input type".into());
            }
            validate_samples(input, control)?;
            params.inputs[i] = view(input.window, window)?;
        }
        let mut lengths = Vec::with_capacity(16);
        let mut input_buffers = [[0usize; 3]; 3];
        for (i, input) in inputs.iter().enumerate() {
            input_buffers[i] = append_tile(&mut lengths, cells(input.window)?, color && i < 2)?;
        }
        // Unused bindings alias a real input. The shader never dereferences them.
        for i in inputs.len()..3 {
            input_buffers[i] = input_buffers[0];
        }
        let output_buffers = append_tile(&mut lengths, n, color)?;
        let middle_buffers = if let Some(w) = middle {
            Some(append_tile(&mut lengths, cells(w)?, false)?)
        } else {
            None
        };
        let table_buffer = lengths.len();
        let table_length = if let TerrainOperation::CurveV1 { points, .. } = op {
            points
                .len()
                .checked_mul(16)
                .ok_or("curve table length overflow")?
        } else if let Some(kernel) = &gaussian {
            kernel.weights().len() * 4
        } else {
            16
        };
        lengths.push(table_length);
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
            .ok_or("tone native allocation overflow")?;
        let _native_memory = control.reserve_bytes(total)?;
        objc2::rc::autoreleasepool(|_| {
            let mut buffers = Vec::with_capacity(lengths.len());
            for (&len, &bound) in lengths.iter().zip(&bounds) {
                control.check_cancelled()?;
                let buffer = self
                    .device
                    .newBufferWithLength_options(len, options)
                    .ok_or("tone GPU buffer allocation failed")?;
                if MTLResource::allocatedSize(&*buffer) > bound {
                    return Err("tone native allocation exceeded admitted bound".into());
                }
                buffers.push(buffer);
                if self.allocation_failure {
                    return Err("injected GPU allocation failure after first tone buffer".into());
                }
            }
            let upload = Instant::now();
            for (input, indices) in inputs.iter().zip(input_buffers) {
                let count = cells(input.window)?;
                unsafe {
                    let target = buffers[indices[0]].contents().as_ptr();
                    match &input.values {
                        TerrainValues::Color(v) => std::ptr::copy_nonoverlapping(
                            v.as_ptr(),
                            target.cast::<[f32; 4]>(),
                            count,
                        ),
                        TerrainValues::ScalarShade(v)
                        | TerrainValues::Elevation(v)
                        | TerrainValues::Mask(v) => {
                            std::ptr::copy_nonoverlapping(v.as_ptr(), target.cast::<f32>(), count)
                        }
                        _ => unreachable!(),
                    }
                    let valid = buffers[indices[1]].contents().as_ptr().cast::<u8>();
                    let filled = buffers[indices[2]].contents().as_ptr().cast::<u8>();
                    for i in 0..count {
                        if i.is_multiple_of(65536) {
                            control.check_cancelled()?;
                        }
                        *valid.add(i) = u8::from(input.valid[i]);
                        *filled.add(i) = u8::from(input.filled[i]);
                    }
                }
            }
            unsafe {
                if let TerrainOperation::CurveV1 { points, .. } = op {
                    let table = buffers[table_buffer].contents().as_ptr().cast::<[f32; 4]>();
                    for (i, point) in points.iter().enumerate() {
                        let endpoint = split(point[0])?;
                        let inverse = if let Some(next) = points.get(i + 1) {
                            reciprocal(point[0], next[0])?
                        } else {
                            0.0
                        };
                        *table.add(i) = [endpoint[0], endpoint[1], point[1] as f32, inverse];
                    }
                } else if let Some(kernel) = &gaussian {
                    let table = buffers[table_buffer].contents().as_ptr().cast::<f32>();
                    for (i, &weight) in kernel.weights().iter().enumerate() {
                        *table.add(i) = weight as f32;
                    }
                }
            }
            timing.upload_ns += ns(upload);
            if let (Some(middle), Some(indices)) = (middle, middle_buffers) {
                let mut horizontal = parameters(middle, grid);
                horizontal.mode = 4;
                horizontal.radius = params.radius;
                horizontal.inputs[0] = view(inputs[0].window, middle)?;
                self.dispatch_tone(
                    &buffers,
                    input_buffers,
                    indices,
                    table_buffer,
                    &mut horizontal,
                    false,
                    control,
                    timing,
                )?;
                params.inputs[0] = view(middle, window)?;
                params.inputs[1] = view(inputs[0].window, window)?;
                self.dispatch_tone(
                    &buffers,
                    [indices, input_buffers[0], input_buffers[0]],
                    output_buffers,
                    table_buffer,
                    &mut params,
                    false,
                    control,
                    timing,
                )?;
            } else {
                self.dispatch_tone(
                    &buffers,
                    input_buffers,
                    output_buffers,
                    table_buffer,
                    &mut params,
                    color,
                    control,
                    timing,
                )?;
            }
            let readback = Instant::now();
            let (mut tile, lease) = cpu::allocate(window, color, control)?;
            unsafe {
                let source = buffers[output_buffers[0]].contents().as_ptr();
                match &mut tile.values {
                    TerrainValues::Color(v) => {
                        std::ptr::copy_nonoverlapping(source.cast::<[f32; 4]>(), v.as_mut_ptr(), n)
                    }
                    TerrainValues::ScalarShade(v) => {
                        std::ptr::copy_nonoverlapping(source.cast::<f32>(), v.as_mut_ptr(), n)
                    }
                    _ => unreachable!(),
                }
                let valid = buffers[output_buffers[1]].contents().as_ptr().cast::<u8>();
                let filled = buffers[output_buffers[2]].contents().as_ptr().cast::<u8>();
                for i in 0..n {
                    tile.valid[i] = *valid.add(i) != 0;
                    tile.filled[i] = *filled.add(i) != 0;
                }
            }
            timing.readback_ns += ns(readback);
            timing.backend = ActualBackend::Metal;
            control.check_cancelled()?;
            BudgetedTerrainTile::new(tile, lease).map_err(Into::into)
        })
    }

    #[allow(clippy::too_many_arguments)] // Fixed, bounded buffer bindings mirror the shader ABI.
    fn dispatch_tone(
        &self,
        buffers: &[Buffer],
        inputs: [[usize; 3]; 3],
        output: [usize; 3],
        table: usize,
        params: &mut ToneParams,
        color: bool,
        control: &TerrainReadControl,
        timing: &mut NodeTiming,
    ) -> Result<(), ExecutionError> {
        let count = (params.width as usize)
            .checked_mul(params.height as usize)
            .ok_or("tone dispatch overflow")?;
        let contributions = if !color && matches!(params.mode, 4 | 5) {
            2 * params.radius as usize + 1
        } else {
            1
        };
        let batch = MAX_CELLS.min(MAX_CONTRIBUTIONS / contributions).max(1);
        let pipeline = if color {
            &self.tone_blend
        } else {
            &self.tone_scalar
        };
        for first in (0..count).step_by(batch) {
            control.check_cancelled()?;
            params.first = u32::try_from(first).map_err(|_| "tone dispatch index overflow")?;
            params.count = u32::try_from(batch.min(count - first))
                .map_err(|_| "tone dispatch count overflow")?;
            objc2::rc::autoreleasepool(|_| -> Result<(), ExecutionError> {
                let command = self
                    .queue
                    .commandBuffer()
                    .ok_or("tone command allocation failed")?;
                let encoder = command
                    .computeCommandEncoder()
                    .ok_or("tone encoder allocation failed")?;
                encoder.setComputePipelineState(pipeline);
                unsafe {
                    for (slot, index) in inputs
                        .into_iter()
                        .flatten()
                        .chain(output)
                        .chain([table])
                        .enumerate()
                    {
                        encoder.setBuffer_offset_atIndex(Some(&buffers[index]), 0, slot);
                    }
                    encoder.setBytes_length_atIndex(
                        NonNull::from(&*params).cast(),
                        size_of::<ToneParams>(),
                        13,
                    );
                }
                let group = pipeline
                    .threadExecutionWidth()
                    .min(pipeline.maxTotalThreadsPerThreadgroup());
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
                    return Err("injected failure after tone Metal command completion".into());
                }
                if command.status() != MTLCommandBufferStatus::Completed {
                    return Err(command
                        .error()
                        .map(|e| e.to_string())
                        .unwrap_or_else(|| "tone Metal command failed".into())
                        .into());
                }
                timing.gpu_ns +=
                    ((command.GPUEndTime() - command.GPUStartTime()).max(0.0) * 1e9) as u64;
                Ok(())
            })?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::executor::tone_cpu;
    use carto_core::Crs;

    fn backend() -> Option<MetalBackend> {
        match MetalBackend::new() {
            Ok(gpu) => Some(gpu),
            Err(error) => {
                assert!(
                    std::env::var_os("CARTO_REQUIRE_GPU").is_none_or(|v| v != "1"),
                    "Metal required: {error}"
                );
                eprintln!("skipped native tone regression: {error}");
                None
            }
        }
    }
    fn grid(width: u32, height: u32) -> ProcessingGrid {
        ProcessingGrid {
            crs: Crs::Epsg { code: 2056 },
            origin: [0., height as f64],
            resolution_m: 1.,
            width: width.into(),
            height: height.into(),
        }
    }
    fn timing() -> NodeTiming {
        NodeTiming {
            node: "direct-tone".into(),
            backend: ActualBackend::Cpu,
            fallback: None,
            wall_ns: 0,
            cpu_ns: 0,
            upload_ns: 0,
            gpu_ns: 0,
            readback_ns: 0,
            output_bytes: 0,
        }
    }
    fn check(
        gpu: &mut MetalBackend,
        op: &TerrainOperation,
        inputs: &[&TerrainTile],
        grid: &ProcessingGrid,
    ) -> BudgetedTerrainTile {
        let window = inputs[0].window;
        let cpu_control = TerrainReadControl::new(32 * 1024 * 1024).unwrap();
        let expected = tone_cpu::execute(op, inputs, window, grid, &cpu_control).unwrap();
        let control = TerrainReadControl::new(32 * 1024 * 1024).unwrap();
        let mut timing = timing();
        let result = gpu
            .execute_tone(op, inputs, window, grid, &control, &mut timing)
            .unwrap();
        assert_eq!(timing.backend, ActualBackend::Metal);
        assert_eq!(result.valid, expected.valid);
        assert_eq!(result.filled, expected.filled);
        match (&result.values, &expected.values) {
            (TerrainValues::ScalarShade(actual), TerrainValues::ScalarShade(expected)) => {
                for (i, (&actual, &expected)) in actual.iter().zip(expected).enumerate() {
                    if result.valid[i] {
                        assert!(
                            (actual - expected).abs() <= 1e-4,
                            "pixel {i}: {actual} != {expected}"
                        );
                    }
                }
            }
            (TerrainValues::Color(actual), TerrainValues::Color(expected)) => {
                for (i, (actual, expected)) in actual.iter().zip(expected).enumerate() {
                    if result.valid[i] {
                        for (&a, &e) in actual.iter().zip(expected) {
                            assert!(
                                (a - e).abs() <= 1e-4,
                                "pixel {i}: {actual:?} != {expected:?}"
                            );
                        }
                        assert!(actual[..3].iter().all(|&v| v >= 0. && v <= actual[3]));
                    }
                }
            }
            _ => panic!("unexpected tone output"),
        }
        assert_eq!(control.used_bytes(), result.reserved_bytes());
        result
    }
    #[test]
    fn native_tone_split_breakpoints_preserve_levels_gamma_and_curve_side() {
        let Some(mut gpu) = backend() else { return };
        let window = GridWindow {
            x: 0,
            y: 0,
            width: 4,
            height: 1,
        };
        let input = TerrainTile {
            window,
            values: TerrainValues::ScalarShade(vec![
                0.2f32,
                f32::from_bits(0.2f32.to_bits() - 1),
                f32::from_bits(0.2f32.to_bits() + 1),
                0.8,
            ]),
            valid: vec![true; 4],
            filled: vec![false, true, false, false],
        };
        let levels = TerrainOperation::LevelsV1 {
            shade: TerrainInput::OriginalElevation,
            input_range: [0.2, 0.8],
            gamma: 10.,
            output_range: [0., 1.],
        };
        let result = check(&mut gpu, &levels, &[&input], &grid(4, 1));
        let TerrainValues::ScalarShade(values) = &result.values else {
            panic!()
        };
        assert!(values[0] > 0.1, "f64 threshold collapsed onto f32 sample");
        assert_eq!(values[1], 0.);
        let curve = TerrainOperation::CurveV1 {
            shade: TerrainInput::OriginalElevation,
            points: vec![[0., 0.], [0.2, 0.], [0.2 + 1e-8, 1.], [1., 1.]],
        };
        let result = check(&mut gpu, &curve, &[&input], &grid(4, 1));
        let TerrainValues::ScalarShade(values) = &result.values else {
            panic!()
        };
        assert!((values[0] - 0.29802322).abs() <= 1e-6);
        assert_eq!(values[1], 0.);
        assert_eq!(values[2], 1.);
    }
    #[test]
    fn native_tone_blend_alpha_masks_union_and_filled_match_cpu() {
        let Some(mut gpu) = backend() else { return };
        let window = GridWindow {
            x: 0,
            y: 0,
            width: 8,
            height: 1,
        };
        let bottom = TerrainTile {
            window,
            values: TerrainValues::Color(vec![
                [0.1, 0.2, 0.3, 0.5],
                [0., 0., 0., 0.],
                [0.2, 0.3, 0.4, 1.],
                [f32::NAN; 4],
                [0.1, 0.2, 0.3, 0.5],
                [f32::NAN; 4],
                [0.2, 0.3, 0.4, 1.],
                [0.2, 0.3, 0.4, 1.],
            ]),
            valid: vec![true, true, true, false, true, false, true, true],
            filled: vec![true, false, true, false, true, false, true, true],
        };
        let top = TerrainTile {
            window,
            values: TerrainValues::Color(vec![
                [0.2, 0.1, 0.05, 0.4],
                [0., 0., 0., 0.],
                [f32::NAN; 4],
                [0.1, 0.2, 0.3, 0.5],
                [0.1, 0.2, 0.3, 0.5],
                [f32::NAN; 4],
                [0.5, 0.6, 0.7, 1.],
                [0.5, 0.6, 0.7, 1.],
            ]),
            valid: vec![true, true, false, true, true, false, true, true],
            filled: vec![false, true, false, true, false, false, false, false],
        };
        let mask = TerrainTile {
            window,
            values: TerrainValues::Mask(vec![0.5, 0., 1., 0.5, f32::NAN, 1., 1., 0.25]),
            valid: vec![true, true, true, true, false, true, true, true],
            filled: vec![true, false, false, false, false, false, false, true],
        };
        for mode in [
            TerrainBlend::Normal,
            TerrainBlend::Multiply,
            TerrainBlend::Screen,
            TerrainBlend::Overlay,
        ] {
            for opacity in [0., 0.6, 1. - 1e-10, 1.] {
                for with_mask in [false, true] {
                    let op = TerrainOperation::BlendV1 {
                        bottom: TerrainInput::OriginalElevation,
                        top: TerrainInput::OriginalElevation,
                        mask: with_mask.then_some(TerrainInput::OriginalElevation),
                        mode,
                        opacity,
                    };
                    let inputs = if with_mask {
                        vec![&bottom, &top, &mask]
                    } else {
                        vec![&bottom, &top]
                    };
                    let result = check(&mut gpu, &op, &inputs, &grid(8, 1));
                    assert!(result.valid[1], "transparent valid coverage remains valid");
                    assert!(!result.valid[5], "invalid payload must remain invalid");
                    if with_mask {
                        assert!(result.valid[4], "invalid mask preserves bottom");
                    }
                    if opacity == 1. {
                        assert_eq!(result.filled[6], mode != TerrainBlend::Normal);
                    }
                    if opacity == 1. - 1e-10 {
                        assert!(
                            result.filled[6],
                            "near-one f64 opacity still exposes bottom provenance"
                        );
                    }
                }
            }
        }
    }
    #[test]
    fn native_tone_failure_paths_release_budgets_after_completion() {
        let Some(mut gpu) = backend() else { return };
        let window = GridWindow {
            x: 0,
            y: 0,
            width: 9,
            height: 9,
        };
        let input = TerrainTile {
            window,
            values: TerrainValues::ScalarShade(vec![0.4; 81]),
            valid: vec![true; 81],
            filled: vec![false; 81],
        };
        let op = TerrainOperation::UnsharpShadeV1 {
            shade: TerrainInput::OriginalElevation,
            sigma_m: 1.,
            truncate_sigma: 2.,
            amount: 2.,
        };
        for failure in 0..3 {
            let control = TerrainReadControl::new(32 * 1024 * 1024).unwrap();
            gpu.inject_allocation_failure(failure == 0);
            gpu.inject_command_failure(failure == 1);
            gpu.inject_cancellation_after_submit(failure == 2);
            assert!(
                gpu.execute_tone(&op, &[&input], window, &grid(9, 9), &control, &mut timing())
                    .is_err()
            );
            assert_eq!(
                control.used_bytes(),
                0,
                "leaked tone lease after failure {failure}"
            );
        }
        gpu.inject_allocation_failure(false);
        gpu.inject_command_failure(false);
        gpu.inject_cancellation_after_submit(false);
        let control = TerrainReadControl::new(128).unwrap();
        assert!(matches!(
            gpu.execute_tone(&op, &[&input], window, &grid(9, 9), &control, &mut timing()),
            Err(ExecutionError::Terrain(
                crate::TerrainReadError::BudgetExceeded { .. }
            ))
        ));
        assert_eq!(control.used_bytes(), 0);
        check(&mut gpu, &op, &[&input], &grid(9, 9));
    }
    #[test]
    fn native_tone_explicit_subnormal_output_parameters_refuse_without_allocating() {
        let Some(mut gpu) = backend() else { return };
        let window = GridWindow {
            x: 0,
            y: 0,
            width: 1,
            height: 1,
        };
        let shade = TerrainInput::OriginalElevation;
        let input = TerrainTile {
            window,
            values: TerrainValues::ScalarShade(vec![0.4]),
            valid: vec![true],
            filled: vec![false],
        };
        for op in [
            TerrainOperation::ClampShadeV1 {
                shade,
                range: [1e-38, 1e-38],
            },
            TerrainOperation::LevelsV1 {
                shade,
                input_range: [0., 1.],
                gamma: 1.,
                output_range: [1e-38, 1e-38],
            },
            TerrainOperation::CurveV1 {
                shade,
                points: vec![[0., 1e-38], [1., 1.]],
            },
        ] {
            let control = TerrainReadControl::new(32 * 1024 * 1024).unwrap();
            let error = gpu
                .execute_tone(&op, &[&input], window, &grid(1, 1), &control, &mut timing())
                .err()
                .unwrap();
            assert!(
                matches!(error, ExecutionError::Backend(reason) if reason.contains("subnormal"))
            );
            assert_eq!(control.used_bytes(), 0);
        }
    }

    #[test]
    fn native_tone_aerial_clamp_and_blur_use_canonical_inputs_and_strict_masks() {
        let Some(mut gpu) = backend() else { return };
        let window = GridWindow {
            x: 0,
            y: 0,
            width: 9,
            height: 9,
        };
        let shade = TerrainInput::OriginalElevation;
        let mut input = TerrainTile {
            window,
            values: TerrainValues::ScalarShade((0..81).map(|i| (i % 11) as f32 / 10.).collect()),
            valid: vec![true; 81],
            filled: vec![false; 81],
        };
        input.filled[40] = true;
        input.valid[19] = false;
        let mut elevation = TerrainTile {
            window,
            values: TerrainValues::Elevation((0..81).map(|i| (i as f32 - 40.) * 10.).collect()),
            valid: vec![true; 81],
            filled: vec![false; 81],
        };
        elevation.valid[20] = false;
        elevation.filled[22] = true;
        let result = check(
            &mut gpu,
            &TerrainOperation::AerialPerspectiveV1 {
                shade,
                elevation: shade,
                range_m: [-200., 200.],
                strength: 0.65,
                brightness: 0.85,
            },
            &[&input, &elevation],
            &grid(9, 9),
        );
        assert!(!result.valid[19] && !result.valid[20]);
        assert!(
            result.valid[40] && result.filled[40],
            "zero elevation remains valid"
        );
        assert!(result.filled[22]);
        check(
            &mut gpu,
            &TerrainOperation::ClampShadeV1 {
                shade,
                range: [0.2, 0.7],
            },
            &[&input],
            &grid(9, 9),
        );
        let result = check(
            &mut gpu,
            &TerrainOperation::BlurShadeV1 {
                shade,
                sigma_m: 0.5,
                truncate_sigma: 2.,
            },
            &[&input],
            &grid(9, 9),
        );
        assert!(!result.valid[0]);
        assert!(!result.valid[19] && !result.valid[20]);
        assert!(result.valid[40] && result.filled[40]);
    }

    struct Plane {
        grid: ProcessingGrid,
        east: f64,
        south: f64,
        reads: usize,
    }
    impl crate::ElevationProvider for Plane {
        fn grid(&self) -> &ProcessingGrid {
            &self.grid
        }
        fn read(
            &mut self,
            window: GridWindow,
            control: &TerrainReadControl,
        ) -> Result<BudgetedTerrainTile, crate::TerrainReadError> {
            self.reads += 1;
            let n = window.checked_cells().unwrap();
            let lease = control.reserve_bytes(n as u64 * 6)?;
            let mut values = Vec::with_capacity(n);
            for row in 0..window.height {
                for column in 0..window.width {
                    values.push(
                        ((window.x + i64::from(column)) as f64 * self.east
                            + (window.y + i64::from(row)) as f64 * self.south)
                            as f32,
                    );
                }
            }
            BudgetedTerrainTile::new(
                TerrainTile {
                    window,
                    values: TerrainValues::Elevation(values),
                    valid: vec![true; n],
                    filled: vec![false; n],
                },
                lease,
            )
        }
    }
    fn transfer_graph(azimuth: f64, lower: f64, clamp: bool) -> TerrainPipeline {
        let id = |i: u8| TerrainNodeId(format!("00000000-0000-0000-0000-{i:012}").parse().unwrap());
        let reference = |i| TerrainInput::Node { id: id(i) };
        let mut nodes = vec![TerrainNode {
            id: id(1),
            enabled: true,
            bypass: None,
            operation: TerrainOperation::Classic {
                elevation: TerrainInput::OriginalElevation,
                algorithm: ClassicAlgorithm::HornLambertV1,
                azimuth_deg: azimuth,
                altitude_deg: 45.,
                z_factor: 1.,
            },
        }];
        let input = if clamp {
            nodes.push(TerrainNode {
                id: id(2),
                enabled: true,
                bypass: None,
                operation: TerrainOperation::ClampShadeV1 {
                    shade: reference(1),
                    range: [1e-38, 1e-38],
                },
            });
            reference(2)
        } else {
            reference(1)
        };
        nodes.push(TerrainNode {
            id: id(3),
            enabled: true,
            bypass: None,
            operation: TerrainOperation::LevelsV1 {
                shade: input,
                input_range: [lower, 1.],
                gamma: 10.,
                output_range: [0., 1.],
            },
        });
        TerrainPipeline {
            version: 1,
            nodes,
            output: reference(3),
        }
    }
    #[test]
    fn native_tone_full_graph_gamma_threshold_does_not_amplify_upstream_roundoff() {
        use crate::executor::{Backend, CompiledTerrainPlan, TerrainExecutor};
        let mut strict = TerrainExecutor::new(Backend::RequireMetal, 0);
        let mut gpu = TerrainExecutor::new(Backend::Auto, 0);
        if !gpu.metal_available() {
            assert!(std::env::var_os("CARTO_REQUIRE_GPU").is_none_or(|v| v != "1"));
            return;
        }
        let control = TerrainReadControl::new(32 * 1024 * 1024).unwrap();
        let mut cpu_engine = TerrainExecutor::new(Backend::Cpu, 0);
        let window = GridWindow {
            x: 1,
            y: 1,
            width: 1,
            height: 1,
        };
        for (east, south) in [(0.2, 0.3), (1.2345, -0.4321), (0.1, -1.2)] {
            let mut source = Plane {
                grid: grid(3, 3),
                east,
                south,
                reads: 0,
            };
            for azimuth in [5., 37., 77., 135., 215., 315.] {
                let mut base = transfer_graph(azimuth, 0., false);
                base.nodes.pop();
                base.output = TerrainInput::Node {
                    id: base.nodes[0].id,
                };
                let base_plan = CompiledTerrainPlan::procedural(
                    &base,
                    &source.grid,
                    TerrainQuality::Final,
                    "threshold-plane",
                )
                .unwrap();
                let base = cpu_engine
                    .execute_window(&base_plan, &mut source, window, &control)
                    .unwrap();
                let TerrainValues::ScalarShade(shade) = &base.tile.values else {
                    panic!()
                };
                let lower = f64::from(shade[0]);
                if !(0.0..1.0).contains(&lower) {
                    continue;
                }
                let graph = transfer_graph(azimuth, lower, false);
                let plan = CompiledTerrainPlan::procedural(
                    &graph,
                    &source.grid,
                    TerrainQuality::Final,
                    "threshold-plane",
                )
                .unwrap();
                let expected = cpu_engine
                    .execute_window(&plan, &mut source, window, &control)
                    .unwrap();
                let reads = source.reads;
                let error = strict
                    .execute_window(&plan, &mut source, window, &control)
                    .err()
                    .expect("strict Metal must refuse canonical CPU preparation");
                assert!(error.to_string().contains("canonical CPU preparation"));
                assert_eq!(source.reads, reads, "refuse before any source I/O");
                let actual = gpu
                    .execute_window(&plan, &mut source, window, &control)
                    .unwrap();
                assert!(actual.stats.nodes.iter().any(|node| {
                    node.backend == ActualBackend::Cpu
                        && node
                            .fallback
                            .as_deref()
                            .is_some_and(|reason| reason.contains("canonical CPU preparation"))
                }));
                let (TerrainValues::ScalarShade(a), TerrainValues::ScalarShade(e)) =
                    (&actual.tile.values, &expected.tile.values)
                else {
                    panic!()
                };
                assert!(
                    (a[0] - e[0]).abs() <= 1e-4,
                    "upstream amplification east={east}, south={south}, azimuth={azimuth}, lower={lower}: GPU={} CPU={}",
                    a[0],
                    e[0]
                );
            }
        }
    }
    #[test]
    fn native_tone_full_graph_subnormal_clamp_is_not_silently_flushed() {
        use crate::executor::{Backend, CompiledTerrainPlan, TerrainExecutor};
        let mut gpu = TerrainExecutor::new(Backend::Auto, 0);
        if !gpu.metal_available() {
            assert!(std::env::var_os("CARTO_REQUIRE_GPU").is_none_or(|v| v != "1"));
            return;
        }
        let mut source = Plane {
            grid: grid(3, 3),
            east: 0.2,
            south: 0.3,
            reads: 0,
        };
        let graph = transfer_graph(315., 0., true);
        let plan = CompiledTerrainPlan::procedural(
            &graph,
            &source.grid,
            TerrainQuality::Final,
            "subnormal-clamp-plane",
        )
        .unwrap();
        let control = TerrainReadControl::new(32 * 1024 * 1024).unwrap();
        let window = GridWindow {
            x: 1,
            y: 1,
            width: 1,
            height: 1,
        };
        let expected = TerrainExecutor::new(Backend::Cpu, 0)
            .execute_window(&plan, &mut source, window, &control)
            .unwrap();
        let actual = gpu
            .execute_window(&plan, &mut source, window, &control)
            .unwrap();
        let (TerrainValues::ScalarShade(a), TerrainValues::ScalarShade(e)) =
            (&actual.tile.values, &expected.tile.values)
        else {
            panic!()
        };
        assert!(e[0] > 1e-4);
        assert!(actual.stats.nodes.iter().any(|node| {
            node.backend == ActualBackend::Cpu
                && node
                    .fallback
                    .as_deref()
                    .is_some_and(|reason| reason.contains("subnormal"))
        }));
        let reads = source.reads;
        let strict = TerrainExecutor::new(Backend::RequireMetal, 0).execute_window(
            &plan,
            &mut source,
            window,
            &control,
        );
        assert!(
            strict
                .err()
                .unwrap()
                .to_string()
                .contains("canonical CPU preparation")
        );
        assert_eq!(source.reads, reads);
        assert!(
            (a[0] - e[0]).abs() <= 1e-4,
            "subnormal clamp amplification GPU={} CPU={}",
            a[0],
            e[0]
        );
    }
}
