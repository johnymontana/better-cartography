//! Conservative admission for the independent native kernels. No CPU output is
//! computed here. A rejected domain is an explicit backend limitation, never a
//! relaxed parity threshold or a changed validity classification.
use super::{LocalLightKernelV1, LocalLightParametersV1};

pub(crate) const NORMALIZED_ERROR_LIMIT: f64 = 1e-4;
const U: f64 = 1.0 / 16_777_216.0;
const INTEGER_LIMIT: u128 = 1u128 << 60;

#[derive(Clone, Copy, Debug)]
pub(crate) struct HeightRange {
    pub min: f64,
    pub max: f64,
    pub quantum_exponent: i32,
}
impl HeightRange {
    pub fn empty() -> Self {
        Self {
            min: f64::INFINITY,
            max: f64::NEG_INFINITY,
            quantum_exponent: 104,
        }
    }
    pub fn add(&mut self, value: f32) -> Result<(), String> {
        // Retain the existing physical Horn domain. Normal-only arithmetic is
        // also necessary for the Metal device's flush-to-zero behavior.
        if !value.is_finite() || (value != 0.0 && !(1e-10..=1e15).contains(&value.abs())) {
            return Err(
                "illumination samples require CPU outside the normal physical-Horn range".into(),
            );
        }
        self.min = self.min.min(f64::from(value));
        self.max = self.max.max(f64::from(value));
        if value != 0.0 {
            self.quantum_exponent = self.quantum_exponent.min(
                ((value.to_bits() >> 23) & 255) as i32 - 127 - 23
                    + ((value.to_bits() & 0x7f_ffff) | 0x80_0000).trailing_zeros() as i32,
            );
        }
        Ok(())
    }
    pub fn finish(mut self) -> Self {
        if self.min == f64::INFINITY {
            self.min = 0.0;
            self.max = 0.0;
        }
        if self.quantum_exponent == 104 {
            self.quantum_exponent = -23;
        }
        self
    }
    fn span(self) -> f64 {
        self.max - self.min
    }
    fn magnitude(self) -> f64 {
        self.min.abs().max(self.max.abs())
    }
}

