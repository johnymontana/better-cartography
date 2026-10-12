//! Versioned physical Horn derivatives and Lambert/Mark shading.
//!
//! Elevations and square grid cells are already metres. Rows run south, so north
//! is -row. V1 callers require the complete valid 3x3 support (including centre).
//! Physical fields never include the lighting z-factor. See ADR 0009 for math,
//! validity and Mark's same-surface-aspect adaptation.
use crate::{HillshadeParams, TerrainReadError};
type Result<T> = std::result::Result<T, TerrainReadError>;
fn invalid(message: &str) -> TerrainReadError {
    TerrainReadError::InvalidConfiguration(message.into())
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HornDerivativesV1 {
    /// Height increase toward grid east, metres/metre.
    pub east: f64,
    /// Height increase toward grid north, metres/metre.
    pub north: f64,
}

/// Row-major [NW,N,NE,W,C,E,SW,S,SE]. Mask handling belongs to the caller;
/// every supplied sample must be valid and finite. Pair differences preserve
/// small gradients on a large common elevation; all CPU arithmetic is f64.
pub fn horn_derivatives_v1(samples: [f32; 9], resolution_m: f64) -> Result<HornDerivativesV1> {
    if !resolution_m.is_finite() || resolution_m <= 0.0 || !samples.iter().all(|v| v.is_finite()) {
        return Err(invalid(
            "Horn V1 requires finite metre samples and positive cell size",
        ));
    }
    let [a, b, c, d, _, f, g, h, i] = samples.map(f64::from);
    // Divide the bounded numerator by eight first, avoiding both an overflowing
    // 8*r denominator and an unnecessary numerator/r intermediate overflow.
    let east_numerator = horn_sum([c, -a, 2.0 * f, -2.0 * d, i, -g]);
    let north_numerator = horn_sum([a, -g, 2.0 * b, -2.0 * h, c, -i]);
    let east = (east_numerator / 8.0) / resolution_m;
    let north = (north_numerator / 8.0) / resolution_m;
    if (east_numerator != 0.0 && east == 0.0) || (north_numerator != 0.0 && north == 0.0) {
        return Err(invalid(
            "Horn V1 derivative underflow; choose a representable metric grid",
        ));
    }
    if !east.is_finite() || !north.is_finite() {
        return Err(invalid("Horn V1 derivatives exceed finite range"));
    }
    Ok(HornDerivativesV1 { east, north })
}

// A short nonoverlapping expansion retains small terms between cancelling
// large pairs. Six binary f32 inputs, weighted by powers of two, are exact in
// f64; this remains bounded stack storage and rounds only the final derivative.
fn horn_sum(terms: [f64; 6]) -> f64 {
    let mut partials = [0.0; 6];
    let mut length = 0;
    for mut q in terms {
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

pub fn wrapped_azimuth(azimuth_deg: f64) -> Result<f64> {
    if !azimuth_deg.is_finite() {
        return Err(invalid("light azimuth must be finite"));
    }
    let value = azimuth_deg.rem_euclid(360.0);
    Ok(if value == 0.0 || value == 360.0 {
        0.0
    } else {
        value
    })
}
fn light(altitude: f64, z: f64) -> Result<()> {
    if !altitude.is_finite() || altitude <= 0.0 || altitude > 90.0 || !z.is_finite() || z <= 0.0 {
        return Err(invalid(
            "light altitude must be in (0,90], exaggeration finite and positive",
        ));
    }
    Ok(())
}
impl HornDerivativesV1 {
    pub fn slope_degrees(self) -> f64 {
        self.east.hypot(self.north).atan().to_degrees()
    }
    /// Downhill bearing clockwise from grid north. Exactly flat is undefined,
    /// not a fabricated north bearing and not an epsilon-based near-flat class.
    pub fn aspect_degrees(self) -> Option<f64> {
        if self.east == 0.0 && self.north == 0.0 {
            return None;
        }
        let degrees = (-self.east)
            .atan2(-self.north)
            .to_degrees()
            .rem_euclid(360.0);
        Some(if degrees == 0.0 || degrees == 360.0 {
            0.0
        } else {
            degrees
        })
    }
    pub fn classic(self, params: HillshadeParams) -> Result<f64> {
        light(params.altitude_deg, params.z_factor)?;
        let azimuth = wrapped_azimuth(params.azimuth_deg)?.to_radians();
        if !self.east.is_finite() || !self.north.is_finite() {
            return Err(invalid("Horn derivatives must be finite"));
        }
        let altitude = params.altitude_deg.to_radians();
        if self.east == 0.0 && self.north == 0.0 {
            return Ok(altitude.sin());
        }
        // Scale before multiplication, including extreme positive exaggerations.
        let scale = self.east.abs().max(self.north.abs()).max(1.0);
        let (mut e, mut n, mut up) = (self.east / scale, self.north / scale, 1.0 / scale);
        if params.z_factor >= 1.0 {
            up /= params.z_factor;
        } else {
            e *= params.z_factor;
            n *= params.z_factor;
        }
        let length = e.hypot(n).hypot(up);
        let value = (altitude.sin() * up
            - altitude.cos() * (e * azimuth.sin() + n * azimuth.cos()))
            / length;
        if !value.is_finite() {
            return Err(invalid("Lambert V1 arithmetic exceeded finite range"));
        }
        Ok(value.clamp(0.0, 1.0))
    }
    /// Mark's sin² aspect weights at 225/270/315/0°, normalized by their sum.
    /// Each light is clamped before combining; flat uses sin(altitude).
    /// Aspect is this surface's physical Horn bearing (no hidden smoothing).
    pub fn mark(self, altitude_deg: f64, z_factor: f64) -> Result<f64> {
        light(altitude_deg, z_factor)?;
        let Some(aspect) = self.aspect_degrees() else {
            return Ok(altitude_deg.to_radians().sin());
        };
        let mut sum = 0.0;
        let mut weights = 0.0;
        for azimuth_deg in [225.0, 270.0, 315.0, 0.0] {
            let weight = (aspect - azimuth_deg).to_radians().sin().powi(2);
            sum += weight
                * self.classic(HillshadeParams {
                    azimuth_deg,
                    altitude_deg,
                    z_factor,
                })?;
            weights += weight;
        }
        Ok((sum / weights).clamp(0.0, 1.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn extremes_never_invent_a_flat_derivative_or_overflow_a_representable_result() {
        let samples = [0.0, 0.0, f32::MAX, 0.0, 0.0, f32::MAX, 0.0, 0.0, f32::MAX];
        let value = horn_derivatives_v1(samples, 2e-270).unwrap();
        assert!(value.east.is_finite() && value.east > 1e307);
        assert_eq!(value.north, 0.0);
        let tiny = [0.0, 0.0, f32::from_bits(1), 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        assert!(horn_derivatives_v1(tiny, 1e300).is_err());
        for az in [-0.0, -f64::MIN_POSITIVE, 360.0, -720.0] {
            assert_eq!(wrapped_azimuth(az).unwrap().to_bits(), 0.0f64.to_bits());
        }
    }
}
