use crate::Grid;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HillshadeParams {
    /// Light azimuth in degrees clockwise from north (315 = north-west).
    pub azimuth_deg: f64,
    /// Light elevation above the horizon in degrees.
    pub altitude_deg: f64,
    /// Vertical exaggeration.
    pub z_factor: f64,
}

impl Default for HillshadeParams {
    fn default() -> Self {
        HillshadeParams {
            azimuth_deg: 315.0,
            altitude_deg: 45.0,
            z_factor: 1.0,
        }
    }
}

/// Slope and aspect by Horn's (1981) 3×3 finite differences. Aspect follows
/// the ESRI convention: `atan2(dz/dy, -dz/dx)`.
#[inline]
fn slope_aspect(dem: &Grid, x: usize, y: usize, z_factor: f64) -> (f64, f64) {
    let (xi, yi) = (x as isize, y as isize);
    let center = dem.get_clamped(xi, yi);
    // No-data neighbours take the centre value, so a hole only affects its
    // own cell (same choice as GDAL's hillshade).
    let g = |dx: isize, dy: isize| {
        let v = dem.get_clamped(xi + dx, yi + dy);
        if v.is_nan() { center as f64 } else { v as f64 }
    };
    let (a, b, c) = (g(-1, -1), g(0, -1), g(1, -1));
    let (d, f) = (g(-1, 0), g(1, 0));
    let (gg, h, i) = (g(-1, 1), g(0, 1), g(1, 1));
    let denom = 8.0 * dem.cell_size;
    let dzdx = ((c + 2.0 * f + i) - (a + 2.0 * d + gg)) / denom;
    let dzdy = ((gg + 2.0 * h + i) - (a + 2.0 * b + c)) / denom;
    let slope = (z_factor * (dzdx * dzdx + dzdy * dzdy).sqrt()).atan();
    let aspect = (dzdy).atan2(-dzdx);
    (slope, aspect)
}

/// Lambertian hillshade in `0..=1`; `NaN` where the DEM is `NaN`.
pub fn hillshade(dem: &Grid, p: HillshadeParams) -> Vec<f32> {
    let zenith = (90.0 - p.altitude_deg).to_radians();
    let azimuth = (360.0 - p.azimuth_deg + 90.0).to_radians();
    let (cos_z, sin_z) = (zenith.cos(), zenith.sin());
    let mut out = Vec::with_capacity(dem.width * dem.height);
    for y in 0..dem.height {
        for x in 0..dem.width {
            if dem.data[y * dem.width + x].is_nan() {
                out.push(f32::NAN);
                continue;
            }
            let (slope, aspect) = slope_aspect(dem, x, y, p.z_factor);
            let shade = cos_z * slope.cos() + sin_z * slope.sin() * (azimuth - aspect).cos();
            out.push(shade.clamp(0.0, 1.0) as f32);
        }
    }
    out
}

/// Equal-weight blend of four light directions (225°, 270°, 315°, 360°).
/// Preserved as LegacyEqualFourV0. Mark V1 is a separate versioned algorithm
/// with strict support and aspect-dependent weights, never a migration.
pub fn multidirectional(dem: &Grid, altitude_deg: f64, z_factor: f64) -> Vec<f32> {
    let azimuths = [225.0, 270.0, 315.0, 360.0];
    let mut acc = vec![0.0f32; dem.width * dem.height];
    for az in azimuths {
        let s = hillshade(
            dem,
            HillshadeParams {
                azimuth_deg: az,
                altitude_deg,
                z_factor,
            },
        );
        for (a, v) in acc.iter_mut().zip(s) {
            *a += v / azimuths.len() as f32;
        }
    }
    acc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flat_terrain_is_uniform() {
        let dem = Grid::filled(8, 8, 10.0, 100.0);
        let s = hillshade(&dem, HillshadeParams::default());
        let expected = 45f64.to_radians().sin() as f32;
        assert!(s.iter().all(|v| (v - expected).abs() < 1e-5));
    }

    #[test]
    fn slope_facing_light_is_brighter() {
        // Elevation rises toward the south-east, so the NW-facing slope is lit.
        let dem_sw = Grid::from_fn(16, 16, 1.0, |x, y| (x + y) as f32);
        // Elevation rises toward the north-west: facing away from a NW light.
        let dem_ne = Grid::from_fn(16, 16, 1.0, |x, y| (30 - x as i32 - y as i32) as f32);
        let p = HillshadeParams::default();
        let lit = hillshade(&dem_sw, p)[8 * 16 + 8];
        let dark = hillshade(&dem_ne, p)[8 * 16 + 8];
        assert!(lit > 0.9, "lit slope {lit}");
        assert!(dark < 0.2, "dark slope {dark}");
    }

    #[test]
    fn nodata_propagates() {
        let mut dem = Grid::filled(4, 4, 1.0, 0.0);
        dem.data[5] = f32::NAN;
        let s = hillshade(&dem, HillshadeParams::default());
        assert!(s[5].is_nan());
        assert!(!s[0].is_nan());
    }

    #[test]
    fn multidirectional_range() {
        let dem = Grid::from_fn(32, 32, 1.0, |x, y| {
            ((x as f32) * 0.3).sin() * 5.0 + (y as f32) * 0.1
        });
        let s = multidirectional(&dem, 45.0, 1.0);
        assert!(s.iter().all(|v| (0.0..=1.0).contains(v)));
    }
}