pub(crate) fn split(value: f64) -> Result<[f32; 2], String> {
    let hi = value as f32;
    let lo = (value - f64::from(hi)) as f32;
    if !hi.is_finite() || (value != 0.0 && !hi.is_normal()) || (lo != 0.0 && !lo.is_normal()) {
        return Err("illumination coefficient requires CPU to retain normal precision".into());
    }
    Ok([hi, lo])
}
/// Decode exactly, without a rounded float-to-integer overflow decision.
fn integer_quanta(value: f32, exponent: i32) -> Result<i64, String> {
    if value == 0.0 {
        return Ok(0);
    }
    let bits = value.to_bits();
    let significand = u128::from((bits & 0x7f_ffff) | 0x80_0000);
    let shift = ((bits >> 23) & 255) as i32 - 127 - 23 - exponent;
    let magnitude = if shift > 60 {
        None
    } else if shift >= 0 {
        significand.checked_shl(shift as u32)
    } else {
        let right = (-shift) as u32;
        if right >= 24 || significand & ((1u128 << right) - 1) != 0 {
            None
        } else {
            Some(significand >> right)
        }
    }
    .filter(|v| *v <= INTEGER_LIMIT)
    .ok_or_else(|| {
        "local light height exponent span exceeds exact Metal integer conversion".to_string()
    })?;
    let result = magnitude as i64;
    Ok(if bits & 0x8000_0000 != 0 {
        -result
    } else {
        result
    })
}
#[derive(Debug)]
pub(crate) struct LocalAdmission {
    pub quantum_exponent: i32,
    pub factors: [[f32; 2]; 3],
    pub normalized_error_bound: f64,
}
/// Exact integer accumulation is admitted before any GPU allocation. Each
/// stored f32 is an integer multiple of 2^e; subtracting the centre removes the
/// common offset before the conservative coefficient-L1 overflow bound. The
/// integer sum is exact and retains exactly flat affine surfaces. Conversion
/// occurs only once per Hessian component, as a hi/lo pair.
pub(crate) fn local(
    kernel: &LocalLightKernelV1,
    parameters: LocalLightParametersV1,
    resolution: f64,
    heights: HeightRange,
) -> Result<LocalAdmission, String> {
    if !(1e-10..=1e10).contains(&resolution)
        || !(1e-10..=1e10).contains(&parameters.z_factor)
        || !(1e-20..=1e20).contains(&parameters.curvature_scale_per_m)
    {
        return Err("local light parameters exceed the admitted Metal range".into());
    }
    let quantum = 2.0f64.powi(heights.quantum_exponent);
    let minimum = integer_quanta(heights.min as f32, heights.quantum_exponent)?;
    let maximum = integer_quanta(heights.max as f32, heights.quantum_exponent)?;
    let range_quanta = (i128::from(maximum) - i128::from(minimum)) as u128;
    let mut l1 = [0u128; 3];
    for (_, _, weights) in kernel.coefficients() {
        for (sum, weight) in l1.iter_mut().zip(weights) {
            if weight.fract() != 0.0 || weight.abs() > i32::MAX as f64 {
                return Err("local light coefficient is not an exact native integer".into());
            }
            *sum += weight.abs() as u128;
        }
    }
    let mut factors = [[0.0; 2]; 3];
    let mut absolute_rounding: f64 = 0.0;
    for ((factor, denominator), sum) in factors.iter_mut().zip(kernel.denominators()).zip(l1) {
        let integer_bound = 2 * range_quanta * sum;
        if integer_bound > INTEGER_LIMIT {
            return Err(
                "local light curvature support exceeds the exact Metal integer accumulator".into(),
            );
        }
        let max_integer_sum = integer_bound as f64;
        let physical = ((quantum / denominator) / resolution) / resolution;
        if !(1e-25..=1e20).contains(&physical) {
            return Err("local light physical normalization needs CPU precision".into());
        }
        *factor = split(physical)?;
        let max_h = max_integer_sum * physical;
        // Nonzero exact integer numerator is at least one quantum. Keep both
        // Hessian normalization and squared tensor products out of FTZ range.
        if max_h > 1e25
            || (max_h > 0.0 && physical / max_h < 1e-15)
            || physical / parameters.curvature_scale_per_m < 1e-25
            || parameters.curvature_scale_per_m / max_h.max(physical) < 1e-25
        {
            return Err("local light tensor conditioning requires canonical CPU precision".into());
        }
        let split_residual = (physical - f64::from(factor[0]) - f64::from(factor[1])).abs();
        // Twofold final conversion/multiply: no N-dependent f32 accumulation.
        // Include the independent CPU compensated-f64 numerator/division error.
        absolute_rounding = absolute_rounding.max(
            32.0 * U * U * max_h + max_integer_sum * split_residual + 32.0 * f64::EPSILON * max_h,
        );
    }
    // For Frobenius R=||H||, the normalized alignment weight has derivative
    // norm <5/R (the deviator of H^T H has derivative norm <=2sqrt(2)R).
    // Multiplying R/(R+c) adds <1/(R+c), so the combined response is
    // <6/c-Lipschitz in Frobenius norm, or <12/c for a componentwise error.
    // Reserve 16/c for the regularized tensor response. Final f32 normalization/tensor/trig and Horn/Lambert receive a
    // separate conservative operation budget. Final H rounding is relative,
    // unlike numerator cancellation; 128U covers its bounded angular effect.
    let turn = parameters.max_turn_deg.to_radians().abs() * parameters.strength;
    let bound =
        2e-5 + turn * (128.0 * U + 16.0 * absolute_rounding / parameters.curvature_scale_per_m);
    if !bound.is_finite() || bound > NORMALIZED_ERROR_LIMIT * 0.5 {
        return Err("local light Metal error bound exceeds the normalized parity budget".into());
    }
    Ok(LocalAdmission {
        quantum_exponent: heights.quantum_exponent,
        factors,
        normalized_error_bound: bound,
    })
}

