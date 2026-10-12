//! Shared Gaussian V1 support and weights, independent of the scalar's meaning.
//!
//! The separable 2D kernel has square support. Its wrappers own convolution,
//! boundary/mask handling and the Elevation or ScalarShade output type. All
//! declared support cells remain mask dependencies even if a weight underflows.
use crate::{TerrainMemoryReservation, TerrainReadControl, TerrainReadError, provider::buffer};

type Result<T> = std::result::Result<T, TerrainReadError>;
/// An admission limit, never permission to reduce the requested support.
pub const MAX_GAUSSIAN_RADIUS_CELLS: u32 = 256;

fn invalid(message: &str) -> TerrainReadError {
    TerrainReadError::InvalidConfiguration(message.into())
}

/// Validated, allocation-free conversion of durable metre parameters to cells.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GaussianSupportV1 {
    radius_cells: u32,
    sigma_cells: f64,
}
impl GaussianSupportV1 {
    pub fn resolve(sigma_m: f64, truncate_sigma: f64, resolution_m: f64) -> Result<Self> {
        if !sigma_m.is_finite()
            || sigma_m <= 0.0
            || !truncate_sigma.is_finite()
            || truncate_sigma <= 0.0
            || truncate_sigma > 8.0
            || !resolution_m.is_finite()
            || resolution_m <= 0.0
        {
            return Err(invalid(
                "Gaussian V1 needs positive finite sigma/cell size and truncation in (0,8]",
            ));
        }
        let sigma_cells = sigma_m / resolution_m;
        let radius = (sigma_cells * truncate_sigma).ceil();
        if !sigma_cells.is_finite()
            || sigma_cells <= 0.0
            || !radius.is_finite()
            || !(1.0..=f64::from(MAX_GAUSSIAN_RADIUS_CELLS)).contains(&radius)
        {
            return Err(invalid(
                "Gaussian V1 support is unrepresentable or exceeds the 256-cell radius limit; choose a supported grid/parameter pair",
            ));
        }
        Ok(Self {
            radius_cells: radius as u32,
            sigma_cells,
        })
    }
    pub fn radius_cells(self) -> u32 {
        self.radius_cells
    }
    pub fn weight_count(self) -> usize {
        (2 * self.radius_cells + 1) as usize
    }
}

