//! Deterministic sampling in absolute source pixel-corner coordinates.
use crate::{TerrainMemoryReservation, TerrainReadControl, TerrainReadError};
use carto_core::terrain::FootprintCubicV1;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MappedFootprint {
    pub center: [f64; 2],
    /// Top-left, top-right, bottom-right, bottom-left.
    pub corners: [[f64; 2]; 4],
    /// Top, right, bottom, left.
    pub edge_midpoints: [[f64; 2]; 4],
}

fn kernel(distance: f64) -> f64 {
    let t = distance.abs();
    if t < 1.0 {
        (1.5 * t - 2.5) * t * t + 1.0
    } else if t < 2.0 {
        ((-0.5 * t + 2.5) * t - 4.0) * t + 2.0
    } else {
        0.0
    }
}

fn axes(
    footprint: &MappedFootprint,
    policy: &FootprintCubicV1,
) -> Result<[f64; 2], TerrainReadError> {
    policy
        .validate()
        .map_err(|e| TerrainReadError::InvalidConfiguration(e.to_string()))?;
    if footprint
        .corners
        .iter()
        .chain(&footprint.edge_midpoints)
        .chain(std::iter::once(&footprint.center))
        .flatten()
        .any(|x| !x.is_finite() || x.abs() >= (1u64 << 52) as f64)
    {
        return Err(TerrainReadError::InvalidTransform(
            "source coordinates must be finite with exactly representable integer support".into(),
        ));
    }
    let corners = &footprint.corners;
    let mut orientation = 0.0f64;
    for i in 0..4 {
        let a = corners[i];
        let b = corners[(i + 1) % 4];
        let c = corners[(i + 2) % 4];
        let cross = (b[0] - a[0]) * (c[1] - b[1]) - (b[1] - a[1]) * (c[0] - b[0]);
        if !cross.is_finite()
            || cross == 0.0
            || (orientation != 0.0 && cross.signum() != orientation)
        {
            return Err(TerrainReadError::InvalidTransform(
                "mapped pixel corners are degenerate or folded".into(),
            ));
        }
        orientation = cross.signum();
    }
    let mut widths = [1.0f64; 2];
    for axis in 0..2 {
        let mean = corners.iter().map(|p| p[axis]).sum::<f64>() / 4.0;
        let mut residual = (footprint.center[axis] - mean).abs();
        for i in 0..4 {
            residual = residual.max(
                (footprint.edge_midpoints[i][axis]
                    - (corners[i][axis] + corners[(i + 1) % 4][axis]) / 2.0)
                    .abs(),
            );
        }
        if residual > policy.max_stencil_residual_px {
            return Err(TerrainReadError::UnsupportedFootprint(format!(
                "nine-point distortion {residual} source pixels exceeds configured limit {}",
                policy.max_stencil_residual_px
            )));
        }
        let points = corners
            .iter()
            .chain(&footprint.edge_midpoints)
            .chain(std::iter::once(&footprint.center));
        let (lo, hi) = points.fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| {
            (lo.min(p[axis]), hi.max(p[axis]))
        });
        widths[axis] = (hi - lo).max(1.0);
    }
    Ok(widths)
}

fn support(q: f64, width: f64, limit: u32) -> Result<(i64, i64), TerrainReadError> {
    let first = (q - 2.0 * width).floor() + 1.0;
    let last = (q + 2.0 * width).ceil() - 1.0;
    if !first.is_finite()
        || !last.is_finite()
        || first.abs().max(last.abs()) >= (1u64 << 52) as f64
        || last < first
        || last - first + 1.0 > f64::from(limit)
    {
        return Err(TerrainReadError::UnsupportedFootprint(format!(
            "cubic support at width {width} exceeds the {limit}-sample axis cap; choose a finer processing grid or explicit preprocessing"
        )));
    }
    Ok((first as i64, last as i64))
}

/// Reusable physical axis-weight storage for a window of source samples. Its
/// native/host lease lives as long as the vectors, rather than crossing the host
/// callback boundary for every processing cell. Numeric support and work caps
/// are identical to the standalone sampler.
#[derive(Default)]
pub struct FootprintCubicSampler {
    scratch: Option<WeightScratch>,
}
struct WeightScratch {
    xs: Vec<f64>,
    ys: Vec<f64>,
    control: TerrainReadControl,
    // Fields drop in declaration order: physical buffers precede accounting.
    _memory: TerrainMemoryReservation,
    _extra: Option<TerrainMemoryReservation>,
}
impl FootprintCubicSampler {
    fn weights(
        &mut self,
        nx: usize,
        ny: usize,
        control: &TerrainReadControl,
    ) -> Result<&mut WeightScratch, TerrainReadError> {
        if self.scratch.as_ref().is_none_or(|scratch| {
            !scratch.control.same_resource_owner(control)
                || scratch.xs.capacity() < nx
                || scratch.ys.capacity() < ny
        }) {
            // Previous weights are dead before this sample; release their
            // physical storage before admitting a larger replacement.
            self.scratch = None;
            let bytes = ((nx + ny) * size_of::<f64>()) as u64;
            let memory = control.reserve_bytes(bytes)?;
            let xs = crate::provider::buffer(nx)?;
            let ys = crate::provider::buffer(ny)?;
            let actual = ((xs.capacity() + ys.capacity()) * size_of::<f64>()) as u64;
            let extra = (actual > bytes)
                .then(|| control.reserve_bytes(actual - bytes))
                .transpose()?;
            self.scratch = Some(WeightScratch {
                xs,
                ys,
                control: control.clone(),
                _memory: memory,
                _extra: extra,
            });
        }
        let scratch = self.scratch.as_mut().expect("weights admitted");
        scratch.xs.clear();
        scratch.ys.clear();
        Ok(scratch)
    }

