use super::{ElevationSample, IlluminationSample, Result, Sum, invalid, poll, sample};
use crate::{TerrainMemoryReservation, TerrainReadControl, TerrainReadError, provider::buffer};
use carto_core::terrain::{TerrainHorizonSamplingV1, TerrainQuality};

/// Fixed host address/quantization contract shared by CPU and native kernels.
/// All four donors at [dx,dy] + [(0,0),(1,0),(0,1),(1,1)] are dependencies,
/// even when a fractional coefficient is exactly zero.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HorizonSampleV1 {
    pub dx: i32,
    pub dy: i32,
    pub fraction: [f32; 2],
    pub distance_m: f64,
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HorizonSupportV1 {
    radius_m: f64,
    resolution_m: f64,
    sampling: TerrainHorizonSamplingV1,
    radial_count: u16,
    // left,right,top,bottom from actual declared donor addresses.
    insets: [u32; 4],
}
impl HorizonSupportV1 {
    /// Quality selection is explicit and independent of viewport/DPI. This seam
    /// takes the shared enum and does not depend on an executor options record.
    pub fn for_quality(
        radius_m: f64,
        preview: TerrainHorizonSamplingV1,
        final_sampling: TerrainHorizonSamplingV1,
        quality: TerrainQuality,
        resolution_m: f64,
    ) -> Result<Self> {
        preview
            .validate_nested(final_sampling, radius_m)
            .map_err(|e| invalid(&e.to_string()))?;
        Self::resolve(
            radius_m,
            match quality {
                TerrainQuality::Preview => preview,
                TerrainQuality::Final => final_sampling,
            },
            resolution_m,
        )
    }
    pub fn resolve(
        radius_m: f64,
        sampling: TerrainHorizonSamplingV1,
        resolution_m: f64,
    ) -> Result<Self> {
        let radial_count = sampling
            .sample_count(radius_m)
            .map_err(|e| invalid(&e.to_string()))?;
        let cells = radius_m / resolution_m;
        if !resolution_m.is_finite()
            || resolution_m <= 0.0
            || !cells.is_finite()
            || cells <= 0.0
            || cells > 512.0
        {
            return Err(invalid(
                "sky-view radius must span a representable positive distance of at most 512 processing cells",
            ));
        }
        let mut value = Self {
            radius_m,
            resolution_m,
            sampling,
            radial_count,
            insets: [0; 4],
        };
        for direction in 0..sampling.directions {
            // Each ray is monotone in both donor coordinates, so its endpoint
            // bounds every radial sample. At most 64 iterations before planning.
            {
                let s = value.position(direction, radial_count)?;
                value.insets[0] = value.insets[0].max((-s.dx).max(0) as u32);
                value.insets[1] = value.insets[1].max((s.dx + 1).max(0) as u32);
                value.insets[2] = value.insets[2].max((-s.dy).max(0) as u32);
                value.insets[3] = value.insets[3].max((s.dy + 1).max(0) as u32);
            }
        }
        Ok(value)
    }
    fn position(self, direction: u16, radial: u16) -> Result<HorizonSampleV1> {
        let quarter = self.sampling.directions / 4;
        let (east, north) = if direction.is_multiple_of(quarter) {
            match direction / quarter {
                0 => (0.0, 1.0),
                1 => (1.0, 0.0),
                2 => (0.0, -1.0),
                _ => (-1.0, 0.0),
            }
        } else {
            ((f64::from(direction) / f64::from(self.sampling.directions)) * std::f64::consts::TAU)
                .sin_cos()
        };
        let distance_m = self
            .sampling
            .distance_m(radial, self.radius_m)
            .map_err(|e| invalid(&e.to_string()))?;
        let dc = distance_m / self.resolution_m;
        let x = dc * east;
        let y = -dc * north;
        if !distance_m.is_finite()
            || distance_m <= 0.0
            || !(1.0 / distance_m).is_finite()
            || !dc.is_finite()
            || dc == 0.0
            || !x.is_finite()
            || !y.is_finite()
        {
            return Err(invalid(
                "sky-view radial distance/address is unrepresentable",
            ));
        }
        let dx = x.floor();
        let dy = y.floor();
        Ok(HorizonSampleV1 {
            dx: dx as i32,
            dy: dy as i32,
            fraction: [(x - dx) as f32, (y - dy) as f32],
            distance_m,
        })
    }
    pub fn insets(self) -> [u32; 4] {
        self.insets
    }
    pub fn sampling(self) -> TerrainHorizonSamplingV1 {
        self.sampling
    }
    pub fn radial_count(self) -> u16 {
        self.radial_count
    }
    pub fn sample_count(self) -> usize {
        usize::from(self.sampling.directions) * usize::from(self.radial_count)
    }
    pub fn contributors_per_output(self) -> u64 {
        1 + self.sample_count() as u64 * 4
    }
}
#[derive(Debug)]
pub struct HorizonSkyViewKernelV1 {
    support: HorizonSupportV1,
    samples: Vec<HorizonSampleV1>,
    memory: TerrainMemoryReservation,
    control: TerrainReadControl,
}
impl HorizonSkyViewKernelV1 {
    pub fn new(support: HorizonSupportV1, control: &TerrainReadControl) -> Result<Self> {
        let count = support.sample_count();
        let memory = control.reserve_bytes((count * size_of::<HorizonSampleV1>()) as u64)?;
        let mut samples = buffer(count)?;
        if (samples.capacity() * size_of::<HorizonSampleV1>()) as u64 > memory.bytes() {
            return Err(TerrainReadError::BudgetExceeded {
                requested: (samples.capacity() * size_of::<HorizonSampleV1>()) as u64,
                available: memory.bytes(),
            });
        }
        for direction in 0..support.sampling.directions {
            for radial in 1..=support.radial_count {
                poll(control, samples.len())?;
                samples.push(support.position(direction, radial)?);
            }
        }
        control.check_cancelled()?;
        Ok(Self {
            support,
            samples,
            memory,
            control: control.clone(),
        })
    }
    pub fn support(&self) -> HorizonSupportV1 {
        self.support
    }
    pub fn samples(&self) -> &[HorizonSampleV1] {
        &self.samples
    }
    pub fn reserved_bytes(&self) -> u64 {
        self.memory.bytes()
    }
    pub fn evaluate(
        &self,
        x: i64,
        y: i64,
        control: &TerrainReadControl,
        mut read: impl FnMut(i64, i64) -> Result<Option<ElevationSample>>,
    ) -> Result<Option<IlluminationSample>> {
        if !control.same_job(&self.control) {
            return Err(invalid(
                "illumination table belongs to a different job or memory ledger",
            ));
        }
        control.check_cancelled()?;
        let Some(centre) = sample(&mut read, x, y, 0, 0)? else {
            return Ok(None);
        };
        let mut filled = centre.filled;
        let mut sky = Sum::default();
        for (direction, ray) in self
            .samples
            .chunks_exact(usize::from(self.support.radial_count))
            .enumerate()
        {
            let mut horizon = 0.0_f64;
            for (radial, s) in ray.iter().enumerate() {
                // Four donors per sample, cancellation no later than 1024 reads.
                poll(control, direction * ray.len() + radial)?;
                let mut z = [0.0; 4];
                for (i, (dx, dy)) in [(0, 0), (1, 0), (0, 1), (1, 1)].into_iter().enumerate() {
                    let Some(value) = sample(&mut read, x, y, s.dx + dx, s.dy + dy)? else {
                        return Ok(None);
                    };
                    z[i] = f64::from(value.metres);
                    filled |= value.filled;
                }
                let [fx, fy] = s.fraction.map(f64::from);
                // One final f32 sample, with exact DC and fixed nested order.
                let top = z[0] + fx * (z[1] - z[0]);
                let bottom = z[2] + fx * (z[3] - z[2]);
                let interpolated = (top + fy * (bottom - top)) as f32;
                if !interpolated.is_finite() {
                    return Err(invalid("sky-view interpolated elevation is nonfinite"));
                }
                let delta = f64::from(interpolated) - f64::from(centre.metres);
                let slope = delta / s.distance_m;
                if !slope.is_finite() || (delta != 0.0 && slope == 0.0) {
                    return Err(invalid("sky-view horizon slope is unrepresentable"));
                }
                horizon = horizon.max(slope);
            }
            // Algebraically 1-h/hypot(1,h), without subtractive cancellation or
            // overflowing the product hypot*(hypot+h). Positive horizons cannot
            // silently become a fabricated zero later amplified by a tone curve.
            let length = 1.0_f64.hypot(horizon);
            let inverse = 1.0 / length;
            let visible = (inverse / (1.0 + horizon / length)) * inverse;
            if !visible.is_finite() || visible == 0.0 {
                return Err(invalid(
                    "positive sky visibility underflow; use representable physical heights/distances",
                ));
            }
            sky.add(visible);
        }
        let value =
            (sky.get() / f64::from(self.support.sampling.directions)).clamp(0.0, 1.0) as f32;
        if value == 0.0 {
            return Err(invalid(
                "positive sky visibility is below representable output range",
            ));
        }
        control.check_cancelled()?;
        Ok(Some(IlluminationSample { value, filled }))
    }
}
