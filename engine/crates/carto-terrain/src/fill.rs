//! Bounded, deterministic IDW over original support after source composition.
use crate::{BudgetedTerrainTile, TerrainReadControl, TerrainReadError};
use carto_core::terrain::{BoundedIdwV1, GridWindow, ProcessingGrid, TerrainTile, TerrainValues};
use std::collections::BinaryHeap;

fn configuration(message: impl Into<String>) -> TerrainReadError {
    TerrainReadError::InvalidConfiguration(message.into())
}

pub fn fill_support_window(
    grid: &ProcessingGrid,
    requested: GridWindow,
    policy: &BoundedIdwV1,
) -> Result<GridWindow, TerrainReadError> {
    grid.validate().map_err(|e| configuration(e.to_string()))?;
    policy
        .validate()
        .map_err(|e| configuration(e.to_string()))?;
    requested
        .checked_cells()
        .ok_or_else(|| configuration("invalid fill output window"))?;
    let radius = (2.0 * policy.max_hole_radius_m).max(policy.search_radius_m);
    let halo = (radius / grid.resolution_m).ceil() + 1.0;
    if !halo.is_finite() || halo > f64::from(u32::MAX / 2) {
        return Err(configuration(
            "fill halo exceeds representable window dimensions",
        ));
    }
    let halo = halo as u32;
    let expanded = GridWindow {
        x: requested
            .x
            .checked_sub(i64::from(halo))
            .ok_or_else(|| configuration("fill halo origin overflow"))?,
        y: requested
            .y
            .checked_sub(i64::from(halo))
            .ok_or_else(|| configuration("fill halo origin overflow"))?,
        width: requested
            .width
            .checked_add(2 * halo)
            .ok_or_else(|| configuration("fill halo width overflow"))?,
        height: requested
            .height
            .checked_add(2 * halo)
            .ok_or_else(|| configuration("fill halo height overflow"))?,
    };
    expanded
        .checked_cells()
        .ok_or_else(|| configuration("fill support size overflow"))?;
    Ok(expanded)
}

#[derive(Debug, Clone, Copy)]
struct Donor {
    distance: f64,
    index: usize,
}
impl PartialEq for Donor {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}
impl Eq for Donor {}
impl PartialOrd for Donor {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Donor {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.distance
            .total_cmp(&other.distance)
            .then(self.index.cmp(&other.index))
    }
}

