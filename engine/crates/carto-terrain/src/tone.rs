//! Scalar transfer and linear-premultiplied compositing equations, tone V1.
//! Kernels own masks and allocation; these functions never infer validity.
use carto_core::terrain::TerrainBlend;

/// Endpoint-clamped ratio, including finite ranges whose subtraction overflows.
pub fn normalized_position(value: f64, range: [f64; 2]) -> f64 {
    if value <= range[0] {
        return 0.0;
    }
    if value >= range[1] {
        return 1.0;
    }
    let span = range[1] - range[0];
    if span.is_finite() {
        ((value - range[0]) / span).clamp(0.0, 1.0)
    } else {
        ((value * 0.5 - range[0] * 0.5) / (range[1] * 0.5 - range[0] * 0.5)).clamp(0.0, 1.0)
    }
}

pub fn aerial(shade: f64, elevation: f64, range: [f64; 2], strength: f64, brightness: f64) -> f64 {
    let fog = strength * (1.0 - normalized_position(elevation, range));
    ((1.0 - fog) * shade + fog * brightness).clamp(0.0, 1.0)
}

/// The caller validates finite, strictly increasing normalized x coordinates.
pub fn curve(shade: f64, points: &[[f64; 2]]) -> f64 {
    let upper = points.partition_point(|p| p[0] <= shade);
    if upper == 0 {
        return points[0][1];
    }
    if upper == points.len() {
        return points[upper - 1][1];
    }
    let [x0, y0] = points[upper - 1];
    let [x1, y1] = points[upper];
    let weight = normalized_position(shade, [x0, x1]);
    ((1.0 - weight) * y0 + weight * y1).clamp(0.0, 1.0)
}

pub fn levels(shade: f64, input: [f64; 2], gamma: f64, output: [f64; 2]) -> f64 {
    let value = normalized_position(shade, input).powf(1.0 / gamma);
    ((1.0 - value) * output[0] + value * output[1]).clamp(0.0, 1.0)
}

/// Both inputs are finite linear-sRGB premultiplied RGBA, RGB <= alpha.
pub fn blend(bottom: [f32; 4], top: [f32; 4], mode: TerrainBlend, opacity_mask: f64) -> [f32; 4] {
    let b = f64::from(bottom[3]);
    let source_alpha = f64::from(top[3]);
    let a = source_alpha * opacity_mask;
    let alpha = (a + b * (1.0 - a)).clamp(0.0, 1.0);
    if alpha == 0.0 {
        return [0.0; 4];
    }
    let mut out = [0.0; 4];
    out[3] = alpha as f32;
    for channel in 0..3 {
        let backdrop = f64::from(bottom[channel]);
        let source = f64::from(top[channel]);
        let cb = if b == 0.0 { 0.0 } else { backdrop / b };
        let cs = if source_alpha == 0.0 {
            0.0
        } else {
            source / source_alpha
        };
        let mixed = match mode {
            TerrainBlend::Normal => cs,
            TerrainBlend::Multiply => cb * cs,
            TerrainBlend::Screen => cb + cs - cb * cs,
            TerrainBlend::Overlay if cb <= 0.5 => 2.0 * cb * cs,
            TerrainBlend::Overlay => 1.0 - 2.0 * (1.0 - cb) * (1.0 - cs),
        };
        out[channel] = ((1.0 - a) * backdrop + (1.0 - b) * source * opacity_mask + a * b * mixed)
            .clamp(0.0, alpha) as f32;
        out[channel] = out[channel].min(out[3]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn aerial_levels_and_curve_have_explicit_endpoints() {
        assert_eq!(aerial(0.0, 0.0, [0., 100.], 1., 1.), 1.);
        assert_eq!(aerial(0.0, 100.0, [0., 100.], 1., 1.), 0.);
        assert_eq!(aerial(0.0, 50.0, [0., 100.], 1., 1.), 0.5);
        assert_eq!(aerial(0.0, 0.0, [-f64::MAX, f64::MAX], 1., 1.), 0.5);
        assert_eq!(levels(0.25, [0., 1.], 2., [0., 1.]), 0.5);
        assert_eq!(levels(0.0, [0.2, 0.8], 1., [0.1, 0.9]), 0.1);
        assert_eq!(levels(1.0, [0.2, 0.8], 1., [0.1, 0.9]), 0.9);
        let points = [[0.2, 0.8], [0.4, 0.2], [0.8, 0.6]];
        assert_eq!(curve(0., &points), 0.8);
        assert!((curve(0.3, &points) - 0.5).abs() < 1e-15);
        assert_eq!(curve(1., &points), 0.6);
    }
    #[test]
    fn blend_alpha_and_separable_modes_match_independent_literals() {
        // Opaque B=.25, S=.75; independent separable equations.
        for (mode, expected) in [
            (TerrainBlend::Normal, 0.75),
            (TerrainBlend::Multiply, 0.1875),
            (TerrainBlend::Screen, 0.8125),
            (TerrainBlend::Overlay, 0.375),
        ] {
            assert_eq!(
                blend([0.25, 0.25, 0.25, 1.], [0.75, 0.75, 0.75, 1.], mode, 1.),
                [expected, expected, expected, 1.]
            );
        }
        // Half-transparent red over half-transparent blue under Normal.
        assert_eq!(
            blend(
                [0., 0., 0.5, 0.5],
                [0.5, 0., 0., 0.5],
                TerrainBlend::Normal,
                1.
            ),
            [0.5, 0., 0.25, 0.75]
        );
        assert_eq!(blend([0.; 4], [0.; 4], TerrainBlend::Overlay, 1.), [0.; 4]);
        assert_eq!(
            blend([0.; 4], [0.5, 0., 0., 0.5], TerrainBlend::Multiply, 0.5),
            [0.25, 0., 0., 0.25]
        );
        assert_eq!(
            blend([0.25, 0.25, 0.25, 1.], [0.; 4], TerrainBlend::Screen, 1.),
            [0.25, 0.25, 0.25, 1.]
        );
    }
}
