use super::{ElevationSample, IlluminationSample, Result, Sum, invalid, pair_delta, poll, sample};
use crate::{
    HillshadeParams, TerrainMemoryReservation, TerrainReadControl, TerrainReadError,
    provider::buffer,
    shading::{horn_derivatives_v1, wrapped_azimuth},
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LocalLightParametersV1 {
    pub radius_m: f64,
    pub curvature_scale_per_m: f64,
    pub azimuth_deg: f64,
    pub altitude_deg: f64,
    pub z_factor: f64,
    pub max_turn_deg: f64,
    pub strength: f64,
}
impl LocalLightParametersV1 {
    pub fn validate(self) -> Result<()> {
        if !self.radius_m.is_finite()
            || self.radius_m <= 0.0
            || !self.curvature_scale_per_m.is_finite()
            || self.curvature_scale_per_m <= 0.0
            || !self.azimuth_deg.is_finite()
            || !(0.0..=90.0).contains(&self.altitude_deg)
            || self.altitude_deg == 0.0
            || !self.z_factor.is_finite()
            || self.z_factor <= 0.0
            || !(-45.0..=45.0).contains(&self.max_turn_deg)
            || !(0.0..=1.0).contains(&self.strength)
        {
            return Err(invalid(
                "local light requires finite positive radius/curvature scale/z-factor, altitude in (0,90], signed turn in [-45,45] and strength in [0,1]",
            ));
        }
        Ok(())
    }
    pub fn adjusted(self) -> bool {
        self.strength != 0.0 && self.max_turn_deg != 0.0
    }
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LocalLightSupportV1 {
    radius_cells: u32,
    resolution_m: f64,
    adjusted: bool,
}
impl LocalLightSupportV1 {
    pub fn resolve(parameters: LocalLightParametersV1, resolution_m: f64) -> Result<Self> {
        parameters.validate()?;
        if !resolution_m.is_finite() || resolution_m <= 0.0 {
            return Err(invalid(
                "local light requires a positive finite metric cell size",
            ));
        }
        let adjusted = parameters.adjusted();
        let cells = if adjusted {
            (parameters.radius_m / resolution_m).ceil()
        } else {
            1.0
        };
        if !cells.is_finite()
            || !(1.0..=64.0).contains(&cells)
            || !(cells * resolution_m).is_finite()
        {
            return Err(invalid(
                "local light support must be representable and at most 64 processing cells; choose a supported radius/grid pair",
            ));
        }
        Ok(Self {
            radius_cells: cells as u32,
            resolution_m,
            adjusted,
        })
    }
    pub fn radius_cells(self) -> u32 {
        self.radius_cells
    }
    pub fn effective_radius_m(self) -> f64 {
        f64::from(self.radius_cells) * self.resolution_m
    }
    pub fn contributors_per_output(self) -> u64 {
        if self.adjusted {
            u64::from(2 * self.radius_cells + 1).pow(2) + 9
        } else {
            9
        }
    }
}
#[derive(Debug)]
struct Coefficient {
    dx: i32,
    dy: i32,
    // Integer-valued normalized quadratic numerators: n*i²-sum(i²), n*j²-sum(j²), i*j.
    // Integer basis retains symmetry before the final denominator division.
    weights: [f64; 3],
}
#[derive(Debug)]
pub struct LocalLightKernelV1 {
    parameters: LocalLightParametersV1,
    support: LocalLightSupportV1,
    pairs: Vec<Coefficient>,
    denominators: [f64; 3],
    memory: TerrainMemoryReservation,
    control: TerrainReadControl,
}
impl LocalLightKernelV1 {
    pub fn new(
        parameters: LocalLightParametersV1,
        resolution_m: f64,
        control: &TerrainReadControl,
    ) -> Result<Self> {
        let support = LocalLightSupportV1::resolve(parameters, resolution_m)?;
        let r = support.radius_cells as i32;
        let n = 2 * r + 1;
        let count = if support.adjusted {
            ((n * n - 1) / 2) as usize
        } else {
            0
        };
        let memory = control.reserve_bytes((count * size_of::<Coefficient>()) as u64)?;
        let mut pairs = buffer(count)?;
        if (pairs.capacity() * size_of::<Coefficient>()) as u64 > memory.bytes() {
            return Err(TerrainReadError::BudgetExceeded {
                requested: (pairs.capacity() * size_of::<Coefficient>()) as u64,
                available: memory.bytes(),
            });
        }
        let s2: i64 = (-r..=r).map(|i| i64::from(i).pow(2)).sum();
        let denominator_a = f64::from(n)
            * (-r..=r)
                .map(|i| (i64::from(n) * i64::from(i).pow(2) - s2).pow(2) as f64)
                .sum::<f64>();
        let denominators = [
            denominator_a / (2.0 * f64::from(n)),
            denominator_a / (2.0 * f64::from(n)),
            (s2 * s2) as f64,
        ];
        if support.adjusted {
            for dy in -r..=0 {
                for dx in -r..=r {
                    if dy == 0 && dx >= 0 {
                        break;
                    }
                    poll(control, pairs.len())?;
                    pairs.push(Coefficient {
                        dx,
                        dy,
                        weights: [
                            (i64::from(n) * i64::from(dx).pow(2) - s2) as f64,
                            (i64::from(n) * i64::from(dy).pow(2) - s2) as f64,
                            -f64::from(dx) * f64::from(dy),
                        ],
                    });
                }
            }
        }
        control.check_cancelled()?;
        Ok(Self {
            parameters,
            support,
            pairs,
            denominators,
            memory,
            control: control.clone(),
        })
    }
    pub fn support(&self) -> LocalLightSupportV1 {
        self.support
    }
    pub fn reserved_bytes(&self) -> u64 {
        self.memory.bytes()
    }
    /// The exact integer basis shared with the native implementation. The
    /// denominator is kept separate so no f32 coefficients destroy cancellation.
    #[cfg(any(target_os = "macos", test))]
    pub(crate) fn coefficients(&self) -> impl ExactSizeIterator<Item = (i32, i32, [f64; 3])> + '_ {
        self.pairs.iter().map(|p| (p.dx, p.dy, p.weights))
    }
    #[cfg(any(target_os = "macos", test))]
    pub(crate) fn denominators(&self) -> [f64; 3] {
        self.denominators
    }
    /// Returns Hessian [east-east, north-north, east-north] in inverse metres.
    /// Every box sample is a validity/provenance dependency, including zero weights.
    pub fn hessian_at(
        &self,
        x: i64,
        y: i64,
        control: &TerrainReadControl,
        mut read: impl FnMut(i64, i64) -> Result<Option<ElevationSample>>,
    ) -> Result<Option<([f64; 3], bool)>> {
        if !control.same_job(&self.control) {
            return Err(invalid(
                "illumination table belongs to a different job or memory ledger",
            ));
        }
        control.check_cancelled()?;
        let Some(centre) = sample(&mut read, x, y, 0, 0)? else {
            return Ok(None);
        };
        let mut sums = [Sum::default(), Sum::default(), Sum::default()];
        let mut filled = centre.filled;
        for (i, coefficient) in self.pairs.iter().enumerate() {
            poll(control, i)?;
            let Some(a) = sample(&mut read, x, y, coefficient.dx, coefficient.dy)? else {
                return Ok(None);
            };
            let Some(b) = sample(&mut read, x, y, -coefficient.dx, -coefficient.dy)? else {
                return Ok(None);
            };
            filled |= a.filled || b.filled;
            let delta = pair_delta(a.metres, b.metres, centre.metres);
            for (sum, weight) in sums.iter_mut().zip(coefficient.weights) {
                sum.add(weight * delta);
            }
        }
        let mut hessian = [0.0; 3];
        for ((result, sum), denominator) in hessian.iter_mut().zip(sums).zip(self.denominators) {
            let numerator = sum.get();
            *result =
                ((numerator / denominator) / self.support.resolution_m) / self.support.resolution_m;
            if !result.is_finite() || (numerator != 0.0 && *result == 0.0) {
                return Err(invalid(
                    "local curvature exceeds representable inverse metres",
                ));
            }
        }
        Ok(Some((hessian, filled)))
    }
    /// Stable bounded signed azimuth adjustment, independent of lighting z-factor.
    pub fn turn_degrees(&self, hessian: [f64; 3]) -> Result<f64> {
        if !hessian.iter().all(|v| v.is_finite()) {
            return Err(invalid("local Hessian must be finite"));
        }
        if !self.support.adjusted {
            return Ok(0.0);
        }
        let scale = hessian.iter().fold(0.0_f64, |a, v| a.max(v.abs()));
        if scale == 0.0 {
            return Ok(0.0);
        }
        let normalized = hessian.map(|v| v / scale);
        if hessian
            .into_iter()
            .zip(normalized)
            .any(|(v, n)| v != 0.0 && n == 0.0)
        {
            return Err(invalid("local curvature normalization underflow"));
        }
        let [a, b, c] = normalized;
        let kxx = a * a + c * c;
        let kyy = b * b + c * c;
        let kxy = c * (a + b);
        let t = kxx + kyy;
        let q = (kxx - kyy).hypot(2.0 * kxy);
        let root = t.sqrt();
        let ratio = self.parameters.curvature_scale_per_m / scale;
        let confidence = if ratio.is_finite() {
            root / (root + ratio)
        } else {
            let small = (scale / self.parameters.curvature_scale_per_m) * root;
            small / (1.0 + small)
        };
        if confidence == 0.0 || !confidence.is_finite() {
            return Err(invalid("local curvature confidence is unrepresentable"));
        }
        let (east, north) = wrapped_azimuth(self.parameters.azimuth_deg)?
            .to_radians()
            .sin_cos();
        let weight = ((q
            - ((kxx - kyy) * (east * east - north * north) + 4.0 * kxy * east * north))
            / (2.0 * t))
            .clamp(0.0, 1.0);
        let turn = self.parameters.max_turn_deg * self.parameters.strength * confidence * weight;
        if !turn.is_finite() {
            return Err(invalid("local azimuth adjustment is unrepresentable"));
        }
        Ok(turn)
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
        let (turn, mut filled) = if self.support.adjusted {
            let Some((hessian, filled)) = self.hessian_at(x, y, control, &mut read)? else {
                return Ok(None);
            };
            (self.turn_degrees(hessian)?, filled)
        } else {
            (0.0, false)
        };
        let mut samples = [0.0; 9];
        for dy in -1..=1 {
            for dx in -1..=1 {
                let Some(value) = sample(&mut read, x, y, dx, dy)? else {
                    return Ok(None);
                };
                samples[((dy + 1) * 3 + dx + 1) as usize] = value.metres;
                filled |= value.filled;
            }
        }
        let azimuth = if turn == 0.0 {
            self.parameters.azimuth_deg
        } else {
            wrapped_azimuth(self.parameters.azimuth_deg)? + turn
        };
        let value =
            horn_derivatives_v1(samples, self.support.resolution_m)?.classic(HillshadeParams {
                azimuth_deg: azimuth,
                altitude_deg: self.parameters.altitude_deg,
                z_factor: self.parameters.z_factor,
            })? as f32;
        control.check_cancelled()?;
        Ok(Some(IlluminationSample { value, filled }))
    }
}