    /// The callback returns finite decoded metres or semantic missing support.
    /// Transport, cancellation and resource failures propagate as errors.
    pub fn sample(
        &mut self,
        footprint: &MappedFootprint,
        policy: &FootprintCubicV1,
        control: &TerrainReadControl,
        read: impl FnMut(i64, i64) -> Result<Option<f64>, TerrainReadError>,
    ) -> Result<Option<f32>, TerrainReadError> {
        sample_with_scratch(self, footprint, policy, control, read)
    }
}

fn sample_with_scratch(
    sampler: &mut FootprintCubicSampler,
    footprint: &MappedFootprint,
    policy: &FootprintCubicV1,
    control: &TerrainReadControl,
    mut read: impl FnMut(i64, i64) -> Result<Option<f64>, TerrainReadError>,
) -> Result<Option<f32>, TerrainReadError> {
    control.check_cancelled()?;
    let [ax, ay] = axes(footprint, policy)?;
    let q = footprint.center[0] - 0.5;
    let r = footprint.center[1] - 0.5;
    let (x0, x1) = support(q, ax, policy.max_axis_samples)?;
    let (y0, y1) = support(r, ay, policy.max_axis_samples)?;
    let nx = (x1 - x0 + 1) as u64;
    let ny = (y1 - y0 + 1) as u64;
    if nx
        .checked_mul(ny)
        .is_none_or(|count| count > policy.max_contributors)
    {
        return Err(TerrainReadError::UnsupportedFootprint("cubic contributor count exceeds configured cap; choose a finer processing grid or explicit preprocessing".into()));
    }
    let center = read(
        footprint.center[0].floor() as i64,
        footprint.center[1].floor() as i64,
    )?;
    match center {
        None => return Ok(None),
        Some(value) if !value.is_finite() => {
            return Err(TerrainReadError::InvalidSource(
                "valid decoded elevation is not finite".into(),
            ));
        }
        _ => {}
    }
    let scratch = sampler.weights(nx as usize, ny as usize, control)?;
    let (xs, ys) = (&mut scratch.xs, &mut scratch.ys);
    for x in x0..=x1 {
        if (x - x0) % 4096 == 0 {
            control.check_cancelled()?;
        }
        xs.push(kernel((q - x as f64) / ax) / ax);
    }
    for y in y0..=y1 {
        if (y - y0) % 4096 == 0 {
            control.check_cancelled()?;
        }
        ys.push(kernel((r - y as f64) / ay) / ay);
    }
    let denominator = xs.iter().sum::<f64>() * ys.iter().sum::<f64>();
    if !denominator.is_finite() || denominator <= 0.0 {
        return Err(TerrainReadError::UnsupportedFootprint(
            "cubic normalization is nonpositive or nonfinite".into(),
        ));
    }
    let mut sum = 0.0;
    for (j, wy) in ys.iter().copied().enumerate() {
        control.check_cancelled()?;
        if wy == 0.0 {
            continue;
        }
        let mut row = 0.0;
        for (i, wx) in xs.iter().copied().enumerate() {
            if i % 4096 == 0 {
                control.check_cancelled()?;
            }
            if wx == 0.0 {
                continue;
            }
            let Some(value) = read(x0 + i as i64, y0 + j as i64)? else {
                return Ok(None);
            };
            if !value.is_finite() {
                return Err(TerrainReadError::InvalidSource(
                    "valid decoded elevation is not finite".into(),
                ));
            }
            row += wx * value;
        }
        sum += wy * row;
    }
    let value = (sum / denominator) as f32;
    if !value.is_finite() {
        return Err(TerrainReadError::InvalidSource(
            "resampled elevation is outside finite f32 range".into(),
        ));
    }
    Ok(Some(value))
}

/// Sample once. Callers traversing a source window should retain a sampler to
/// reuse its guarded scratch; this adapter retains existing standalone behavior.
pub fn footprint_cubic_v1(
    footprint: &MappedFootprint,
    policy: &FootprintCubicV1,
    control: &TerrainReadControl,
    read: impl FnMut(i64, i64) -> Result<Option<f64>, TerrainReadError>,
) -> Result<Option<f32>, TerrainReadError> {
    FootprintCubicSampler::default().sample(footprint, policy, control, read)
}
