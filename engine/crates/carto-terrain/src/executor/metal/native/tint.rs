use super::*;

#[repr(C)]
#[derive(Clone, Copy)]
struct Stop {
    boundary: f32,
    hi: f32,
    lo: f32,
    inverse: f32,
    color: [f32; 4],
}
#[repr(C)]
struct TintParams {
    iw: u32,
    ih: u32,
    ow: u32,
    oh: u32,
    ox: i32,
    oy: i32,
    first: u32,
    count: u32,
    stops: u32,
    stepped: u32,
}
const _: () = assert!(size_of::<Stop>() == 32 && size_of::<TintParams>() == 40);
const BATCH_CELLS: usize = 128 * 1024;

fn ordered_float(key: u32) -> f32 {
    f32::from_bits(if key & 0x8000_0000 != 0 {
        key ^ 0x8000_0000
    } else {
        !key
    })
}
/// Quantize the exact durable predicate, not its rounded absolute endpoint.
/// f64(sample)-reference is monotone on the finite f32 domain. A 32-step
/// binary search finds its first true sample without inspecting any tile data.
fn threshold(reference: f64, height: f64) -> f32 {
    let predicate = |key| f64::from(ordered_float(key)) - reference >= height;
    const FIRST: u32 = 0x0080_0000;
    const LAST: u32 = 0xff7f_ffff;
    if predicate(FIRST) {
        return f32::NEG_INFINITY;
    }
    if !predicate(LAST) {
        return f32::INFINITY;
    }
    let (mut low, mut high) = (FIRST, LAST);
    while low < high {
        let middle = low + (high - low) / 2;
        if predicate(middle) {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    ordered_float(low)
}

fn stop_table(
    stops: &[TerrainTintStop],
    reference: f64,
    stepped: bool,
    control: &TerrainReadControl,
) -> Result<(Vec<Stop>, crate::TerrainMemoryReservation), ExecutionError> {
    if !(2..=4096).contains(&stops.len())
        || !reference.is_finite()
        || stops.iter().any(|s| {
            !s.elevation_m.is_finite()
                || s.srgb
                    .iter()
                    .any(|c| !c.is_finite() || !(0.0..=1.).contains(c))
        })
        || stops
            .windows(2)
            .any(|s| s[0].elevation_m >= s[1].elevation_m)
    {
        return Err("invalid Tint V1 parameters".into());
    }
    let memory = control.reserve_bytes((stops.len() * size_of::<Stop>()) as u64)?;
    let mut table = crate::provider::buffer::<Stop>(stops.len())?;
    let actual_bytes = (table.capacity() * size_of::<Stop>()) as u64;
    if actual_bytes > memory.bytes() {
        return Err(crate::TerrainReadError::BudgetExceeded {
            requested: actual_bytes,
            available: memory.bytes(),
        }
        .into());
    }
    for (i, stop) in stops.iter().enumerate() {
        control.check_cancelled()?;
        let boundary = threshold(reference, stop.elevation_m);
        if boundary != 0.0 && boundary.is_subnormal() {
            return Err("tint transition requires CPU to retain subnormal precision".into());
        }
        let converted = crate::tint::linear_premultiplied(stop.srgb);
        let color = converted.map(|v| v as f32);
        if converted
            .iter()
            .zip(color)
            .any(|(&v, c)| v != 0. && !c.is_normal())
        {
            return Err("tint stop color requires CPU to retain subnormal precision".into());
        }
        let (mut hi, mut lo, mut inverse) = (0., 0., 0.);
        if !stepped {
            let endpoint = reference + stop.elevation_m;
            hi = endpoint as f32;
            lo = (endpoint - f64::from(hi)) as f32;
            if !endpoint.is_finite()
                || endpoint.abs() > 1e20
                || (hi != 0. && !hi.is_normal())
                || (lo != 0. && !lo.is_normal())
            {
                return Err("continuous tint endpoint exceeds Metal precision range".into());
            }
            if let Some(next) = stops.get(i + 1) {
                let span = next.elevation_m - stop.elevation_m;
                inverse = (1. / span) as f32;
                // CPU subtraction and endpoint addition have f64 rounding. The
                // conservative bound also includes split-table residual; admit
                // only intervals where those errors are <1e-7 of a color range.
                // Shader arithmetic adds a few f32 ULPs (<1e-4 total gate).
                let residual = (endpoint - f64::from(hi) - f64::from(lo)).abs();
                let rounding = 4.
                    * f64::EPSILON
                    * (reference.abs() + stop.elevation_m.abs() + next.elevation_m.abs());
                if !span.is_finite()
                    || !inverse.is_normal()
                    || !(1e-20..=1e20).contains(&inverse)
                    || (rounding + residual) > span * 1e-7
                {
                    return Err("continuous tint interval needs canonical CPU precision".into());
                }
            }
        }
        table.push(Stop {
            boundary,
            hi,
            lo,
            inverse,
            color,
        });
    }
    Ok((table, memory))
}

impl MetalBackend {
    pub(super) fn execute_tint(
        &mut self,
        op: &TerrainOperation,
        inputs: &[&TerrainTile],
        window: GridWindow,
        control: &TerrainReadControl,
        timing: &mut NodeTiming,
    ) -> Result<BudgetedTerrainTile, ExecutionError> {
        control.check_cancelled()?;
        let TerrainOperation::TintV1 {
            stops,
            stepped,
            reference_m,
            ..
        } = op
        else {
            return Err("unsupported tint operation".into());
        };
        let [input] = inputs else {
            return Err("tint requires one elevation input".into());
        };
        let TerrainValues::Elevation(values) = &input.values else {
            return Err("tint requires physical elevation".into());
        };
        let count = |w: GridWindow| -> Result<usize, ExecutionError> {
            let n = w.checked_cells().ok_or("invalid tint window")?;
            if n > i32::MAX as usize || w.width > i32::MAX as u32 {
                return Err("tint local index range exceeded".into());
            }
            Ok(n)
        };
        let (ni, no) = (count(input.window)?, count(window)?);
        if values.len() != ni || input.valid.len() != ni || input.filled.len() != ni {
            return Err("invalid tint input lengths".into());
        }
        let offset = |a: i64, b: i64| {
            a.checked_sub(b)
                .and_then(|v| i32::try_from(v).ok())
                .ok_or("tint offset overflow")
        };
        let (ox, oy) = (
            offset(window.x, input.window.x)?,
            offset(window.y, input.window.y)?,
        );
        if ox < 0
            || oy < 0
            || i64::from(ox) + i64::from(window.width) > i64::from(input.window.width)
            || i64::from(oy) + i64::from(window.height) > i64::from(input.window.height)
        {
            return Err("tint input does not contain its output window".into());
        }
        for (i, &value) in values.iter().enumerate() {
            if i.is_multiple_of(65536) {
                control.check_cancelled()?;
            }
            if input.valid[i] && (!value.is_finite() || (value != 0. && !value.is_normal())) {
                return Err("tint samples require CPU to retain non-normal precision".into());
            }
        }
        let (table, _table_memory) = stop_table(stops, *reference_m, *stepped, control)?;
        let mut params = TintParams {
            iw: input.window.width,
            ih: input.window.height,
            ow: window.width,
            oh: window.height,
            ox,
            oy,
            first: 0,
            count: 0,
            stops: stops.len() as u32,
            stepped: u32::from(*stepped),
        };
        let lengths = [
            ni * 4,
            ni,
            ni,
            no * 16,
            no,
            no,
            table.len() * size_of::<Stop>(),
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
            .ok_or("tint allocation overflow")?;
        let _native_memory = control.reserve_bytes(total)?;
        objc2::rc::autoreleasepool(|_| {
            let mut buffers = Vec::with_capacity(7);
            for (&len, &bound) in lengths.iter().zip(&bounds) {
                control.check_cancelled()?;
                let b = self
                    .device
                    .newBufferWithLength_options(len, options)
                    .ok_or("tint GPU allocation failed")?;
                if MTLResource::allocatedSize(&*b) > bound {
                    return Err("tint native allocation exceeded bound".into());
                }
                buffers.push(b);
                if self.allocation_failure {
                    return Err("injected tint allocation failure".into());
                }
            }
            let upload = Instant::now();
            unsafe {
                std::ptr::copy_nonoverlapping(
                    values.as_ptr(),
                    buffers[0].contents().as_ptr().cast::<f32>(),
                    ni,
                );
                std::ptr::copy_nonoverlapping(
                    table.as_ptr(),
                    buffers[6].contents().as_ptr().cast::<Stop>(),
                    table.len(),
                );
                let valid = buffers[1].contents().as_ptr().cast::<u8>();
                let filled = buffers[2].contents().as_ptr().cast::<u8>();
                for i in 0..ni {
                    if i.is_multiple_of(65536) {
                        control.check_cancelled()?;
                    }
                    *valid.add(i) = u8::from(input.valid[i]);
                    *filled.add(i) = u8::from(input.filled[i]);
                }
            }
            timing.upload_ns += ns(upload);
            for first in (0..no).step_by(BATCH_CELLS) {
                control.check_cancelled()?;
                params.first = first as u32;
                params.count = BATCH_CELLS.min(no - first) as u32;
                objc2::rc::autoreleasepool(|_| -> Result<(), ExecutionError> {
                    let command = self
                        .queue
                        .commandBuffer()
                        .ok_or("tint command allocation failed")?;
                    let encoder = command
                        .computeCommandEncoder()
                        .ok_or("tint encoder allocation failed")?;
                    encoder.setComputePipelineState(&self.tint);
                    unsafe {
                        for (slot, buffer) in buffers.iter().enumerate() {
                            encoder.setBuffer_offset_atIndex(Some(buffer), 0, slot);
                        }
                        encoder.setBytes_length_atIndex(
                            NonNull::from(&params).cast(),
                            size_of::<TintParams>(),
                            7,
                        );
                    }
                    let group = self
                        .tint
                        .threadExecutionWidth()
                        .min(self.tint.maxTotalThreadsPerThreadgroup());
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
                        return Err("injected tint command failure".into());
                    }
                    if command.status() != MTLCommandBufferStatus::Completed {
                        return Err(
                            format!("tint Metal command failed: {:?}", command.error()).into()
                        );
                    }
                    let seconds = command.GPUEndTime() - command.GPUStartTime();
                    if seconds.is_finite() && seconds >= 0. {
                        timing.gpu_ns += (seconds * 1e9) as u64;
                    }
                    Ok(())
                })?;
            }
            let readback = Instant::now();
            let (mut tile, memory) = cpu::allocate(window, true, control)?;
            let TerrainValues::Color(out) = &mut tile.values else {
                unreachable!()
            };
            unsafe {
                std::ptr::copy_nonoverlapping(
                    buffers[3].contents().as_ptr().cast::<[f32; 4]>(),
                    out.as_mut_ptr(),
                    no,
                );
                let valid = buffers[4].contents().as_ptr().cast::<u8>();
                let filled = buffers[5].contents().as_ptr().cast::<u8>();
                for i in 0..no {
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

#[repr(C)]
struct ModulateParams {
    cw: u32,
    ch: u32,
    sw: u32,
    sh: u32,
    ow: u32,
    oh: u32,
    cx: i32,
    cy: i32,
    sx: i32,
    sy: i32,
    first: u32,
    count: u32,
    active: u32,
    strength: f32,
    complement: f32,
}
const _: () = assert!(size_of::<ModulateParams>() == 60);
impl MetalBackend {
    pub(super) fn execute_modulate(
        &mut self,
        op: &TerrainOperation,
        inputs: &[&TerrainTile],
        window: GridWindow,
        control: &TerrainReadControl,
        timing: &mut NodeTiming,
    ) -> Result<BudgetedTerrainTile, ExecutionError> {
        control.check_cancelled()?;
        let TerrainOperation::ModulateColorV1 { strength, .. } = op else {
            return Err("expected color modulation".into());
        };
        if !strength.is_finite() || !(0.0..=1.).contains(strength) {
            return Err("invalid modulation strength".into());
        }
        let parameter = |v: f64| -> Result<f32, ExecutionError> {
            let f = v as f32;
            if v != 0. && !f.is_normal() {
                return Err("modulation needs CPU to retain subnormal parameter precision".into());
            }
            Ok(f)
        };
        let [color, shade] = inputs else {
            return Err("modulation requires ordered color and shade inputs".into());
        };
        let TerrainValues::Color(colors) = &color.values else {
            return Err("modulation requires color".into());
        };
        let TerrainValues::ScalarShade(shades) = &shade.values else {
            return Err("modulation requires scalar shade".into());
        };
        let count = |w: GridWindow| -> Result<usize, ExecutionError> {
            let n = w.checked_cells().ok_or("invalid modulation window")?;
            if n > i32::MAX as usize || w.width > i32::MAX as u32 {
                return Err("modulation local index range exceeded".into());
            }
            Ok(n)
        };
        let (cn, sn, n) = (count(color.window)?, count(shade.window)?, count(window)?);
        if colors.len() != cn
            || color.valid.len() != cn
            || color.filled.len() != cn
            || shades.len() != sn
            || shade.valid.len() != sn
            || shade.filled.len() != sn
        {
            return Err("invalid modulation input lengths".into());
        }
        let view = |w: GridWindow| -> Result<(i32, i32), ExecutionError> {
            let x = window
                .x
                .checked_sub(w.x)
                .and_then(|v| i32::try_from(v).ok())
                .ok_or("modulation coordinate overflow")?;
            let y = window
                .y
                .checked_sub(w.y)
                .and_then(|v| i32::try_from(v).ok())
                .ok_or("modulation coordinate overflow")?;
            if x < 0
                || y < 0
                || i64::from(x) + i64::from(window.width) > i64::from(w.width)
                || i64::from(y) + i64::from(window.height) > i64::from(w.height)
            {
                return Err("modulation input omits output support".into());
            }
            Ok((x, y))
        };
        let ((cx, cy), (sx, sy)) = (view(color.window)?, view(shade.window)?);
        let mut params = ModulateParams {
            cw: color.window.width,
            ch: color.window.height,
            sw: shade.window.width,
            sh: shade.window.height,
            ow: window.width,
            oh: window.height,
            cx,
            cy,
            sx,
            sy,
            first: 0,
            count: 0,
            active: u32::from(*strength > 0.),
            strength: parameter(*strength)?,
            complement: parameter(1. - strength)?,
        };
        let admitted =
            |v: f32| v.is_finite() && (0.0..=1.).contains(&v) && (v == 0. || v.is_normal());
        for (i, c) in colors.iter().enumerate() {
            if i.is_multiple_of(65536) {
                control.check_cancelled()?;
            }
            if color.valid[i]
                && (!c.iter().copied().all(admitted) || c[..3].iter().any(|&v| v > c[3]))
            {
                return Err(
                    "modulation color exceeds admitted premultiplied precision range".into(),
                );
            }
        }
        if *strength > 0. {
            for (i, &v) in shades.iter().enumerate() {
                if i.is_multiple_of(65536) {
                    control.check_cancelled()?;
                }
                if shade.valid[i] && !admitted(v) {
                    return Err("modulation shade exceeds admitted precision range".into());
                }
            }
        }
        let lengths = [cn * 16, cn, cn, sn * 4, sn, sn, n * 16, n, n];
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
            .ok_or("modulation allocation overflow")?;
        let _memory = control.reserve_bytes(total)?;
        objc2::rc::autoreleasepool(|_| {
            let mut buffers = Vec::with_capacity(9);
            for (&len, &bound) in lengths.iter().zip(&bounds) {
                control.check_cancelled()?;
                let b = self
                    .device
                    .newBufferWithLength_options(len, options)
                    .ok_or("modulation GPU allocation failed")?;
                if MTLResource::allocatedSize(&*b) > bound {
                    return Err("modulation native allocation exceeded bound".into());
                }
                buffers.push(b);
                if self.allocation_failure {
                    return Err("injected modulation allocation failure".into());
                }
            }
            let upload = Instant::now();
            unsafe {
                std::ptr::copy_nonoverlapping(
                    colors.as_ptr(),
                    buffers[0].contents().as_ptr().cast::<[f32; 4]>(),
                    cn,
                );
                std::ptr::copy_nonoverlapping(
                    shades.as_ptr(),
                    buffers[3].contents().as_ptr().cast::<f32>(),
                    sn,
                );
                for (tile, base, count) in [(*color, 0, cn), (*shade, 3, sn)] {
                    let valid = buffers[base + 1].contents().as_ptr().cast::<u8>();
                    let filled = buffers[base + 2].contents().as_ptr().cast::<u8>();
                    for i in 0..count {
                        if i.is_multiple_of(65536) {
                            control.check_cancelled()?;
                        }
                        *valid.add(i) = u8::from(tile.valid[i]);
                        *filled.add(i) = u8::from(tile.filled[i]);
                    }
                }
            }
            timing.upload_ns += ns(upload);
            for first in (0..n).step_by(BATCH_CELLS) {
                control.check_cancelled()?;
                params.first = first as u32;
                params.count = BATCH_CELLS.min(n - first) as u32;
                objc2::rc::autoreleasepool(|_| -> Result<(), ExecutionError> {
                    let command = self
                        .queue
                        .commandBuffer()
                        .ok_or("modulation command allocation failed")?;
                    let encoder = command
                        .computeCommandEncoder()
                        .ok_or("modulation encoder allocation failed")?;
                    encoder.setComputePipelineState(&self.modulate);
                    unsafe {
                        for (slot, buffer) in buffers.iter().enumerate() {
                            encoder.setBuffer_offset_atIndex(Some(buffer), 0, slot);
                        }
                        encoder.setBytes_length_atIndex(
                            NonNull::from(&params).cast(),
                            size_of::<ModulateParams>(),
                            9,
                        );
                    }
                    let group = self
                        .modulate
                        .threadExecutionWidth()
                        .min(self.modulate.maxTotalThreadsPerThreadgroup());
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
                        return Err("injected modulation command failure".into());
                    }
                    if command.status() != MTLCommandBufferStatus::Completed {
                        return Err(format!(
                            "modulation Metal command failed: {:?}",
                            command.error()
                        )
                        .into());
                    }
                    timing.gpu_ns +=
                        ((command.GPUEndTime() - command.GPUStartTime()).max(0.) * 1e9) as u64;
                    Ok(())
                })?;
            }
            let readback = Instant::now();
            let (mut tile, memory) = cpu::allocate(window, true, control)?;
            let TerrainValues::Color(out) = &mut tile.values else {
                unreachable!()
            };
            unsafe {
                std::ptr::copy_nonoverlapping(
                    buffers[6].contents().as_ptr().cast::<[f32; 4]>(),
                    out.as_mut_ptr(),
                    n,
                );
                let valid = buffers[7].contents().as_ptr().cast::<u8>();
                let filled = buffers[8].contents().as_ptr().cast::<u8>();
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::executor::tint_cpu;

    fn backend() -> Option<MetalBackend> {
        match MetalBackend::new() {
            Ok(gpu) => Some(gpu),
            Err(error) => {
                assert!(
                    std::env::var_os("CARTO_REQUIRE_GPU").is_none_or(|v| v != "1"),
                    "Metal required: {error}"
                );
                eprintln!("skipped native tint regression: {error}");
                None
            }
        }
    }
    fn timing() -> NodeTiming {
        NodeTiming {
            node: "direct-tint".into(),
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
    fn tile(values: Vec<f32>) -> TerrainTile {
        let n = values.len();
        TerrainTile {
            window: GridWindow {
                x: 100,
                y: 200,
                width: n as u32,
                height: 1,
            },
            values: TerrainValues::Elevation(values),
            valid: vec![true; n],
            filled: vec![false; n],
        }
    }
    fn ramp(reference_m: f64, stepped: bool, heights: &[f64]) -> TerrainOperation {
        TerrainOperation::TintV1 {
            elevation: TerrainInput::OriginalElevation,
            reference_m,
            stepped,
            stops: heights
                .iter()
                .enumerate()
                .map(|(i, &height)| TerrainTintStop {
                    elevation_m: height,
                    srgb: match i % 3 {
                        0 => [1., 0., 0., 0.],
                        1 => [0.2, 0.5, 0.8, 0.5],
                        _ => [1., 1., 1., 1.],
                    },
                })
                .collect(),
        }
    }
    fn check(
        gpu: &mut MetalBackend,
        op: &TerrainOperation,
        input: &TerrainTile,
        window: GridWindow,
    ) -> BudgetedTerrainTile {
        let control = TerrainReadControl::new(32 * 1024 * 1024).unwrap();
        let expected = tint_cpu::execute(
            op,
            &[input],
            window,
            &TerrainReadControl::new(32 * 1024 * 1024).unwrap(),
        )
        .unwrap();
        let mut timing = timing();
        let actual = gpu
            .execute_tint(op, &[input], window, &control, &mut timing)
            .unwrap();
        assert_eq!(timing.backend, ActualBackend::Metal);
        assert_eq!(actual.valid, expected.valid);
        assert_eq!(actual.filled, expected.filled);
        let (TerrainValues::Color(a), TerrainValues::Color(e)) = (&actual.values, &expected.values)
        else {
            panic!()
        };
        for (i, (a, e)) in a.iter().zip(e).enumerate() {
            for (&a, &e) in a.iter().zip(e) {
                assert!((a - e).abs() <= 1e-4, "pixel {i}: {a} != {e}");
            }
            assert!(a[..3].iter().all(|&c| c >= 0. && c <= a[3]));
        }
        assert_eq!(control.used_bytes(), actual.reserved_bytes());
        actual
    }
    #[test]
    fn tint_quantized_threshold_matches_cpu_predicate_at_adjacent_samples() {
        for reference in [0., 0.1, 100., -1234.5678, 1e20, -1e20, f64::MAX, -f64::MAX] {
            for height in [-1e20, -1000., -0.1, 0., 0.1, 1000., 1e20] {
                let boundary = threshold(reference, height);
                let predicate = |v: f32| f64::from(v) - reference >= height;
                if boundary == f32::INFINITY {
                    assert!(!predicate(f32::MAX));
                } else if boundary == f32::NEG_INFINITY {
                    assert!(predicate(-f32::MAX));
                } else {
                    assert!(
                        predicate(boundary),
                        "reference={reference}, height={height}, boundary={boundary}"
                    );
                    assert!(!predicate(boundary.next_down()));
                }
            }
        }
    }
    #[test]
    fn native_tint_step_ties_decimal_reference_masks_and_transparency() {
        let Some(mut gpu) = backend() else { return };
        for reference in [0., 100., -321.1] {
            let op = ramp(reference, true, &[-10., 0.2, 0.2001, 100.]);
            let mut values = vec![-1000., 1000.];
            for h in [-10., 0.2, 0.2001, 100.] {
                let boundary = threshold(reference, h);
                values.extend([boundary.next_down(), boundary, boundary.next_up()]);
            }
            let mut input = tile(values);
            input.valid[1] = false;
            input.filled[2] = true;
            if let TerrainValues::Elevation(v) = &mut input.values {
                v[1] = f32::NAN;
            }
            let result = check(&mut gpu, &op, &input, input.window);
            assert!(result.valid[0]);
            let TerrainValues::Color(colors) = &result.values else {
                panic!()
            };
            assert_eq!(colors[0], [0.; 4]);
            assert_eq!(colors[1], [0.; 4]);
        }
    }
    #[test]
    fn native_tint_continuous_narrow_intervals_and_tiled_bits() {
        let Some(mut gpu) = backend() else { return };
        for (reference, heights) in [
            (0., vec![-0.5, 0.2, 0.2 + 1e-8, 1.]),
            (100., vec![-10., 0.2, 0.2001, 100.]),
            (-321.1, vec![-100., 0.1, 0.101, 123.]),
        ] {
            let op = ramp(reference, false, &heights);
            let mut values = vec![
                ((reference + heights[0]) - 1.) as f32,
                ((reference + heights[heights.len() - 1]) + 1.) as f32,
            ];
            for pair in heights.windows(2) {
                for t in [0., 0.1, 0.5, 0.9, 1.] {
                    values.push((reference + pair[0] + t * (pair[1] - pair[0])) as f32);
                }
            }
            let input = tile(values);
            let full = check(&mut gpu, &op, &input, input.window);
            let TerrainValues::Color(expected) = &full.values else {
                panic!()
            };
            for start in (0..input.window.width).step_by(3).rev() {
                let w = GridWindow {
                    x: input.window.x + i64::from(start),
                    y: input.window.y,
                    width: 3.min(input.window.width - start),
                    height: 1,
                };
                let part = check(&mut gpu, &op, &input, w);
                let TerrainValues::Color(actual) = &part.values else {
                    panic!()
                };
                for (a, e) in actual.iter().zip(&expected[start as usize..]) {
                    assert_eq!(a.map(f32::to_bits), e.map(f32::to_bits));
                }
            }
        }
    }
    #[test]
    fn native_tint_precision_budget_failure_and_cancellation_release_leases() {
        let Some(mut gpu) = backend() else { return };
        let op = ramp(100., false, &[-10., 10.]);
        let input = tile(vec![90., 100., 110.]);
        let control = TerrainReadControl::new(16 * 1024 * 1024).unwrap();
        for mode in 0..3 {
            gpu.inject_allocation_failure(mode == 0);
            gpu.inject_command_failure(mode == 1);
            gpu.inject_cancellation_after_submit(mode == 2);
            let control = TerrainReadControl::new(16 * 1024 * 1024).unwrap();
            assert!(
                gpu.execute_tint(&op, &[&input], input.window, &control, &mut timing())
                    .is_err()
            );
            assert_eq!(control.used_bytes(), 0);
        }
        gpu.inject_allocation_failure(false);
        gpu.inject_command_failure(false);
        gpu.inject_cancellation_after_submit(false);
        let tight = TerrainReadControl::new(100).unwrap();
        assert!(matches!(
            gpu.execute_tint(&op, &[&input], input.window, &tight, &mut timing()),
            Err(ExecutionError::Terrain(
                crate::TerrainReadError::BudgetExceeded { .. }
            ))
        ));
        assert_eq!(tight.used_bytes(), 0);
        let ill_conditioned = ramp(1e20, false, &[0., 1e-6]);
        assert!(
            gpu.execute_tint(
                &ill_conditioned,
                &[&input],
                input.window,
                &control,
                &mut timing()
            )
            .is_err()
        );
        assert_eq!(control.used_bytes(), 0);
        control.cancel();
        assert!(matches!(
            gpu.execute_tint(&op, &[&input], input.window, &control, &mut timing()),
            Err(ExecutionError::Terrain(crate::TerrainReadError::Cancelled))
        ));
    }
    #[test]
    fn native_modulation_preserves_alpha_and_missing_shade_with_exact_masks() {
        let Some(mut gpu) = backend() else { return };
        let window = GridWindow {
            x: 8,
            y: 15,
            width: 8,
            height: 1,
        };
        let colors = vec![
            [0.1, 0.2, 0.3, 0.5],
            [0., 0., 0., 0.],
            [0.2, 0.3, 0.4, 1.],
            [f32::NAN; 4],
            [0.1, 0.2, 0.3, 0.5],
            [0.2, 0.3, 0.4, 1.],
            [0.2, 0.3, 0.4, 1.],
            [0.2, 0.3, 0.4, 1.],
        ];
        let color = TerrainTile {
            window,
            values: TerrainValues::Color(colors.clone()),
            valid: vec![true, true, true, false, true, true, true, true],
            filled: vec![true, false, false, false, false, false, false, false],
        };
        let shades = vec![0.25, 0.5, f32::NAN, 0.7, 0., 1., 0.75, 0.];
        let shade = TerrainTile {
            window,
            values: TerrainValues::ScalarShade(shades.clone()),
            valid: vec![true, true, false, true, true, true, true, true],
            filled: vec![false, true, false, false, true, false, true, false],
        };
        for strength in [0., 0.5, 1. - 1e-10, 1.] {
            let operation = TerrainOperation::ModulateColorV1 {
                color: TerrainInput::OriginalElevation,
                shade: TerrainInput::OriginalElevation,
                strength,
            };
            let control = TerrainReadControl::new(16 * 1024 * 1024).unwrap();
            let result = gpu
                .execute_modulate(
                    &operation,
                    &[&color, &shade],
                    window,
                    &control,
                    &mut timing(),
                )
                .unwrap();
            assert_eq!(result.valid, color.valid);
            let TerrainValues::Color(values) = &result.values else {
                panic!()
            };
            for i in 0..8 {
                if !color.valid[i] {
                    assert_eq!(values[i], [0.; 4]);
                    assert!(!result.filled[i]);
                    continue;
                }
                assert_eq!(
                    values[i][3].to_bits(),
                    colors[i][3].to_bits(),
                    "alpha changed at {i}"
                );
                let applies = strength > 0. && shade.valid[i];
                assert_eq!(
                    result.filled[i],
                    color.filled[i] || (applies && shade.filled[i])
                );
                let factor = if applies {
                    (1. - strength) + strength * f64::from(shades[i])
                } else {
                    1.
                };
                for j in 0..3 {
                    let expected = (f64::from(colors[i][j]) * factor) as f32;
                    assert!((values[i][j] - expected).abs() <= 1e-4, "{i}/{j}");
                }
            }
            assert_eq!(
                values[1], [0.; 4],
                "valid transparent color remains transparent"
            );
            assert_eq!(values[2], colors[2], "missing shade preserves color");
            if strength == 0. {
                assert_eq!(&values[..3], &colors[..3]);
            }
            assert_eq!(control.used_bytes(), result.reserved_bytes());
        }
        let operation = TerrainOperation::ModulateColorV1 {
            color: TerrainInput::OriginalElevation,
            shade: TerrainInput::OriginalElevation,
            strength: 0.5,
        };
        for mode in 0..3 {
            gpu.inject_allocation_failure(mode == 0);
            gpu.inject_command_failure(mode == 1);
            gpu.inject_cancellation_after_submit(mode == 2);
            let control = TerrainReadControl::new(16 * 1024 * 1024).unwrap();
            assert!(
                gpu.execute_modulate(
                    &operation,
                    &[&color, &shade],
                    window,
                    &control,
                    &mut timing()
                )
                .is_err()
            );
            assert_eq!(control.used_bytes(), 0);
        }
        gpu.inject_allocation_failure(false);
        gpu.inject_command_failure(false);
        gpu.inject_cancellation_after_submit(false);
        let tight = TerrainReadControl::new(100).unwrap();
        assert!(matches!(
            gpu.execute_modulate(&operation, &[&color, &shade], window, &tight, &mut timing()),
            Err(ExecutionError::Terrain(
                crate::TerrainReadError::BudgetExceeded { .. }
            ))
        ));
        assert_eq!(tight.used_bytes(), 0);
    }
    #[test]
    fn native_tint_maximum_table_and_multiple_commands_match_cpu() {
        let Some(mut gpu) = backend() else { return };
        let window = GridWindow {
            x: 0,
            y: 0,
            width: 257,
            height: 511,
        };
        let n = window.checked_cells().unwrap();
        assert!(n > BATCH_CELLS);
        let mut input = TerrainTile {
            window,
            values: TerrainValues::Elevation((0..n).map(|i| (i % 4099) as f32 - 102.5).collect()),
            valid: vec![true; n],
            filled: vec![false; n],
        };
        input.valid[BATCH_CELLS - 1] = false;
        input.filled[BATCH_CELLS] = true;
        if let TerrainValues::Elevation(v) = &mut input.values {
            v[BATCH_CELLS - 1] = f32::NAN;
        }
        let stops: Vec<_> = (0..4096)
            .map(|i| TerrainTintStop {
                elevation_m: i as f64 - 200.,
                srgb: [
                    (i % 17) as f64 / 16.,
                    (i % 9) as f64 / 8.,
                    (i % 5) as f64 / 4.,
                    (i % 3) as f64 / 2.,
                ],
            })
            .collect();
        for stepped in [false, true] {
            let operation = TerrainOperation::TintV1 {
                elevation: TerrainInput::OriginalElevation,
                stops: stops.clone(),
                stepped,
                reference_m: 100.,
            };
            let result = check(&mut gpu, &operation, &input, window);
            assert!(!result.valid[BATCH_CELLS - 1]);
            assert!(result.valid[BATCH_CELLS] && result.filled[BATCH_CELLS]);
            assert!(result.valid[n - 1]);
        }
    }
    #[test]
    fn native_tint_warm_cache_pressure_retains_typed_retry_and_metal_producer() {
        use crate::executor::{Backend, CompiledTerrainPlan, TerrainExecutor};
        let Some(_) = backend() else { return };
        struct Flat {
            grid: ProcessingGrid,
            reads: usize,
        }
        impl crate::ElevationProvider for Flat {
            fn grid(&self) -> &ProcessingGrid {
                &self.grid
            }
            fn read(
                &mut self,
                window: GridWindow,
                control: &TerrainReadControl,
            ) -> Result<BudgetedTerrainTile, crate::TerrainReadError> {
                control.check_cancelled()?;
                self.reads += 1;
                let n = window.checked_cells().unwrap();
                let lease = control.reserve_bytes(n as u64 * 6)?;
                BudgetedTerrainTile::new(
                    TerrainTile {
                        window,
                        values: TerrainValues::Elevation(vec![100.; n]),
                        valid: vec![true; n],
                        filled: vec![false; n],
                    },
                    lease,
                )
            }
        }
        for backend in [Backend::RequireMetal, Backend::Auto] {
            let mut source = Flat {
                grid: ProcessingGrid {
                    crs: carto_core::Crs::Epsg { code: 2056 },
                    origin: [0., 0.],
                    resolution_m: 10.,
                    width: 129,
                    height: 67,
                },
                reads: 0,
            };
            let id = TerrainNodeId::new();
            let pipeline = TerrainPipeline {
                version: PIPELINE_VERSION,
                nodes: vec![TerrainNode {
                    id,
                    enabled: true,
                    bypass: None,
                    operation: ramp(100., false, &[-10., 10.]),
                }],
                output: TerrainInput::Node { id },
            };
            let plan = CompiledTerrainPlan::procedural(
                &pipeline,
                &source.grid,
                TerrainQuality::Final,
                "tint-budget-v1",
            )
            .unwrap();
            let prior = GridWindow {
                x: 1,
                y: 1,
                width: 32,
                height: 32,
            };
            let requested = GridWindow { x: 65, ..prior };
            let probe = TerrainReadControl::new(8 * 1024 * 1024).unwrap();
            let cold = TerrainExecutor::new(backend, 0)
                .execute_window(&plan, &mut source, requested, &probe)
                .unwrap();
            let (values, valid, filled) = (
                cold.tile.values.clone(),
                cold.tile.valid.clone(),
                cold.tile.filled.clone(),
            );
            let limit = probe.peak_bytes() + 1024;
            drop(cold);
            assert_eq!(probe.used_bytes(), 0);
            let control = TerrainReadControl::new(limit).unwrap();
            let mut warm = TerrainExecutor::new(backend, 128 * 1024);
            drop(
                warm.execute_window(&plan, &mut source, prior, &control)
                    .unwrap(),
            );
            assert!(
                control.used_bytes() > 1024,
                "prior color result must be retained"
            );
            let before = source.reads;
            let result = warm
                .execute_window(&plan, &mut source, requested, &control)
                .unwrap();
            assert_eq!(
                source.reads - before,
                2,
                "optional cache must be evicted before a backend decision"
            );
            assert_eq!(result.tile.values, values);
            assert_eq!(result.tile.valid, valid);
            assert_eq!(result.tile.filled, filled);
            assert!(
                result
                    .stats
                    .nodes
                    .iter()
                    .all(|n| n.backend == ActualBackend::Metal && n.fallback.is_none())
            );
            drop(result);
            assert_eq!(control.used_bytes(), 0);
        }
    }
}
