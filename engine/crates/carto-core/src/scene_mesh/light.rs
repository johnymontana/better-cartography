//! Neutral preview light for unshaded tint only. Sum incident triangle
//! normals in physical grid metres. A shared vertex is lit identically in
//! every incident face and a missing cell never contributes a normal.
use super::SurfaceGrid;
use std::borrow::Cow;

impl SurfaceGrid<'_> {
    /// Shared prelighting for compute and reference previews.
    pub fn colors(&self, cancelled: impl Fn() -> bool) -> Result<Cow<'_, [u8]>, String> {
        self.validate()?;
        self.validated_colors(cancelled)
    }

    pub(super) fn validated_colors(
        &self,
        cancelled: impl Fn() -> bool,
    ) -> Result<Cow<'_, [u8]>, String> {
        if self.baked {
            return Ok(Cow::Borrowed(self.rgba));
        }
        let mut normals = vec![[0.; 3]; self.elevations_m.len()];
        for row in 0..self.height - 1 {
            if cancelled() {
                return Err("Scene preview cancelled.".into());
            }
            for col in 0..self.width - 1 {
                let [nw, ne, sw, se] = self.cell(row, col);
                let [Some(a), Some(b), Some(c), Some(d)] =
                    [nw, ne, sw, se].map(|i| self.elevations_m[i].map(f64::from))
                else {
                    continue;
                };
                // Cross products divided by one common grid spacing. Rescale
                // all three components together to keep extreme grids finite.
                for (ids, east, north) in
                    [([nw, ne, se], a - b, d - b), ([nw, se, sw], c - d, c - a)]
                {
                    for i in ids {
                        normals[i][0] += east;
                        normals[i][1] += north;
                        normals[i][2] += 1.;
                    }
                }
            }
        }
        let mut rgba = self.rgba.to_vec();
        illuminate(&mut rgba, normals, self.step_m, &cancelled)?;
        Ok(Cow::Owned(rgba))
    }
}

/// Shared by the uniform grid and the mixed native patch. Poll for Stop:
/// a large proof plate shades far more samples than a preview.
pub(super) fn illuminate(
    rgba: &mut [u8],
    normals: Vec<[f64; 3]>,
    step_m: f64,
    cancelled: &dyn Fn() -> bool,
) -> Result<(), String> {
    let scale = step_m.max(1.);
    for (i, (pixel, [east, north, count])) in rgba.chunks_exact_mut(4).zip(normals).enumerate() {
        if i.is_multiple_of(4096) && cancelled() {
            return Err("Scene shading cancelled.".into());
        }
        if count == 0. {
            continue;
        }
        let (e, n, up) = (east / scale, north / scale, count * (step_m / scale));
        let length = e.hypot(n).hypot(up);
        if length == 0. {
            continue;
        }
        // Sun azimuth 315°, altitude 30°, with a small ambient term.
        // Normalize a horizontal face to its exact unlit color.
        let lambert = ((n - e) * 0.375_f64.sqrt() + 0.5 * up) / length;
        let factor = (0.10 + lambert.max(0.)) / 0.60;
        for channel in &mut pixel[..3] {
            let c = f64::from(*channel) / 255.;
            let linear = if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            };
            let v = linear * factor;
            let srgb = if v <= 0.0031308 {
                12.92 * v
            } else {
                1.055 * v.powf(1. / 2.4) - 0.055
            };
            *channel = (srgb * 255.).round() as u8;
        }
    }
    Ok(())
}
