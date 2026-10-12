//! Native mask kernels share canonical input fields with the CPU reference.
use super::{ExecutionError, native::MetalBackend};
use crate::executor::{ActualBackend, NodeTiming, cpu, ns};
use crate::{BudgetedTerrainTile, TerrainReadControl};
use carto_core::terrain::*;
use objc2_metal::*;
use std::{ptr::NonNull, time::Instant};

pub(super) fn supports(op: &TerrainOperation) -> bool {
    matches!(
        op,
        TerrainOperation::ElevationMaskV1 { .. }
            | TerrainOperation::SlopeMaskV1 { .. }
            | TerrainOperation::AspectMaskV1 { .. }
            | TerrainOperation::InvertMaskV1 { .. }
            | TerrainOperation::CombineMaskV1 { .. }
            | TerrainOperation::FlattenShadeV1 { .. }
            | TerrainOperation::FeatherMaskV1 { .. }
    )
}
#[repr(C)]
struct Params {
    aw: u32,
    ah: u32,
    bw: u32,
    bh: u32,
    ow: u32,
    oh: u32,
    ax: i32,
    ay: i32,
    bx: i32,
    by: i32,
    mode: u32,
    flat: u32,
    radius: u32,
    low: f32,
    high: f32,
}
const _: () = assert!(size_of::<Params>() == 60);
// Membership of f32 inputs in a closed f64 interval must be exact. Round the
// lower endpoint upward and the upper downward, including bounds outside f32.
fn lower(value: f64) -> f32 {
    let v = value as f32;
    if f64::from(v) < value { v.next_up() } else { v }
}
fn upper(value: f64) -> f32 {
    let v = value as f32;
    if f64::from(v) > value {
        v.next_down()
    } else {
        v
    }
}
fn scalar(tile: &TerrainTile) -> &[f32] {
    match &tile.values {
        TerrainValues::Elevation(v)
        | TerrainValues::SlopeDegrees(v)
        | TerrainValues::AspectDegrees(v)
        | TerrainValues::ScalarShade(v)
        | TerrainValues::Mask(v) => v,
        _ => unreachable!("validated scalar mask input"),
    }
}
pub(super) fn execute(
    backend: &mut MetalBackend,
    op: &TerrainOperation,
    inputs: &[&TerrainTile],
    window: GridWindow,
    grid: &ProcessingGrid,
    control: &TerrainReadControl,
    timing: &mut NodeTiming,
) -> Result<BudgetedTerrainTile, ExecutionError> {
    control.check_cancelled()?;
    crate::masks::validate_inputs(op, inputs, window, grid)?;
    let a = inputs[0];
    let b = inputs.get(1).copied().unwrap_or(a);
    let (mode, flat, range, sigma) = match op {
        TerrainOperation::ElevationMaskV1 { range_m, .. } => (0, 0, *range_m, None),
        TerrainOperation::SlopeMaskV1 { range_deg, .. } => (0, 0, *range_deg, None),
        TerrainOperation::AspectMaskV1 { range, flat, .. } => {
            let (mode, range) = match range {
                TerrainAspectRange::FullCircle => (8, [0., 0.]),
                TerrainAspectRange::Sector { start_deg, end_deg } => (
                    if start_deg < end_deg { 6 } else { 7 },
                    [*start_deg, *end_deg],
                ),
            };
            (
                mode,
                u32::from(*flat == TerrainFlatAspect::Include),
                range,
                None,
            )
        }
        TerrainOperation::InvertMaskV1 { .. } => (1, 0, [0., 0.], None),
        TerrainOperation::CombineMaskV1 { mode, .. } => (
            match mode {
                TerrainMaskCombine::Union => 2,
                TerrainMaskCombine::Intersection => 3,
                TerrainMaskCombine::Subtract => 4,
            },
            0,
            [0., 0.],
            None,
        ),
        TerrainOperation::FlattenShadeV1 { .. } => (5, 0, [0., 0.], None),
        TerrainOperation::FeatherMaskV1 { sigma_m, .. } => (9, 0, [0., 0.], Some(*sigma_m)),
        _ => return Err("unsupported mask Metal operation".into()),
    };
    let radius = crate::masks::feather_radius(sigma.unwrap_or(0.), grid.resolution_m)?;
    let n = window.checked_cells().ok_or("invalid mask dimensions")?;
    if n > 1024 * 1024 || radius > 256 {
        return Err("mask GPU batch exceeds 1M cells or 256-cell feather radius; use CPU".into());
    }
    let count = 2 * radius as usize + 1;
    let temp = if sigma.is_some() {
        window.width as usize * (window.height as usize + 2 * radius as usize)
    } else {
        1
    };
    if sigma.is_some() && (temp as u64 + n as u64) * count as u64 > 16 * 1024 * 1024 {
        return Err(
            "mask GPU feather batch exceeds bounded 16M-tap work; use CPU or smaller tiles".into(),
        );
    }
    let offset = |v: i64| i32::try_from(v).map_err(|_| "mask GPU local coordinate overflow");
    let params = Params {
        aw: a.window.width,
        ah: a.window.height,
        bw: b.window.width,
        bh: b.window.height,
        ow: window.width,
        oh: window.height,
        ax: offset(window.x - a.window.x)?,
        ay: offset(window.y - a.window.y)?,
        bx: offset(window.x - b.window.x)?,
        by: offset(window.y - b.window.y)?,
        mode,
        flat,
        radius,
        low: lower(range[0]),
        high: upper(range[1]),
    };
    // Bounds come from the driver, enlarged to allocation granularity. Both
    // passes and all temporary native objects remain charged until completion.
    let ac = scalar(a).len();
    let bc = scalar(b).len();
    let lengths = [
        ac * 4,
        ac,
        ac,
        bc * 4,
        bc,
        bc,
        n * 4,
        n,
        n,
        count * 4,
        temp * 4,
        temp,
        temp,
    ];
    let options = MTLResourceOptions::StorageModeShared;
    let bounds = lengths.map(|len| {
        backend
            .device
            .heapBufferSizeAndAlignWithLength_options(len, options)
            .size
            .max(len.div_ceil(65536) * 65536)
    });
    let total = bounds
        .iter()
        .try_fold(0u64, |a, &b| a.checked_add(b as u64))
        .ok_or("mask GPU size overflow")?;
    let _reservation = control.reserve_bytes(total)?;
    objc2::rc::autoreleasepool(|_| {
        let mut buffers = Vec::with_capacity(lengths.len());
        for (&len, &bound) in lengths.iter().zip(&bounds) {
            let buffer = backend
                .device
                .newBufferWithLength_options(len, options)
                .ok_or("mask GPU allocation failed")?;
            if MTLResource::allocatedSize(&*buffer) > bound {
                return Err("mask GPU allocation exceeds admitted bound".into());
            }
            buffers.push(buffer);
            if backend.allocation_failure {
                return Err("injected GPU allocation failure after first buffer".into());
            }
        }
        let upload = Instant::now();
        for (base, input) in [(0, a), (3, b)] {
            unsafe {
                std::ptr::copy_nonoverlapping(
                    scalar(input).as_ptr(),
                    buffers[base].contents().as_ptr().cast::<f32>(),
                    scalar(input).len(),
                );
                let valid = buffers[base + 1].contents().as_ptr().cast::<u8>();
                let filled = buffers[base + 2].contents().as_ptr().cast::<u8>();
                for i in 0..scalar(input).len() {
                    *valid.add(i) = u8::from(input.valid[i]);
                    *filled.add(i) = u8::from(input.filled[i]);
                }
            }
        }
        if let Some(sigma) = sigma {
            let weight = |d: i64| {
                if radius == 0 {
                    1.
                } else {
                    (-0.5 * (d as f64 * grid.resolution_m / sigma).powi(2)).exp()
                }
            };
            let sum: f64 = (-(radius as i64)..=radius as i64).map(weight).sum();
            unsafe {
                let weights = buffers[9].contents().as_ptr().cast::<f32>();
                for d in 0..count {
                    *weights.add(d) = (weight(d as i64 - radius as i64) / sum) as f32;
                }
            }
        }
        timing.upload_ns = ns(upload);
        control.check_cancelled()?;
        let command = backend
            .queue
            .commandBuffer()
            .ok_or("mask GPU command allocation failed")?;
        let passes: Vec<_> = if sigma.is_some() {
            vec![
                (
                    &backend.mask_horizontal,
                    window.height as usize + 2 * radius as usize,
                ),
                (&backend.mask_vertical, window.height as usize),
            ]
        } else {
            vec![(&backend.mask_point, window.height as usize)]
        };
        for (pipeline, height) in passes {
            let encoder = command
                .computeCommandEncoder()
                .ok_or("mask GPU encoder allocation failed")?;
            encoder.setComputePipelineState(pipeline);
            unsafe {
                for (i, buffer) in buffers.iter().enumerate() {
                    encoder.setBuffer_offset_atIndex(Some(buffer), 0, i);
                }
                encoder.setBytes_length_atIndex(
                    NonNull::from(&params).cast(),
                    size_of::<Params>(),
                    13,
                );
            }
            let group = pipeline
                .threadExecutionWidth()
                .min(pipeline.maxTotalThreadsPerThreadgroup());
            encoder.dispatchThreads_threadsPerThreadgroup(
                MTLSize {
                    width: window.width as usize,
                    height,
                    depth: 1,
                },
                MTLSize {
                    width: group,
                    height: 1,
                    depth: 1,
                },
            );
            encoder.endEncoding();
        }
        control.check_cancelled()?;
        command.commit();
        if backend.cancel_after_submit {
            control.cancel();
        }
        command.waitUntilCompleted();
        control.check_cancelled()?;
        if backend.command_failure {
            return Err("injected failure after Metal command completion".into());
        }
        if command.status() != MTLCommandBufferStatus::Completed {
            return Err(command
                .error()
                .map(|e| e.to_string())
                .unwrap_or_else(|| "mask GPU command failed".into())
                .into());
        }
        timing.gpu_ns = ((command.GPUEndTime() - command.GPUStartTime()).max(0.) * 1e9) as u64;
        let readback = Instant::now();
        let (mut tile, memory) = cpu::allocate(window, false, control)?;
        cpu::scalar_type(&mut tile, op.output_type());
        let values = match &mut tile.values {
            TerrainValues::Mask(v) | TerrainValues::ScalarShade(v) => v,
            _ => unreachable!(),
        };
        unsafe {
            std::ptr::copy_nonoverlapping(
                buffers[6].contents().as_ptr().cast::<f32>(),
                values.as_mut_ptr(),
                n,
            );
            let valid = buffers[7].contents().as_ptr().cast::<u8>();
            let filled = buffers[8].contents().as_ptr().cast::<u8>();
            for i in 0..n {
                tile.valid[i] = *valid.add(i) != 0;
                tile.filled[i] = *filled.add(i) != 0;
            }
        }
        timing.readback_ns = ns(readback);
        timing.backend = ActualBackend::Metal;
        control.check_cancelled()?;
        BudgetedTerrainTile::new(tile, memory).map_err(Into::into)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn gpu() -> Option<MetalBackend> {
        match MetalBackend::new() {
            Ok(g) => Some(g),
            Err(e) => {
                assert!(
                    std::env::var_os("CARTO_REQUIRE_GPU").is_none_or(|v| v != "1"),
                    "Metal required: {e}"
                );
                eprintln!("skipped direct mask Metal parity: {e}");
                None
            }
        }
    }
    fn timing() -> NodeTiming {
        NodeTiming {
            node: "mask-direct".into(),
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
    fn grid() -> ProcessingGrid {
        ProcessingGrid {
            crs: carto_core::Crs::Epsg { code: 2056 },
            origin: [2600000., 1200000.],
            resolution_m: 1.,
            width: 8,
            height: 1,
        }
    }
    fn tile(values: TerrainValues) -> TerrainTile {
        TerrainTile {
            window: GridWindow {
                x: 0,
                y: 0,
                width: 8,
                height: 1,
            },
            values,
            valid: vec![true; 8],
            filled: vec![false; 8],
        }
    }
    fn compare(gpu: &mut MetalBackend, op: &TerrainOperation, inputs: &[&TerrainTile]) {
        let c = TerrainReadControl::new(8 * 1024 * 1024).unwrap();
        let w = inputs[0].window;
        let reference = crate::masks::execute(op, inputs, w, &grid(), &c).unwrap();
        let mut t = timing();
        let actual = execute(gpu, op, inputs, w, &grid(), &c, &mut t).unwrap();
        assert_eq!(t.backend, ActualBackend::Metal);
        assert_eq!(actual.valid, reference.valid);
        assert_eq!(actual.filled, reference.filled);
        for (a, b) in scalar(&actual).iter().zip(scalar(&reference)) {
            assert!((a - b).abs() < 1e-6, "{op:?}: {a} vs {b}");
        }
        drop(actual);
        drop(reference);
        assert_eq!(c.used_bytes(), 0);
    }
    #[test]
    fn exact_hard_range_and_aspect_gpu_classification_uses_identical_canonical_fields() {
        let Some(mut gpu) = gpu() else { return };
        let base = TerrainInput::OriginalElevation;
        let mut elevation = tile(TerrainValues::Elevation(vec![
            -2.,
            -1.,
            0.,
            1.,
            1f32.next_up(),
            2.,
            f32::MAX,
            -f32::MAX,
        ]));
        elevation.valid[2] = false;
        elevation.filled[3] = true;
        for bounds in [
            [-1., 1.],
            [-1. + f64::EPSILON, 1. + f64::EPSILON],
            [1. + f64::EPSILON, 1f32.next_up() as f64 - f64::EPSILON],
            [-1e300, 1e300],
            [-1e300, -1e200],
            [1e200, 1e300],
        ] {
            compare(
                &mut gpu,
                &TerrainOperation::ElevationMaskV1 {
                    elevation: base,
                    range_m: bounds,
                },
                &[&elevation],
            );
        }
        let mut slope = tile(TerrainValues::SlopeDegrees(vec![
            0.,
            1.,
            45.,
            45f32.next_up(),
            89.,
            90.,
            20.,
            30.,
        ]));
        slope.valid[6] = false;
        slope.filled[2] = true;
        compare(
            &mut gpu,
            &TerrainOperation::SlopeMaskV1 {
                slope: base,
                range_deg: [45. + f64::EPSILON * 64., 90.],
            },
            &[&slope],
        );
        let mut aspect = tile(TerrainValues::AspectDegrees(vec![
            0.,
            0.,
            350.,
            10.,
            10f32.next_up(),
            180.,
            270.,
            359.,
        ]));
        aspect.valid[0] = false;
        aspect.valid[7] = false;
        for range in [
            TerrainAspectRange::FullCircle,
            TerrainAspectRange::Sector {
                start_deg: 350.,
                end_deg: 10.,
            },
            TerrainAspectRange::Sector {
                start_deg: 10. + f64::EPSILON * 16.,
                end_deg: 350.,
            },
        ] {
            for flat in [TerrainFlatAspect::Include, TerrainFlatAspect::Exclude] {
                compare(
                    &mut gpu,
                    &TerrainOperation::AspectMaskV1 {
                        slope: base,
                        aspect: base,
                        range,
                        flat,
                    },
                    &[&slope, &aspect],
                );
            }
        }
    }
    #[test]
    fn soft_coverage_combinations_and_neutral_relief_have_actual_gpu_parity() {
        let Some(mut gpu) = gpu() else { return };
        let base = TerrainInput::OriginalElevation;
        let mut a = tile(TerrainValues::Mask(vec![0.25; 8]));
        let mut b = tile(TerrainValues::Mask(vec![0.75; 8]));
        a.valid[0] = false;
        b.valid[1] = false;
        b.filled[2] = true;
        for mode in [
            TerrainMaskCombine::Union,
            TerrainMaskCombine::Intersection,
            TerrainMaskCombine::Subtract,
        ] {
            compare(
                &mut gpu,
                &TerrainOperation::CombineMaskV1 {
                    left: base,
                    right: base,
                    mode,
                },
                &[&a, &b],
            );
        }
        a.values = TerrainValues::ScalarShade(vec![0.25; 8]);
        let op = TerrainOperation::FlattenShadeV1 {
            shade: base,
            mask: base,
        };
        compare(&mut gpu, &op, &[&a, &b]);
        let c = TerrainReadControl::new(8 * 1024 * 1024).unwrap();
        let result = execute(
            &mut gpu,
            &op,
            &[&a, &b],
            a.window,
            &grid(),
            &c,
            &mut timing(),
        )
        .unwrap();
        assert_eq!(scalar(&result)[2], 0.8125); // independent (.25 * .25) + .75
        assert!(!result.valid[0] && !result.valid[1] && result.filled[2]);
    }
    #[test]
    fn mask_native_failure_paths_hold_and_release_buffers_correctly() {
        let Some(mut gpu) = gpu() else { return };
        let input = tile(TerrainValues::Mask(vec![0.25; 8]));
        let op = TerrainOperation::InvertMaskV1 {
            mask: TerrainInput::OriginalElevation,
        };
        for mode in 0..3 {
            let c = TerrainReadControl::new(8 * 1024 * 1024).unwrap();
            gpu.allocation_failure = mode == 0;
            gpu.command_failure = mode == 1;
            gpu.cancel_after_submit = mode == 2;
            assert!(
                execute(
                    &mut gpu,
                    &op,
                    &[&input],
                    input.window,
                    &grid(),
                    &c,
                    &mut timing()
                )
                .is_err()
            );
            assert_eq!(c.used_bytes(), 0);
        }
        gpu.allocation_failure = false;
        gpu.command_failure = false;
        gpu.cancel_after_submit = false;
        let c = TerrainReadControl::new(100).unwrap();
        assert!(matches!(
            execute(
                &mut gpu,
                &op,
                &[&input],
                input.window,
                &grid(),
                &c,
                &mut timing()
            ),
            Err(ExecutionError::Terrain(
                crate::TerrainReadError::BudgetExceeded { .. }
            ))
        ));
        assert_eq!(c.used_bytes(), 0);
        compare(&mut gpu, &op, &[&input]);
    }
}
