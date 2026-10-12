//! Hatching in page coordinates. The caller clips the result to its polygon.
use carto_core::display_list::Path;

/// Parallel lines spanning a bounding box, centred on the bounding box.
/// A padding of one spacing puts diagonal ends outside the clip and avoids
/// seams at corners. Degenerate input draws nothing.
pub(crate) fn lines(bounds: [f32; 4], spacing: f64, angle_deg: f64, cross: bool) -> Path {
    let mut path = Path::new();
    visit(bounds, spacing, angle_deg, cross, &mut |points| {
        path.add_polyline(&points);
    });
    path
}

pub(crate) fn command_count(bounds: [f32; 4], spacing: f64, angle_deg: f64, cross: bool) -> usize {
    let mut count = 0;
    visit(bounds, spacing, angle_deg, cross, &mut |_| count += 2);
    count
}
fn visit(
    bounds: [f32; 4],
    spacing: f64,
    angle_deg: f64,
    cross: bool,
    emit: &mut impl FnMut([[f32; 2]; 2]),
) {
    if !spacing.is_finite()
        || spacing <= 0.0
        || !angle_deg.is_finite()
        || !bounds.iter().all(|v| v.is_finite())
    {
        return;
    }
    for angle in std::iter::once(angle_deg).chain(cross.then_some(angle_deg + 90.0)) {
        let (s, c) = angle.rem_euclid(360.0).to_radians().sin_cos();
        let d = [c, -s];
        let n = [s, c];
        let [x0, y0, x1, y1] = bounds.map(f64::from);
        let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
        let corners = [
            [x0 - cx, y0 - cy],
            [x1 - cx, y0 - cy],
            [x0 - cx, y1 - cy],
            [x1 - cx, y1 - cy],
        ];
        let dot = |p: [f64; 2], v: [f64; 2]| p[0] * v[0] + p[1] * v[1];
        let min = |v| {
            corners
                .iter()
                .map(|p| dot(*p, v))
                .fold(f64::INFINITY, f64::min)
        };
        let max = |v| {
            corners
                .iter()
                .map(|p| dot(*p, v))
                .fold(f64::NEG_INFINITY, f64::max)
        };
        let spacing = spacing.max((max(n) - min(n)) / 99_998.0);
        let start = (min(n) / spacing).floor();
        let end = (max(n) / spacing).ceil();
        // Bound work for pathological subpixel spacings or huge geometries.
        // Densities beyond this are indistinguishable at printable sizes.
        let count = (end - start + 1.0).min(100_000.0) as usize;
        let step = ((end - start) / count.saturating_sub(1).max(1) as f64).max(1.0);
        let padding = spacing.min((max(d) - min(d)).max(1.0));
        let (a, b) = (min(d) - padding, max(d) + padding);
        for i in 0..count {
            let k = (start + i as f64 * step) * spacing;
            emit([
                [
                    (cx + d[0] * a + n[0] * k) as f32,
                    (cy + d[1] * a + n[1] * k) as f32,
                ],
                [
                    (cx + d[0] * b + n[0] * k) as f32,
                    (cy + d[1] * b + n[1] * k) as f32,
                ],
            ]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::display_list::PathCmd;
    #[test]
    fn count_and_cross() {
        assert_eq!(
            lines([0., 0., 100., 100.], 10., 0., false).commands.len(),
            22
        );
        let diagonal = lines([0., 0., 100., 100.], 10., 45., false);
        assert_eq!(diagonal.commands.len(), 34);
        assert_eq!(
            lines([0., 0., 100., 100.], 10., 45., true).commands.len(),
            68
        );
        for c in diagonal.commands {
            let (PathCmd::MoveTo(p) | PathCmd::LineTo(p)) = c else {
                panic!()
            };
            assert!(p[0] < 0. || p[0] > 100. || p[1] < 0. || p[1] > 100.);
        }
    }
}
