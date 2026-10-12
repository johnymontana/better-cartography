//! MarchingSquaresV1: sample-centre cells, strict original support and canonical
//! global edge addresses. The caller owns bounded global stitching/storage.
//!
//! Exact-level samples are on the high side. Zero-length segments are retained
//! until stitching so exact vertices cannot sever a neighbouring path. Plateau
//! interiors emit nothing. Four-edge saddles use the bilinear determinant; an
//! exact-zero saddle connects edges top/right and bottom/left. No epsilon or
//! per-tile coordinate rounding participates in topology.
use crate::{TerrainReadControl, TerrainReadError};
use carto_core::derived_terrain::ContourSettings;
use carto_core::terrain::{GridWindow, ProcessingGrid, TerrainTile, TerrainValues};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ContourEdge {
    pub level: i64,
    /// 0: horizontal (left to right), 1: vertical (top to bottom).
    pub axis: u8,
    pub x: i64,
    pub y: i64,
}
impl ContourEdge {
    /// Fixed-width stable endpoint identity, independent of tile traversal.
    pub fn key(self) -> String {
        format!(
            "{:016x}{:02x}{:016x}{:016x}",
            self.level as u64, self.axis, self.x as u64, self.y as u64
        )
    }
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ContourEndpoint {
    pub edge: ContourEdge,
    pub point: [f64; 2],
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ContourSegment {
    pub a: ContourEndpoint,
    pub b: ContourEndpoint,
}

fn invalid(message: impl Into<String>) -> TerrainReadError {
    TerrainReadError::InvalidConfiguration(message.into())
}

/// Emit each owned cell exactly once. `samples` includes its right/bottom halo;
/// ownership is absolute and never inferred from the sample-buffer dimensions.
/// `max_levels_per_cell` rejects pathological intervals instead of truncating.
pub fn emit_segments(
    grid: &ProcessingGrid,
    samples: &TerrainTile,
    cells: GridWindow,
    settings: &ContourSettings,
    max_levels_per_cell: u32,
    control: &TerrainReadControl,
    mut emit: impl FnMut(ContourSegment) -> Result<(), TerrainReadError>,
) -> Result<(), TerrainReadError> {
    settings.validate().map_err(invalid)?;
    grid.validate().map_err(|e| invalid(e.to_string()))?;
    if max_levels_per_cell == 0 {
        return Err(invalid("contour level limit must be positive"));
    }
    let TerrainValues::Elevation(values) = &samples.values else {
        return Err(invalid("contours require physical elevation"));
    };
    let count = u64::from(samples.window.width) * u64::from(samples.window.height);
    if values.len() as u64 != count
        || samples.valid.len() as u64 != count
        || samples.filled.len() as u64 != count
    {
        return Err(invalid("contour sample dimensions differ"));
    }
    let offset_x = cells
        .x
        .checked_sub(samples.window.x)
        .ok_or_else(|| invalid("cell address overflow"))?;
    let offset_y = cells
        .y
        .checked_sub(samples.window.y)
        .ok_or_else(|| invalid("cell address overflow"))?;
    if cells.x < 0
        || cells.y < 0
        || cells.width == 0
        || cells.height == 0
        || cells.x.checked_add(i64::from(cells.width)).is_none()
        || cells.y.checked_add(i64::from(cells.height)).is_none()
        || offset_x < 0
        || offset_y < 0
        || (cells.x as u64)
            .checked_add(u64::from(cells.width))
            .is_none_or(|x| x >= grid.width)
        || (cells.y as u64)
            .checked_add(u64::from(cells.height))
            .is_none_or(|y| y >= grid.height)
        || offset_x as u64 + u64::from(cells.width) >= u64::from(samples.window.width)
        || offset_y as u64 + u64::from(cells.height) >= u64::from(samples.window.height)
    {
        return Err(invalid(
            "owned contour cells need right/bottom sample support inside the grid",
        ));
    }
    let stride = samples.window.width as usize;
    for row in 0..cells.height {
        control.check_cancelled()?;
        for column in 0..cells.width {
            let i =
                (offset_y as usize + row as usize) * stride + offset_x as usize + column as usize;
            let indices = [i, i + 1, i + stride + 1, i + stride];
            if indices
                .iter()
                .any(|&i| !samples.valid[i] || samples.filled[i])
            {
                continue;
            }
            let z = indices.map(|i| f64::from(values[i]));
            if !z.iter().all(|z| z.is_finite()) {
                return Err(invalid("valid contour support must be finite"));
            }
            let min = z.into_iter().fold(f64::INFINITY, f64::min);
            let max = z.into_iter().fold(f64::NEG_INFINITY, f64::max);
            if min == max {
                continue;
            }
            let lower = ((min - settings.base_m()) / settings.interval_m()).floor();
            let upper = ((max - settings.base_m()) / settings.interval_m()).ceil();
            if !lower.is_finite()
                || !upper.is_finite()
                || lower.abs() > (1_u64 << 52) as f64
                || upper.abs() > (1_u64 << 52) as f64
            {
                return Err(invalid("contour level index exceeds exact numeric range"));
            }
            // Division can round across an integer at an exact physical
            // threshold. Expand one index, then compare the actual versioned
            // threshold equation; no elevation epsilon or clamp is introduced.
            let exact_limit = 1_i64 << 52;
            let mut lower = (lower as i64 - 1).max(-exact_limit);
            let mut upper = (upper as i64 + 1).min(exact_limit);
            while lower <= upper && settings.elevation_m(lower).map_err(invalid)? < min {
                lower += 1;
            }
            while upper >= lower && settings.elevation_m(upper).map_err(invalid)? > max {
                upper -= 1;
            }
            if upper < lower {
                continue;
            }
            if upper - lower + 1 > i64::from(max_levels_per_cell) {
                return Err(invalid(
                    "too many contour levels in one cell; increase the interval",
                ));
            }
            for level in lower..=upper {
                control.check_cancelled()?;
                let height = settings.elevation_m(level).map_err(invalid)?;
                for segment in march_cell(
                    grid,
                    cells.x + i64::from(column),
                    cells.y + i64::from(row),
                    level,
                    height,
                    z,
                )?
                .into_iter()
                .flatten()
                {
                    emit(segment)?;
                }
            }
        }
    }
    Ok(())
}

/// At most two segments; no allocation and no unordered endpoint matching.
pub fn march_cell(
    grid: &ProcessingGrid,
    x: i64,
    y: i64,
    level: i64,
    elevation_m: f64,
    z: [f64; 4],
) -> Result<[Option<ContourSegment>; 2], TerrainReadError> {
    if !elevation_m.is_finite() || !z.iter().all(|z| z.is_finite()) {
        return Err(invalid("contour cell heights must be finite"));
    }
    if x < 0
        || y < 0
        || x as u64 >= grid.width.saturating_sub(1)
        || y as u64 >= grid.height.saturating_sub(1)
    {
        return Err(invalid("contour cell is outside its processing grid"));
    }
    let right = x
        .checked_add(1)
        .ok_or_else(|| invalid("contour cell address overflow"))?;
    let bottom = y
        .checked_add(1)
        .ok_or_else(|| invalid("contour cell address overflow"))?;
    let high = z.map(|z| z >= elevation_m);
    let r = grid.resolution_m;
    // Each shared edge uses the same direction and arithmetic in both cells.
    let edges = [
        (0, x, y, z[0], z[1], [r, 0.0]),
        (1, right, y, z[1], z[2], [0.0, -r]),
        (0, x, bottom, z[3], z[2], [r, 0.0]),
        (1, x, y, z[0], z[3], [0.0, -r]),
    ];
    let pairs = [(0, 1), (1, 2), (3, 2), (0, 3)];
    let mut active = [None; 4];
    let mut count = 0;
    for (i, &(a, b)) in pairs.iter().enumerate() {
        if high[a] == high[b] {
            continue;
        }
        let (axis, ex, ey, a, b, direction) = edges[i];
        let fraction = ((elevation_m - a) / (b - a)).clamp(0.0, 1.0);
        // Compute the start directly from the absolute edge, avoiding alternate
        // origin+r versus grid.center arithmetic at a tile/cell boundary.
        let start = grid.center(ex, ey).map_err(|e| invalid(e.to_string()))?;
        let point = if fraction == 0.0 {
            start
        } else if fraction == 1.0 {
            // The same exact grid vertex can arrive from perpendicular edges.
            // Adding resolution to another centre differs by an ULP for decimal
            // resolutions, so exact endpoints always use their absolute address.
            grid.center(ex + i64::from(axis == 0), ey + i64::from(axis == 1))
                .map_err(|e| invalid(e.to_string()))?
        } else {
            [
                start[0] + fraction * direction[0],
                start[1] + fraction * direction[1],
            ]
        };
        active[i] = Some(ContourEndpoint {
            edge: ContourEdge {
                level,
                axis,
                x: ex,
                y: ey,
            },
            point,
        });
        count += 1;
    }
    let segment = |a: usize, b: usize| {
        active[a]
            .zip(active[b])
            .map(|(a, b)| ContourSegment { a, b })
    };
    Ok(match count {
        0 => [None, None],
        2 => {
            let mut found = active.into_iter().flatten();
            [
                found
                    .next()
                    .zip(found.next())
                    .map(|(a, b)| ContourSegment { a, b }),
                None,
            ]
        }
        4 => {
            let f = z.map(|z| z - elevation_m);
            if f[0] * f[2] - f[1] * f[3] >= 0.0 {
                [segment(0, 1), segment(2, 3)]
            } else {
                [segment(0, 3), segment(1, 2)]
            }
        }
        _ => return Err(invalid("inconsistent contour cell crossing count")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::Crs;
    fn grid() -> ProcessingGrid {
        ProcessingGrid {
            crs: Crs::Epsg { code: 2056 },
            origin: [0., 40.],
            resolution_m: 10.,
            width: 4,
            height: 4,
        }
    }
    #[test]
    fn ramp_shared_edges_are_exact_and_nodata_does_not_bridge() {
        let grid = grid();
        let a = march_cell(&grid, 0, 0, 0, 5., [0., 10., 10., 0.]).unwrap()[0].unwrap();
        let b = march_cell(&grid, 0, 1, 0, 5., [0., 10., 10., 0.]).unwrap()[0].unwrap();
        assert_eq!(a.a.point, [10., 35.]);
        assert_eq!(a.b, b.a);
        let tile = TerrainTile {
            window: GridWindow {
                x: 0,
                y: 0,
                width: 2,
                height: 2,
            },
            values: TerrainValues::Elevation(vec![0., 10., 0., 10.]),
            valid: vec![true, true, false, true],
            filled: vec![false; 4],
        };
        let control = TerrainReadControl::new(1024).unwrap();
        let mut count = 0;
        emit_segments(
            &grid,
            &tile,
            GridWindow {
                x: 0,
                y: 0,
                width: 1,
                height: 1,
            },
            &ContourSettings {
                interval: 5.,
                ..Default::default()
            },
            100,
            &control,
            |_| {
                count += 1;
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(count, 0);
    }
    #[test]
    fn contour_base_rounding_keeps_exact_endpoint_level() {
        let samples = TerrainTile {
            window: GridWindow {
                x: 0,
                y: 0,
                width: 2,
                height: 2,
            },
            values: TerrainValues::Elevation(vec![0.4, 0.5, 0.4, 0.5]),
            valid: vec![true; 4],
            filled: vec![false; 4],
        };
        // (0.5 - 0.2) / 0.1 rounds below 3, but the actual level equation
        // 0.2 + 3*0.1 is exactly 0.5. A floor-only range loses the boundary.
        let mut segments = Vec::new();
        emit_segments(
            &grid(),
            &samples,
            GridWindow {
                x: 0,
                y: 0,
                width: 1,
                height: 1,
            },
            &ContourSettings {
                interval: 0.1,
                base: 0.2,
                ..Default::default()
            },
            10,
            &TerrainReadControl::new(1024).unwrap(),
            |s| {
                segments.push(s);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(segments.len(), 1);
        assert_eq!(segments[0].a.edge.level, 3);
        assert_eq!(segments[0].a.point[0], 15.);
        assert_eq!(segments[0].b.point[0], 15.);
    }
    #[test]
    fn bilinear_saddle_determinant_and_exact_vertex_policy() {
        let grid = grid();
        let positive = march_cell(&grid, 0, 0, 0, 0., [2., -1., 2., -1.]).unwrap();
        assert_eq!(positive[0].unwrap().b.edge.axis, 1);
        assert_eq!(positive[0].unwrap().b.edge.x, 1);
        let negative = march_cell(&grid, 0, 0, 0, 0., [1., -2., 1., -2.]).unwrap();
        assert_eq!(negative[0].unwrap().b.edge.x, 0);
        assert_eq!(
            march_cell(&grid, 0, 0, 0, 0., [1., -1., 1., -1.]).unwrap()[0]
                .unwrap()
                .b
                .edge
                .x,
            1
        );
        assert_eq!(
            march_cell(&grid, 0, 0, 0, 0., [0.; 4]).unwrap(),
            [None, None]
        );
        let zero = march_cell(&grid, 0, 0, 0, 0., [0., -1., -1., -1.]).unwrap()[0].unwrap();
        assert_eq!(zero.a.point, zero.b.point);
        assert_ne!(zero.a.edge, zero.b.edge);
    }
}

/// An exact-level ridge can trace a simple chain out and back. Keep its one
/// undirected copy, with the caller retaining the complete original cell support.
/// This does not use signed area: genuine zero-area figure-eight cycles remain.
pub fn normalize_retraced_chain(
    points: &mut Vec<[f64; 2]>,
    control: &TerrainReadControl,
) -> Result<(), TerrainReadError> {
    control.check_cancelled()?;
    for point in points.iter_mut() {
        for coordinate in point {
            if *coordinate == 0.0 {
                *coordinate = 0.0;
            }
        }
    }
    points.dedup();
    if points.len() < 3 || points.first() != points.last() {
        return Ok(());
    }
    let n = points.len() - 1;
    if !n.is_multiple_of(2) {
        return Ok(());
    }
    let mut turns = [0; 2];
    let mut count = 0usize;
    for i in 0..n {
        if i.is_multiple_of(4096) {
            control.check_cancelled()?;
        }
        if points[(i + n - 1) % n] == points[(i + 1) % n] {
            if count == 2 {
                return Err(invalid(
                    "branching exact-level contour ridge is ambiguous; choose a different base elevation",
                ));
            }
            turns[count] = i;
            count += 1;
        }
    }
    if count != 2 || turns[1] - turns[0] != n / 2 {
        return Ok(());
    }
    let start = turns[0];
    let half = n / 2;
    for i in 0..=half {
        if i.is_multiple_of(4096) {
            control.check_cancelled()?;
        }
        if points[(start + i) % n] != points[(start + n - i) % n] {
            return Ok(());
        }
    }
    // Exact uniqueness proves this is one unbranched chain, not a loop attached
    // to a spur. Allocation is bounded by the already capped feature length.
    let _memory = control.reserve_bytes((half as u64 + 1).saturating_mul(16))?;
    let mut unique = Vec::new();
    unique
        .try_reserve_exact(half + 1)
        .map_err(|e| TerrainReadError::AllocationFailed(e.to_string()))?;
    unique.extend((0..=half).map(|i| points[(start + i) % n]));
    unique.sort_unstable_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    unique.dedup();
    control.check_cancelled()?;
    if unique.len() != half + 1 {
        return Err(invalid(
            "branching exact-level contour ridge is ambiguous; choose a different base elevation",
        ));
    }
    points.pop();
    points.rotate_left(start);
    points.truncate(half + 1);
    Ok(())
}

/// Canonical geometry direction and ring start, after global stitching. Signed
/// zero and consecutive exact-vertex duplicates have one representation. Empty
/// point/zero-length degeneracies are omitted; no nonzero segment is discarded.
pub fn canonicalize_line(points: &mut Vec<[f64; 2]>) -> bool {
    for point in points.iter_mut() {
        for coordinate in point {
            if *coordinate == 0.0 {
                *coordinate = 0.0;
            }
        }
    }
    points.dedup();
    if points.len() < 2 {
        return false;
    }
    let compare = |a: &[f64; 2], b: &[f64; 2]| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1]));
    if points.first() == points.last() {
        points.pop();
        if points.len() < 3 {
            return false;
        }
        // Booth's minimum rotation handles repeated critical vertices in O(n),
        // without allocating or depending on which spool edge was visited first.
        let n = points.len();
        let rotation = |reverse: bool| {
            let at = |i: usize| points[if reverse { n - 1 - i % n } else { i % n }];
            let (mut i, mut j, mut k) = (0, 1, 0);
            while i < n && j < n && k < n {
                match compare(&at(i + k), &at(j + k)) {
                    std::cmp::Ordering::Equal => k += 1,
                    std::cmp::Ordering::Greater => {
                        i += k + 1;
                        if i == j {
                            i += 1;
                        }
                        k = 0;
                    }
                    std::cmp::Ordering::Less => {
                        j += k + 1;
                        if i == j {
                            j += 1;
                        }
                        k = 0;
                    }
                }
            }
            i.min(j) % n
        };
        let forward = rotation(false);
        let backward = rotation(true);
        let reverse = (0..n)
            .find_map(|i| {
                let order = compare(
                    &points[(forward + i) % n],
                    &points[n - 1 - (backward + i) % n],
                );
                (order != std::cmp::Ordering::Equal).then_some(order == std::cmp::Ordering::Greater)
            })
            .unwrap_or(false);
        if reverse {
            points.reverse();
            points.rotate_left(backward);
        } else {
            points.rotate_left(forward);
        }
        points.push(points[0]);
    } else if compare(&points[0], &points[points.len() - 1]) == std::cmp::Ordering::Greater {
        points.reverse();
    }
    true
}

#[cfg(test)]
mod canonical_tests {
    use super::*;
    #[test]
    fn exact_ridges_normalize_without_erasing_zero_area_saddle_cycles() {
        let control = TerrainReadControl::new(4096).unwrap();
        for path in [vec![[1., 1.], [0., 0.]], vec![[1., 1.], [0., 0.], [2., 1.]]] {
            let mut expected = path.clone();
            canonicalize_line(&mut expected);
            let mut cycle = path.clone();
            cycle.extend(path[1..path.len() - 1].iter().rev().copied());
            for reverse in [false, true] {
                for start in 0..cycle.len() {
                    let mut actual = cycle.clone();
                    if reverse {
                        actual.reverse();
                    }
                    actual.rotate_left(start);
                    actual.push(actual[0]);
                    normalize_retraced_chain(&mut actual, &control).unwrap();
                    assert!(canonicalize_line(&mut actual));
                    assert_eq!(actual, expected);
                }
            }
        }
        let mut saddle = vec![
            [0., 0.],
            [1., 1.],
            [0., 2.],
            [-1., 1.],
            [0., 0.],
            [1., -1.],
            [0., -2.],
            [-1., -1.],
            [0., 0.],
        ];
        let expected = saddle.clone();
        normalize_retraced_chain(&mut saddle, &control).unwrap();
        assert_eq!(saddle, expected);
        // Multiple retraced tips are explicitly ambiguous, never silently lost
        // or published as duplicate strokes/label distance.
        let mut branch = vec![
            [0., 0.],
            [1., 0.],
            [2., 1.],
            [1., 0.],
            [2., -1.],
            [1., 0.],
            [0., 0.],
        ];
        assert!(
            normalize_retraced_chain(&mut branch, &control)
                .unwrap_err()
                .to_string()
                .contains("branching")
        );
        assert_eq!(control.used_bytes(), 0);
    }
    #[test]
    fn canonical_ring_every_start_direction_and_repeated_critical_vertex() {
        for ring in [
            vec![[0., 0.], [2., 0.], [2., 2.], [0., 2.]],
            vec![
                [0., 0.],
                [1., 1.],
                [0., 2.],
                [-1., 1.],
                [0., 0.],
                [1., -1.],
                [0., -2.],
                [-1., -1.],
            ],
        ] {
            let mut expected = ring.clone();
            expected.push(expected[0]);
            assert!(canonicalize_line(&mut expected));
            for reverse in [false, true] {
                for start in 0..ring.len() {
                    let mut candidate = ring.clone();
                    if reverse {
                        candidate.reverse();
                    }
                    candidate.rotate_left(start);
                    candidate.push(candidate[0]);
                    assert!(canonicalize_line(&mut candidate));
                    assert_eq!(candidate, expected);
                }
            }
        }
    }
}