/// The shared donor table fixes addresses/fractions identically. Twofold
/// interpolation can disagree with the CPU's final f32 height by at most one
/// adjacent f32 spacing plus its arithmetic residual. Propagate that through
/// the nearest radial distance, max (1-Lipschitz), and the sky transfer whose
/// derivative magnitude is <=1. The positive transfer uses the reciprocal
/// form, so tall horizons cannot round a legitimate sky value down to zero.
pub(crate) fn horizon(heights: HeightRange, minimum_distance: f64) -> Result<f64, String> {
    let magnitude = heights.magnitude();
    let ulp = if magnitude == 0.0 {
        0.0
    } else {
        let value = magnitude as f32;
        f64::from(f32::from_bits(value.to_bits() + 1)) - f64::from(value)
    };
    let max_slope = heights.span() / minimum_distance;
    let interpolation = ulp + 64.0 * U * U * magnitude;
    let bound = interpolation / minimum_distance + 128.0 * U;
    if !minimum_distance.is_finite()
        || minimum_distance <= 0.0
        || max_slope > 1e10
        || !bound.is_finite()
        || bound > NORMALIZED_ERROR_LIMIT * 0.5
    {
        return Err("sky-view interpolation/height spacing exceeds the Metal normalized error budget; use CPU".into());
    }
    split(1.0 / minimum_distance)?;
    Ok(bound)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TerrainReadControl;
    fn parameters() -> LocalLightParametersV1 {
        LocalLightParametersV1 {
            radius_m: 2.,
            curvature_scale_per_m: 0.1,
            azimuth_deg: 315.,
            altitude_deg: 45.,
            z_factor: 1.,
            max_turn_deg: 30.,
            strength: 1.,
        }
    }
    #[test]
    fn local_integer_admission_retains_large_common_offsets_and_refuses_exponent_span() {
        let control = TerrainReadControl::new(1 << 20).unwrap();
        let p = parameters();
        let kernel = LocalLightKernelV1::new(p, 1., &control).unwrap();
        let mut range = HeightRange::empty();
        for v in [16_777_216., 16_777_218., 16_777_240.] {
            range.add(v).unwrap();
        }
        let admitted = local(&kernel, p, 1., range.finish()).unwrap();
        assert_eq!(admitted.quantum_exponent, 1);
        assert!(admitted.factors.iter().all(|factor| factor[0].is_normal()));
        assert!(admitted.normalized_error_bound < 1e-4);
        range.add(1e-10).unwrap();
        assert!(local(&kernel, p, 1., range.finish()).is_err());
    }
    #[test]
    fn integer_admission_checks_exact_dyadic_bits_at_conversion_boundary() {
        assert_eq!(integer_quanta(1.5, -1).unwrap(), 3);
        assert_eq!(integer_quanta(-64., 2).unwrap(), -16);
        assert_eq!(integer_quanta(-0., -23).unwrap(), 0);
        assert!(integer_quanta(1.5, 0).is_err());
        let boundary = 2.0f32.powi(60);
        assert_eq!(integer_quanta(boundary, 0).unwrap(), 1i64 << 60);
        assert!(integer_quanta(f32::from_bits(boundary.to_bits() + 1), 0).is_err());
        assert!(integer_quanta(1., -128).is_err());
    }

    #[test]
    fn sky_admission_preserves_strict_tolerance_instead_of_hiding_high_offset_rounding() {
        let mut range = HeightRange::empty();
        for v in [-100., 100.] {
            range.add(v).unwrap();
        }
        assert!(horizon(range.finish(), 30.).unwrap() < 1e-4);
        range.add(16_777_216.).unwrap();
        assert!(horizon(range.finish(), 30.).is_err());
        assert!(horizon(HeightRange::empty().finish(), 30.).is_ok());
    }
}
