//! The marker paths shared by the map symbol library and illustration strokes.
use crate::{MarkerShape, display_list::Path};

/// The outline of `shape` centred on `centre`, inscribed in the circle of
/// diameter `size`, turned `rotation_deg` clockwise about the centre.
pub fn marker_path(shape: MarkerShape, centre: [f32; 2], size: f32, rotation_deg: f32) -> Path {
    let r = size / 2.0;
    if shape == MarkerShape::Circle {
        return Path::circle(centre[0], centre[1], r);
    }
    let (sin, cos) = rotation_deg.to_radians().sin_cos();
    let place = |[x, y]: [f32; 2]| [centre[0] + x * cos - y * sin, centre[1] + x * sin + y * cos];
    let points: Vec<[f32; 2]> = outline(shape, r).into_iter().map(place).collect();
    Path::polygon(&points)
}

/// The vertices of `shape` of radius `r` about the origin, unrotated: a
/// triangle and a star point up (−y), a bar stands upright, so that aligned
/// to a line running along +x it lies across it.
fn outline(shape: MarkerShape, r: f32) -> Vec<[f32; 2]> {
    let polar = |deg: f32, len: f32| {
        let (s, c) = deg.to_radians().sin_cos();
        // 0° is up, clockwise.
        [len * s, -len * c]
    };
    match shape {
        MarkerShape::Circle => (0..32).map(|i| polar(i as f32 * 360.0 / 32.0, r)).collect(),
        MarkerShape::Square => [45.0, 135.0, 225.0, 315.0].map(|a| polar(a, r)).to_vec(),
        MarkerShape::Diamond => [0.0, 90.0, 180.0, 270.0].map(|a| polar(a, r)).to_vec(),
        MarkerShape::Triangle => [0.0, 120.0, 240.0].map(|a| polar(a, r)).to_vec(),
        MarkerShape::Star => {
            // A regular five-pointed star's inner radius.
            let inner = r * (18f32.to_radians().sin() / 54f32.to_radians().sin());
            (0..10)
                .map(|i| polar(i as f32 * 36.0, if i % 2 == 0 { r } else { inner }))
                .collect()
        }
        MarkerShape::Cross | MarkerShape::X => {
            // Arms a quarter of the size wide, their corners on the circle.
            let w = r / 4.0;
            let l = (r * r - w * w).sqrt();
            let plus = [
                [-w, -l],
                [w, -l],
                [w, -w],
                [l, -w],
                [l, w],
                [w, w],
                [w, l],
                [-w, l],
                [-w, w],
                [-l, w],
                [-l, -w],
                [-w, -w],
            ];
            if shape == MarkerShape::Cross {
                plus.to_vec()
            } else {
                let h = std::f32::consts::FRAC_1_SQRT_2;
                plus.map(|[x, y]| [(x - y) * h, (x + y) * h]).to_vec()
            }
        }
        MarkerShape::Bar => {
            let w = r / 4.0;
            vec![[-w, -r], [w, -r], [w, r], [-w, r]]
        }
    }
}