/// One job's symmetric weights and their accounting lease. This is deliberately
/// not Clone: retaining/copying weight storage must retain/charge its allocation.
#[derive(Debug)]
pub struct GaussianKernelV1 {
    support: GaussianSupportV1,
    weights: Vec<f64>,
    memory: TerrainMemoryReservation,
}
impl GaussianKernelV1 {
    pub fn new(support: GaussianSupportV1, control: &TerrainReadControl) -> Result<Self> {
        control.check_cancelled()?;
        let count = support.weight_count();
        let bytes = (count * size_of::<f64>()) as u64;
        let memory = control.reserve_bytes(bytes)?;
        let mut weights = buffer(count)?;
        let actual_bytes = (weights.capacity() * size_of::<f64>()) as u64;
        if actual_bytes > memory.bytes() {
            return Err(TerrainReadError::BudgetExceeded {
                requested: actual_bytes,
                available: memory.bytes(),
            });
        }
        // Generate left to right. abs(offset) gives bit-identical symmetric
        // weights; the centre is exactly one, even for a very narrow kernel.
        for index in 0..count {
            if index.is_multiple_of(32) {
                control.check_cancelled()?;
            }
            let offset = (index as i64 - i64::from(support.radius_cells)).unsigned_abs();
            let distance = offset as f64 / support.sigma_cells;
            let weight = (-0.5 * distance * distance).exp();
            weights.push(weight);
        }
        // This fixed left-to-right order is part of the numeric definition.
        // The centre bounds the sum away from zero; each weight is in [0,1].
        let sum: f64 = weights.iter().sum();
        for weight in &mut weights {
            *weight /= sum;
        }
        control.check_cancelled()?;
        Ok(Self {
            support,
            weights,
            memory,
        })
    }
    pub fn support(&self) -> GaussianSupportV1 {
        self.support
    }
    /// f64 canonical CPU weights, indexed from -radius through +radius.
    /// A Metal wrapper must explicitly admit/charge its converted table and
    /// compare its output against the CPU reference under its declared gate.
    pub fn weights(&self) -> &[f64] {
        &self.weights
    }
    pub fn reserved_bytes(&self) -> u64 {
        self.memory.bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn support_is_ground_unit_and_exactly_bounded() {
        let support = GaussianSupportV1::resolve(15.0, 3.0, 10.0).unwrap();
        assert_eq!(support.radius_cells(), 5);
        assert_eq!(support.weight_count(), 11);
        assert_eq!(
            GaussianSupportV1::resolve(150.0, 3.0, 100.0).unwrap(),
            support
        );
        assert_eq!(
            GaussianSupportV1::resolve(256.0, 1.0, 1.0)
                .unwrap()
                .weight_count(),
            513
        );
        assert!(GaussianSupportV1::resolve(256.01, 1.0, 1.0).is_err());
        for (sigma, truncate, cell) in [
            (0.0, 3.0, 1.0),
            (-1.0, 3.0, 1.0),
            (f64::NAN, 3.0, 1.0),
            (1.0, f64::INFINITY, 1.0),
            (1.0, 8.01, 1.0),
            (1.0, 0.0, 1.0),
            (1.0, 3.0, 0.0),
            (f64::MAX, 8.0, f64::MIN_POSITIVE),
            (f64::MIN_POSITIVE, 1.0, f64::MAX),
        ] {
            assert!(GaussianSupportV1::resolve(sigma, truncate, cell).is_err());
        }
    }
    #[test]
    fn kernel_matches_independent_three_tap_oracle_and_retains_lease() {
        let control = TerrainReadControl::new(4096).unwrap();
        let support = GaussianSupportV1::resolve(1.0, 1.0, 1.0).unwrap();
        let kernel = GaussianKernelV1::new(support, &control).unwrap();
        // Independently tabulated normalized exp(-.5), 1, exp(-.5).
        let expected = [0.274068619061197, 0.451862761877606, 0.274068619061197];
        for (&actual, expected) in kernel.weights().iter().zip(expected) {
            assert!((actual - expected).abs() < 1e-15);
        }
        assert_eq!(kernel.weights()[0].to_bits(), kernel.weights()[2].to_bits());
        assert_eq!(kernel.support(), support);
        assert_eq!(control.used_bytes(), kernel.reserved_bytes());
        assert_eq!(control.used_bytes(), 24);
        drop(kernel);
        assert_eq!(control.used_bytes(), 0);
    }
    #[test]
    fn all_supported_kernels_are_finite_symmetric_and_normalized() {
        let control = TerrainReadControl::new(8192).unwrap();
        for (sigma, truncate) in [(1e-100, 3.0), (0.75, 3.0), (25.0, 8.0), (256.0, 1.0)] {
            let kernel = GaussianKernelV1::new(
                GaussianSupportV1::resolve(sigma, truncate, 1.0).unwrap(),
                &control,
            )
            .unwrap();
            assert!(kernel.weights().iter().all(|v| v.is_finite() && *v >= 0.0));
            assert!((kernel.weights().iter().sum::<f64>() - 1.0).abs() < 2e-14);
            for (a, b) in kernel.weights().iter().zip(kernel.weights().iter().rev()) {
                assert_eq!(a.to_bits(), b.to_bits());
            }
        }
        assert_eq!(control.used_bytes(), 0);
    }
    #[test]
    fn budget_and_cancel_fail_without_retained_storage() {
        let support = GaussianSupportV1::resolve(1.0, 1.0, 1.0).unwrap();
        let tight = TerrainReadControl::new(23).unwrap();
        assert!(matches!(
            GaussianKernelV1::new(support, &tight),
            Err(TerrainReadError::BudgetExceeded { .. })
        ));
        assert_eq!(tight.used_bytes(), 0);
        let cancelled = TerrainReadControl::new(1024).unwrap();
        cancelled.cancel();
        assert!(matches!(
            GaussianKernelV1::new(support, &cancelled),
            Err(TerrainReadError::Cancelled)
        ));
        assert_eq!(cancelled.used_bytes(), 0);
    }
}