/// Support must be precisely fill_support_window(). No filled sample becomes a
/// donor and no original valid value is changed. Return only complete output.
pub fn fill_bounded_idw_v1(
    grid: &ProcessingGrid,
    requested: GridWindow,
    support: &TerrainTile,
    policy: &BoundedIdwV1,
    control: &TerrainReadControl,
) -> Result<BudgetedTerrainTile, TerrainReadError> {
    control.check_cancelled()?;
    let expected = fill_support_window(grid, requested, policy)?;
    support
        .validate()
        .map_err(|e| configuration(e.to_string()))?;
    if support.window != expected {
        return Err(configuration(
            "IDW support window does not include its fixed component/donor halo",
        ));
    }
    let TerrainValues::Elevation(samples) = &support.values else {
        return Err(configuration("IDW requires elevation support"));
    };
    let count = samples.len();
    let output_count = requested
        .checked_cells()
        .ok_or_else(|| configuration("invalid output window"))?;
    let output_bytes = output_count
        .checked_mul(6)
        .ok_or_else(|| configuration("output byte count overflow"))?;
    let output_reservation = control.reserve_bytes(output_bytes as u64)?;
    let donor_cap = count.min(policy.max_neighbors as usize);
    let scratch_bytes = count
        .checked_mul(1 + size_of::<usize>())
        .and_then(|n| {
            donor_cap
                .checked_mul(2 * size_of::<Donor>())
                .and_then(|d| n.checked_add(d))
        })
        .ok_or_else(|| configuration("fill scratch byte count overflow"))?;
    let _scratch_reservation = control.reserve_bytes(scratch_bytes as u64)?;
    let cell_area = grid.resolution_m * grid.resolution_m;
    if !cell_area.is_finite() {
        return Err(configuration("processing cell area is not representable"));
    }
    let w = expected.width as usize;
    let h = expected.height as usize;
    let global = |index: usize| {
        (
            expected.x + (index % w) as i64,
            expected.y + (index / w) as i64,
        )
    };
    let in_grid =
        |x: i64, y: i64| x >= 0 && y >= 0 && (x as u64) < grid.width && (y as u64) < grid.height;
    let output_index = |x: i64, y: i64| {
        let col = x - requested.x;
        let row = y - requested.y;
        (col >= 0
            && row >= 0
            && col < i64::from(requested.width)
            && row < i64::from(requested.height))
        .then(|| row as usize * requested.width as usize + col as usize)
    };
    let mut output = TerrainTile {
        window: requested,
        values: TerrainValues::Elevation(crate::provider::filled_buffer(output_count, f32::NAN)?),
        valid: crate::provider::filled_buffer(output_count, false)?,
        filled: crate::provider::filled_buffer(output_count, false)?,
    };
    for (i, &value) in samples.iter().enumerate() {
        if i % 4096 == 0 {
            control.check_cancelled()?;
        }
        let (x, y) = global(i);
        if support.valid[i] && !in_grid(x, y) {
            return Err(configuration("off-grid fill support must be invalid"));
        }
        if let Some(j) = output_index(x, y) {
            if let TerrainValues::Elevation(values) = &mut output.values {
                values[j] = value;
            }
            output.valid[j] = support.valid[i];
            output.filled[j] = support.filled[i];
        }
    }
    let mut visited = crate::provider::filled_buffer(count, false)?;
    let mut component = crate::provider::buffer(count)?;
    let mut nearest = BinaryHeap::<Donor>::new();
    nearest
        .try_reserve_exact(donor_cap)
        .map_err(|e| TerrainReadError::AllocationFailed(e.to_string()))?;
    let mut ordered = crate::provider::buffer(donor_cap)?;
    let search_cells = (policy.search_radius_m / grid.resolution_m).floor() as usize;
    for start in 0..count {
        if start % 4096 == 0 {
            control.check_cancelled()?;
        }
        let (sx, sy) = global(start);
        if visited[start]
            || support.valid[start]
            || !in_grid(sx, sy)
            || output_index(sx, sy).is_none()
        {
            continue;
        }
        component.clear();
        component.push(start);
        visited[start] = true;
        let mut cursor = 0;
        let mut open = false;
        let (mut min_x, mut max_x, mut min_y, mut max_y) = (sx, sx, sy, sy);
        while cursor < component.len() {
            if cursor % 4096 == 0 {
                control.check_cancelled()?;
            }
            let i = component[cursor];
            cursor += 1;
            let (x, y) = global(i);
            min_x = min_x.min(x);
            max_x = max_x.max(x);
            min_y = min_y.min(y);
            max_y = max_y.max(y);
            let col = i % w;
            let row = i / w;
            for (nx, ny) in [(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)] {
                if !in_grid(nx, ny)
                    || nx < expected.x
                    || ny < expected.y
                    || nx >= expected.x + w as i64
                    || ny >= expected.y + h as i64
                {
                    open = true;
                    continue;
                }
                let next = match (nx - x, ny - y) {
                    (-1, 0) => row * w + col - 1,
                    (1, 0) => row * w + col + 1,
                    (0, -1) => (row - 1) * w + col,
                    _ => (row + 1) * w + col,
                };
                if !visited[next] && !support.valid[next] {
                    visited[next] = true;
                    component.push(next);
                }
            }
        }
        let radius = ((max_x - min_x + 1) as f64 * grid.resolution_m)
            .hypot((max_y - min_y + 1) as f64 * grid.resolution_m)
            / 2.0;
        if open
            || component.len() as f64 * cell_area > policy.max_hole_area_m2
            || radius > policy.max_hole_radius_m
        {
            continue;
        }
        for &i in &component {
            control.check_cancelled()?;
            let (x, y) = global(i);
            let Some(out) = output_index(x, y) else {
                continue;
            };
            let col = i % w;
            let row = i / w;
            nearest.clear();
            for dy in row.saturating_sub(search_cells)..=row.saturating_add(search_cells).min(h - 1)
            {
                control.check_cancelled()?;
                for dx in
                    col.saturating_sub(search_cells)..=col.saturating_add(search_cells).min(w - 1)
                {
                    let candidate = dy * w + dx;
                    if !support.valid[candidate] || support.filled[candidate] {
                        continue;
                    }
                    let distance = ((dx as f64 - col as f64) * grid.resolution_m)
                        .hypot((dy as f64 - row as f64) * grid.resolution_m);
                    if distance > policy.search_radius_m {
                        continue;
                    }
                    let donor = Donor {
                        distance,
                        index: candidate,
                    };
                    if nearest.len() < donor_cap {
                        nearest.push(donor);
                    } else if nearest.peek().is_some_and(|worst| donor < *worst) {
                        nearest.pop();
                        nearest.push(donor);
                    }
                }
            }
            if nearest.len() < policy.min_neighbors as usize {
                continue;
            }
            ordered.clear();
            ordered.extend(nearest.iter().copied());
            ordered.sort_unstable();
            let minimum = ordered[0].distance;
            let (mut sum, mut weight_sum) = (0.0, 0.0);
            for donor in &ordered {
                let weight = (minimum / donor.distance).powf(policy.power);
                sum += f64::from(samples[donor.index]) * weight;
                weight_sum += weight;
            }
            let value = (sum / weight_sum) as f32;
            if !value.is_finite() {
                return Err(TerrainReadError::InvalidSource(
                    "filled elevation is outside finite f32 range".into(),
                ));
            }
            if let TerrainValues::Elevation(values) = &mut output.values {
                values[out] = value;
            }
            output.valid[out] = true;
            output.filled[out] = true;
        }
    }
    control.check_cancelled()?;
    BudgetedTerrainTile::new(output, output_reservation)
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::Crs;

    fn grid() -> ProcessingGrid {
        ProcessingGrid {
            crs: Crs::Epsg { code: 32632 },
            origin: [500_000.0, 5_200_000.0],
            resolution_m: 2.0,
            width: 12,
            height: 10,
        }
    }
    fn policy() -> BoundedIdwV1 {
        BoundedIdwV1 {
            max_hole_area_m2: 4.0,
            max_hole_radius_m: 1.5,
            search_radius_m: 2.1,
            power: 2.0,
            min_neighbors: 4,
            max_neighbors: 4,
        }
    }
    fn support(request: GridWindow, policy: &BoundedIdwV1, holes: &[(i64, i64)]) -> TerrainTile {
        let grid = grid();
        let window = fill_support_window(&grid, request, policy).unwrap();
        let count = window.checked_cells().unwrap();
        let mut values = Vec::with_capacity(count);
        let mut valid = Vec::with_capacity(count);
        for row in 0..window.height {
            for col in 0..window.width {
                let x = window.x + i64::from(col);
                let y = window.y + i64::from(row);
                values.push((2 * x - 3 * y) as f32);
                valid.push(
                    x >= 0
                        && y >= 0
                        && x < grid.width as i64
                        && y < grid.height as i64
                        && !holes.contains(&(x, y)),
                );
            }
        }
        TerrainTile {
            window,
            values: TerrainValues::Elevation(values),
            valid,
            filled: vec![false; count],
        }
    }
    fn full() -> GridWindow {
        GridWindow {
            x: 0,
            y: 0,
            width: 12,
            height: 10,
        }
    }
    fn index(tile: &TerrainTile, x: i64, y: i64) -> usize {
        (y - tile.window.y) as usize * tile.window.width as usize + (x - tile.window.x) as usize
    }
    fn value(tile: &TerrainTile, x: i64, y: i64) -> f32 {
        let TerrainValues::Elevation(values) = &tile.values else {
            panic!("not elevation")
        };
        values[index(tile, x, y)]
    }

    #[test]
    fn a_closed_cell_uses_physical_idw_and_preserves_all_original_values() {
        let p = policy();
        let input = support(full(), &p, &[(4, 4)]);
        let control = TerrainReadControl::new(1024 * 1024).unwrap();
        let output = fill_bounded_idw_v1(&grid(), full(), &input, &p, &control).unwrap();
        assert_eq!(value(&output, 4, 4), -4.0); // Mean of four equidistant cardinal samples.
        assert!(output.filled[index(&output, 4, 4)]);
        for y in 0..10 {
            for x in 0..12 {
                assert!(output.valid[index(&output, x, y)]);
                if (x, y) != (4, 4) {
                    assert_eq!(
                        value(&output, x, y).to_bits(),
                        value(&input, x, y).to_bits()
                    );
                    assert!(!output.filled[index(&output, x, y)]);
                }
            }
        }
        assert_eq!(control.used_bytes(), output.reserved_bytes());
        assert!(control.peak_bytes() > control.used_bytes());
        drop(output);
        assert_eq!(control.used_bytes(), 0);
    }

    #[test]
    fn connectivity_is_four_way_and_open_or_oversized_components_stay_missing() {
        let p = policy();
        for (holes, should_fill) in [
            (vec![(4, 4), (5, 5)], true),  // Diagonal cells are separate components.
            (vec![(4, 4), (5, 4)], false), // Eight square metres exceeds four.
            ((0..=4).map(|x| (x, 4)).collect(), false), // Connected to domain edge.
        ] {
            let input = support(full(), &p, &holes);
            let out = fill_bounded_idw_v1(
                &grid(),
                full(),
                &input,
                &p,
                &TerrainReadControl::new(1024 * 1024).unwrap(),
            )
            .unwrap();
            for (x, y) in holes {
                assert_eq!(out.valid[index(&out, x, y)], should_fill);
            }
        }
        let p = BoundedIdwV1 {
            max_hole_area_m2: 100.0,
            ..p
        };
        let input = support(full(), &p, &[(4, 4), (5, 4)]); // Bbox half-diagonal sqrt(20)/2 > 1.5m.
        let out = fill_bounded_idw_v1(
            &grid(),
            full(),
            &input,
            &p,
            &TerrainReadControl::new(1024 * 1024).unwrap(),
        )
        .unwrap();
        assert!(!out.valid[index(&out, 4, 4)]);
    }

    #[test]
    fn filled_samples_never_feed_another_fill_and_ties_use_global_row_then_column() {
        let p = BoundedIdwV1 {
            min_neighbors: 1,
            max_neighbors: 1,
            ..policy()
        };
        let mut input = support(full(), &p, &[(4, 4)]);
        let north = index(&input, 4, 3);
        let east = index(&input, 5, 4);
        input.filled[north] = true;
        if let TerrainValues::Elevation(values) = &mut input.values {
            values[north] = 10_000.0;
            values[east] = 999.0;
        }
        let out = fill_bounded_idw_v1(
            &grid(),
            full(),
            &input,
            &p,
            &TerrainReadControl::new(1024 * 1024).unwrap(),
        )
        .unwrap();
        assert_eq!(value(&out, 4, 4), value(&input, 3, 4)); // West wins tie with east/south; north is filled.
        assert_eq!(value(&out, 4, 3), 10_000.0);
        let p = BoundedIdwV1 {
            min_neighbors: 4,
            max_neighbors: 4,
            ..p
        };
        let out = fill_bounded_idw_v1(
            &grid(),
            full(),
            &input,
            &p,
            &TerrainReadControl::new(1024 * 1024).unwrap(),
        )
        .unwrap();
        assert!(!out.valid[index(&out, 4, 4)]);
    }

    #[test]
    fn full_and_reverse_tiled_windows_match_at_cross_boundary_holes() {
        let p = BoundedIdwV1 {
            max_hole_area_m2: 20.0,
            max_hole_radius_m: 3.0,
            search_radius_m: 6.0,
            min_neighbors: 3,
            max_neighbors: 8,
            ..policy()
        };
        let holes = [(5, 4), (6, 4), (8, 7)];
        let control = TerrainReadControl::new(1024 * 1024).unwrap();
        let whole =
            fill_bounded_idw_v1(&grid(), full(), &support(full(), &p, &holes), &p, &control)
                .unwrap();
        for y in [5, 0] {
            for x in [6, 0] {
                let request = GridWindow {
                    x,
                    y,
                    width: 6,
                    height: 5,
                };
                let tile = fill_bounded_idw_v1(
                    &grid(),
                    request,
                    &support(request, &p, &holes),
                    &p,
                    &control,
                )
                .unwrap();
                for row in y..y + 5 {
                    for col in x..x + 6 {
                        assert_eq!(
                            tile.valid[index(&tile, col, row)],
                            whole.valid[index(&whole, col, row)]
                        );
                        assert_eq!(
                            tile.filled[index(&tile, col, row)],
                            whole.filled[index(&whole, col, row)]
                        );
                        assert_eq!(
                            value(&tile, col, row).to_bits(),
                            value(&whole, col, row).to_bits()
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn signed_window_limits_are_checked_before_component_addressing() {
        let p = policy();
        let control = TerrainReadControl::new(1024 * 1024).unwrap();
        // Both axes exercise exclusive-end overflow before any allocation.
        for (x, y) in [(i64::MAX, 0), (0, i64::MAX), (i64::MIN, 0), (0, i64::MIN)] {
            let requested = GridWindow {
                x,
                y,
                width: 1,
                height: 1,
            };
            assert!(fill_support_window(&grid(), requested, &p).is_err());
        }
        // Representable windows near either signed limit are all outside the
        // processing domain. They remain missing without entering the BFS or
        // overflowing coordinate subtraction/neighbour calculations.
        for origin in [i64::MIN + 16, i64::MAX - 16] {
            let requested = GridWindow {
                x: origin,
                y: origin,
                width: 2,
                height: 2,
            };
            let window = fill_support_window(&grid(), requested, &p).unwrap();
            let count = window.checked_cells().unwrap();
            let support = TerrainTile {
                window,
                values: TerrainValues::Elevation(vec![f32::NAN; count]),
                valid: vec![false; count],
                filled: vec![false; count],
            };
            let output = fill_bounded_idw_v1(&grid(), requested, &support, &p, &control).unwrap();
            assert!(output.valid.iter().all(|v| !v));
            assert!(output.filled.iter().all(|v| !v));
        }
        assert_eq!(control.used_bytes(), 0);
    }

    #[test]
    fn bad_halos_exhausted_budgets_and_cancellation_are_errors_not_extra_missing_cells() {
        let p = policy();
        let input = support(full(), &p, &[(4, 4)]);
        let small = TerrainReadControl::new(1).unwrap();
        assert!(matches!(
            fill_bounded_idw_v1(&grid(), full(), &input, &p, &small),
            Err(TerrainReadError::BudgetExceeded { .. })
        ));
        assert_eq!(small.used_bytes(), 0);
        let control = TerrainReadControl::new(1024 * 1024).unwrap();
        control.cancel();
        assert!(matches!(
            fill_bounded_idw_v1(&grid(), full(), &input, &p, &control),
            Err(TerrainReadError::Cancelled)
        ));
        let mut bad = input.clone();
        bad.window.x += 1;
        assert!(
            fill_bounded_idw_v1(
                &grid(),
                full(),
                &bad,
                &p,
                &TerrainReadControl::new(1024 * 1024).unwrap()
            )
            .is_err()
        );
        assert!(
            fill_support_window(
                &grid(),
                GridWindow {
                    x: i64::MIN,
                    ..full()
                },
                &p
            )
            .is_err()
        );
        let mut tiny = grid();
        tiny.origin = [0.0, 0.0];
        tiny.resolution_m = 1e-100;
        assert!(fill_support_window(&tiny, full(), &p).is_err());
    }
}
