//! Finite physical local-light and solid-angle sky-view V1 reference kernels.
//!
//! Tables own their job's memory leases. Addresses are integer offsets from an
//! absolute output cell, never tile-relative floating world coordinates. Missing
//! declared support invalidates the output; numeric/resource errors remain errors.
mod horizon;
mod local;
#[cfg(any(target_os = "macos", test))]
pub(crate) mod metal_admission;
use crate::{TerrainReadControl, TerrainReadError};
pub use horizon::{HorizonSampleV1, HorizonSkyViewKernelV1, HorizonSupportV1};
pub use local::{LocalLightKernelV1, LocalLightParametersV1, LocalLightSupportV1};
type Result<T> = std::result::Result<T, TerrainReadError>;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IlluminationSample {
    pub value: f32,
    pub filled: bool,
}
/// One valid, physical elevation value and its original/filled provenance.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ElevationSample {
    pub metres: f32,
    pub filled: bool,
}
fn invalid(message: &str) -> TerrainReadError {
    TerrainReadError::InvalidConfiguration(message.into())
}
fn sample(
    read: &mut impl FnMut(i64, i64) -> Result<Option<ElevationSample>>,
    x: i64,
    y: i64,
    dx: i32,
    dy: i32,
) -> Result<Option<ElevationSample>> {
    let x = x
        .checked_add(i64::from(dx))
        .ok_or_else(|| invalid("illumination address overflow"))?;
    let y = y
        .checked_add(i64::from(dy))
        .ok_or_else(|| invalid("illumination address overflow"))?;
    let value = read(x, y)?;
    if value.is_some_and(|v| !v.metres.is_finite()) {
        return Err(invalid("valid illumination elevation must be finite"));
    }
    Ok(value)
}
fn poll(control: &TerrainReadControl, index: usize) -> Result<()> {
    if index.is_multiple_of(256) {
        control.check_cancelled()?;
    }
    Ok(())
}
/// Nonoverlapping expansion for three f32-derived terms. The centre inverse
/// pair cancels exact stored affine samples before a coefficient is multiplied.
fn pair_delta(a: f32, b: f32, centre: f32) -> f64 {
    let mut partials = [0.0; 3];
    let mut length = 0;
    for mut q in [f64::from(a), f64::from(b), -2.0 * f64::from(centre)] {
        let mut next = 0;
        for j in 0..length {
            let value = partials[j];
            let sum = q + value;
            let virtual_value = sum - q;
            let error = (q - (sum - virtual_value)) + (value - virtual_value);
            if error != 0.0 {
                partials[next] = error;
                next += 1;
            }
            q = sum;
        }
        partials[next] = q;
        length = next + 1;
    }
    partials[..length].iter().sum()
}
/// Compensated fixed-order sum; no tolerance-based flat classification.
#[derive(Default)]
struct Sum {
    value: f64,
    correction: f64,
}
impl Sum {
    fn add(&mut self, term: f64) {
        let next = self.value + term;
        self.correction += if self.value.abs() >= term.abs() {
            (self.value - next) + term
        } else {
            (term - next) + self.value
        };
        self.value = next;
    }
    fn get(&self) -> f64 {
        self.value + self.correction
    }
}
