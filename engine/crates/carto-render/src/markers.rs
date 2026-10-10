//! Marker shapes, and where markers go on lines and polygon rings.
//!
//! Everything is in scene pixels (points), y down, with rotations in
//! degrees clockwise on the page. [`marker_path`] draws a shape inscribed in
//! the circle of its size (a bar is as long as the size), so a marker's size
//! means the same whatever its shape. A circle stays [`Path::circle`]: the
//! canvas recognises those and draws runs of them as a sprite atlas
//! (`raster::draw_marker_run`); other shapes are drawn path by path.
//!
//! Markers along lines ([`along`], [`vertices`]) are kept to a clip
//! rectangle, the area the scene reads around the view (`scene::query_rect`)
//! grown by the marker's size: a line millions of points long at street
//! scale would otherwise get millions of markers nobody sees.

use carto_core::MarkerShape;
use carto_core::display_list::Path;

/// Where one marker goes: its centre, and the direction of the line there
/// in degrees clockwise from the +x axis (0 off a line).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Anchor {
    pub at: [f32; 2],
    pub direction: f32,
}

/// Distances along a line closer than this are drawn this far apart, so a
/// tiny spacing cannot ask for millions of markers per point of line.
pub(crate) const MIN_SPACING: f32 = 0.5;

/// The outline of `shape` centred on `centre`, inscribed in the circle of
/// diameter `size`, turned `rotation_deg` clockwise about the centre.
pub(crate) fn marker_path(
    shape: MarkerShape,
    centre: [f32; 2],
    size: f32,
    rotation_deg: f32,
) -> Path {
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

fn meets(a: [f32; 2], b: [f32; 2], clip: &[f32; 4]) -> bool {
    a[0].min(b[0]) <= clip[2]
        && a[0].max(b[0]) >= clip[0]
        && a[1].min(b[1]) <= clip[3]
        && a[1].max(b[1]) >= clip[1]
}

fn inside(p: [f32; 2], clip: &[f32; 4]) -> bool {
    meets(p, p, clip)
}

fn dist(a: [f32; 2], b: [f32; 2]) -> f32 {
    (b[0] - a[0]).hypot(b[1] - a[1])
}

fn direction(a: [f32; 2], b: [f32; 2]) -> f32 {
    (b[1] - a[1]).atan2(b[0] - a[0]).to_degrees()
}

/// The length of the polyline `line`.
pub(crate) fn length(line: &[[f32; 2]]) -> f32 {
    line.windows(2).map(|s| dist(s[0], s[1])).sum()
}

/// The point halfway along `line`, with the line's direction there.
pub(crate) fn midpoint(line: &[[f32; 2]]) -> Option<Anchor> {
    let first = *line.first()?;
    let mut left = length(line) / 2.0;
    for s in line.windows(2) {
        let len = dist(s[0], s[1]);
        if len > 0.0 && left <= len {
            let t = left / len;
            return Some(Anchor {
                at: [
                    s[0][0] + (s[1][0] - s[0][0]) * t,
                    s[0][1] + (s[1][1] - s[0][1]) * t,
                ],
                direction: direction(s[0], s[1]),
            });
        }
        left -= len;
    }
    Some(Anchor {
        at: first,
        direction: 0.0,
    })
}

/// Markers along `line` every `spacing`, the first `offset` from its start,
/// each with the direction of the segment it falls on, keeping those inside
/// `clip`. A line too short for even the first one gets one at its
/// midpoint, so every part is marked. A closed ring is not marked again
/// where it ends, at its start.
pub(crate) fn along(line: &[[f32; 2]], spacing: f32, offset: f32, clip: &[f32; 4]) -> Vec<Anchor> {
    let spacing = spacing.max(MIN_SPACING);
    // A closed ring marked at its start is not marked at its end, the same
    // point.
    let closed = line.len() > 2 && line.first() == line.last();
    let limit = if closed && offset <= 0.0 {
        length(line) - spacing * 1e-3
    } else {
        f32::INFINITY
    };
    let mut out = Vec::new();
    // Distance along the line of the next marker, and of the segment's start.
    let mut next = offset.max(0.0);
    let mut start = 0.0f32;
    let mut any = false;
    for s in line.windows(2) {
        let (a, b) = (s[0], s[1]);
        let len = dist(a, b);
        let end = start + len;
        if len > 0.0 && next <= end {
            any = true;
            if meets(a, b, clip) {
                let dir = direction(a, b);
                while next <= end && next < limit {
                    let t = (next - start) / len;
                    let at = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
                    if inside(at, clip) {
                        out.push(Anchor { at, direction: dir });
                    }
                    next += spacing;
                }
            } else {
                // Out of sight: step over the markers this segment holds.
                next += (((end - next) / spacing).floor() + 1.0) * spacing;
            }
        }
        start = end;
    }
    if !any && let Some(mid) = midpoint(line).filter(|m| inside(m.at, clip)) {
        out.push(mid);
    }
    out
}

/// A marker at each vertex of `line` inside `clip`; a closed ring's last
/// vertex, its first again, is marked once.
pub(crate) fn vertices(line: &[[f32; 2]], clip: &[f32; 4]) -> Vec<Anchor> {
    let closed = line.len() > 2 && line.first() == line.last();
    let n = if closed { line.len() - 1 } else { line.len() };
    line[..n]
        .iter()
        .filter(|p| inside(**p, clip))
        .map(|&at| Anchor { at, direction: 0.0 })
        .collect()
}

#[cfg(test)]
mod tests {
    use carto_core::display_list::PathCmd;

    use super::*;

    const ALL: [MarkerShape; 8] = [
        MarkerShape::Circle,
        MarkerShape::Square,
        MarkerShape::Triangle,
        MarkerShape::Diamond,
        MarkerShape::Cross,
        MarkerShape::X,
        MarkerShape::Star,
        MarkerShape::Bar,
    ];

    fn vertices_of(path: &Path) -> Vec<[f32; 2]> {
        path.commands
            .iter()
            .filter_map(|c| match *c {
                PathCmd::MoveTo(p) | PathCmd::LineTo(p) => Some(p),
                _ => None,
            })
            .collect()
    }

    fn near(a: [f32; 2], b: [f32; 2]) -> bool {
        dist(a, b) < 1e-3
    }

    /// Every shape fits the circle of its size, in any rotation (a bar's
    /// corners reach a little past it, its length being the size); each has
    /// its vertex count, and a circle stays the circle the canvas batches.
    #[test]
    fn shapes_fit_their_size() {
        let centre = [50.0, 40.0];
        for shape in ALL {
            for rotation in [0.0, 30.0, 90.0, -135.0] {
                let path = marker_path(shape, centre, 8.0, rotation);
                let b = path.bounds().unwrap();
                let reach = if shape == MarkerShape::Bar {
                    4.0 * (1.0f32 + 1.0 / 16.0).sqrt()
                } else {
                    4.0
                };
                for v in vertices_of(&path) {
                    assert!(
                        dist(v, centre) <= reach + 1e-4,
                        "{shape:?} at {rotation}°: {v:?}"
                    );
                }
                if shape != MarkerShape::Bar {
                    assert!(
                        b[0] >= 46.0 - 1e-4 && b[2] <= 54.0 + 1e-4,
                        "{shape:?} {b:?}"
                    );
                    assert!(
                        b[1] >= 36.0 - 1e-4 && b[3] <= 44.0 + 1e-4,
                        "{shape:?} {b:?}"
                    );
                }
            }
            let count = vertices_of(&marker_path(shape, centre, 8.0, 0.0)).len();
            let expected = match shape {
                MarkerShape::Circle => 1,
                MarkerShape::Triangle => 3,
                MarkerShape::Square | MarkerShape::Diamond | MarkerShape::Bar => 4,
                MarkerShape::Star => 10,
                MarkerShape::Cross | MarkerShape::X => 12,
            };
            assert_eq!(count, expected, "{shape:?}");
        }
        assert_eq!(
            marker_path(MarkerShape::Circle, centre, 8.0, 45.0),
            Path::circle(50.0, 40.0, 4.0)
        );
        // A bar stands upright: as long as the size, a quarter as wide.
        let b = marker_path(MarkerShape::Bar, [0.0, 0.0], 8.0, 0.0)
            .bounds()
            .unwrap();
        assert_eq!(b, [-1.0, -4.0, 1.0, 4.0]);
        // Turned a quarter, it lies along x.
        let b = marker_path(MarkerShape::Bar, [0.0, 0.0], 8.0, 90.0)
            .bounds()
            .unwrap();
        assert!(near([b[0], b[1]], [-4.0, -1.0]) && near([b[2], b[3]], [4.0, 1.0]));
    }

    /// A quarter turn maps the square's corners onto themselves, turns the
    /// triangle's apex from the top to the right, and makes an x of a
    /// cross.
    #[test]
    fn rotation_is_clockwise_about_the_centre() {
        let c = [10.0, 10.0];
        let square = vertices_of(&marker_path(MarkerShape::Square, c, 8.0, 0.0));
        let turned = vertices_of(&marker_path(MarkerShape::Square, c, 8.0, 90.0));
        for v in &turned {
            assert!(square.iter().any(|s| near(*s, *v)), "{v:?} not a corner");
        }
        assert!(!near(square[0], turned[0]), "the corners moved round");

        let apex = |rotation| vertices_of(&marker_path(MarkerShape::Triangle, c, 8.0, rotation))[0];
        assert!(near(apex(0.0), [10.0, 6.0]), "up: {:?}", apex(0.0));
        assert!(near(apex(90.0), [14.0, 10.0]), "right: {:?}", apex(90.0));
        assert!(near(apex(-90.0), [6.0, 10.0]), "left: {:?}", apex(-90.0));

        let x = vertices_of(&marker_path(MarkerShape::X, c, 8.0, 0.0));
        let cross = vertices_of(&marker_path(MarkerShape::Cross, c, 8.0, 45.0));
        for v in &x {
            assert!(cross.iter().any(|s| near(*s, *v)));
        }
        // A diamond is a square turned an eighth.
        let diamond = vertices_of(&marker_path(MarkerShape::Diamond, c, 8.0, 0.0));
        let square45 = vertices_of(&marker_path(MarkerShape::Square, c, 8.0, 45.0));
        for v in &diamond {
            assert!(square45.iter().any(|s| near(*s, *v)));
        }
    }

    const EVERYWHERE: [f32; 4] = [-1e6, -1e6, 1e6, 1e6];

    /// Along a 100 pt line every 12 pt from 0: at 0, 12, … 96, each with
    /// the direction of its segment; an offset shifts them all; a line
    /// shorter than the offset still gets one, at its midpoint.
    #[test]
    fn markers_go_along_lines_at_their_spacing() {
        // Right 60 pt, then down 40 pt.
        let line = [[0.0, 0.0], [60.0, 0.0], [60.0, 40.0]];
        let a = along(&line, 12.0, 0.0, &EVERYWHERE);
        assert_eq!(a.len(), 9, "{a:?}");
        let along_x: Vec<f32> = a.iter().take(6).map(|m| m.at[0]).collect();
        assert_eq!(along_x, [0.0, 12.0, 24.0, 36.0, 48.0, 60.0]);
        assert!(a[..6].iter().all(|m| m.direction == 0.0));
        // Downwards (y down) is 90° clockwise.
        assert!(near(a[6].at, [60.0, 12.0]));
        assert!(a[6..].iter().all(|m| m.direction == 90.0), "{a:?}");

        let shifted = along(&line, 12.0, 5.0, &EVERYWHERE);
        assert_eq!(shifted.len(), 8);
        assert!(near(shifted[0].at, [5.0, 0.0]));
        assert!(near(shifted[7].at, [60.0, 29.0]));

        let short = along(&[[0.0, 0.0], [4.0, 0.0]], 12.0, 10.0, &EVERYWHERE);
        assert_eq!(short.len(), 1);
        assert!(near(short[0].at, [2.0, 0.0]));

        // A ring is walked round to its start.
        let ring = [
            [0.0, 0.0],
            [10.0, 0.0],
            [10.0, 10.0],
            [0.0, 10.0],
            [0.0, 0.0],
        ];
        let round = along(&ring, 10.0, 0.0, &EVERYWHERE);
        let dirs: Vec<f32> = round.iter().map(|m| m.direction).collect();
        assert_eq!(dirs, [0.0, 0.0, 90.0, 180.0], "its start marked once");
        let offset = along(&ring, 10.0, 5.0, &EVERYWHERE);
        let dirs: Vec<f32> = offset.iter().map(|m| m.direction).collect();
        assert_eq!(dirs, [0.0, 90.0, 180.0, -90.0]);
    }

    /// Only markers inside the clip are made, and the walk keeps its count
    /// past segments out of sight: the markers in view sit where they
    /// would on the whole line.
    #[test]
    fn markers_along_lines_keep_to_the_clip() {
        let line = [[-1e5, 0.0], [-50.0, 0.0], [50.0, 0.0], [1e5, 0.0]];
        let clip = [-30.0, -10.0, 30.0, 10.0];
        let a = along(&line, 10.0, 3.0, &clip);
        // The whole line has markers at -1e5 + 3 + 10k.
        let want = [-27.0, -17.0, -7.0, 3.0, 13.0, 23.0];
        assert_eq!(a.len(), want.len(), "{a:?}");
        for (m, x) in a.iter().zip(want) {
            assert!((m.at[0] - x).abs() < 0.05, "{a:?}");
        }
        // A tiny spacing is drawn at the least spacing.
        let dense = along(&[[0.0, 0.0], [10.0, 0.0]], 1e-6, 0.0, &EVERYWHERE);
        assert_eq!(dense.len(), 21);
    }

    #[test]
    fn vertices_and_midpoints() {
        let ring = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 0.0]];
        let v = vertices(&ring, &EVERYWHERE);
        assert_eq!(v.len(), 3, "the closing vertex once");
        let line = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0]];
        assert_eq!(vertices(&line, &EVERYWHERE).len(), 3);
        assert_eq!(vertices(&line, &[5.0, -1.0, 11.0, 1.0]).len(), 1);

        let m = midpoint(&line).unwrap();
        assert!(near(m.at, [10.0, 0.0]));
        let m = midpoint(&[[0.0, 0.0], [0.0, 30.0]]).unwrap();
        assert!(near(m.at, [0.0, 15.0]) && m.direction == 90.0);
        assert_eq!(midpoint(&[[3.0, 4.0]]).unwrap().at, [3.0, 4.0]);
        assert_eq!(midpoint(&[]), None);
    }
}
