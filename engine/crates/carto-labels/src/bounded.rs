//! Export-only admission. A zero-byte call is a cancellation checkpoint.
//!
//! Charges are conservative cumulative allocation allowances (including Vec
//! growth and native tree bookkeeping), not a claim about process RSS. Existing
//! canvas algorithms retain their APIs; exports refuse an expansion instead of
//! dropping features when its allowance is exhausted.
use std::cmp::Ordering;
use std::collections::BinaryHeap;

pub type Admission<'a> = dyn FnMut(u64) -> Result<(), String> + 'a;

pub(crate) fn bytes(count: usize, per: usize) -> Result<u64, String> {
    count
        .checked_mul(per)
        .and_then(|n| u64::try_from(n).ok())
        .ok_or_else(|| "label allocation size overflow".into())
}
pub(crate) fn count(value: f32) -> Result<usize, String> {
    if !value.is_finite() || value < 0.0 || f64::from(value) >= usize::MAX as f64 {
        return Err("label expansion is not representable".into());
    }
    Ok(value as usize)
}
pub(crate) fn vec<T>(count: usize, admit: &mut Admission<'_>) -> Result<Vec<T>, String> {
    // Allow capacity rounding, but verify it before the vector can be filled.
    let allowed = count
        .checked_mul(2)
        .and_then(|n| n.checked_add(8))
        .ok_or("label allocation size overflow")?;
    admit(bytes(allowed, std::mem::size_of::<T>())?)?;
    let mut out = Vec::new();
    out.try_reserve_exact(count)
        .map_err(|e| format!("label allocation failed: {e}"))?;
    if out.capacity() > allowed {
        return Err("label allocation exceeded admitted capacity".into());
    }
    Ok(out)
}
pub(crate) fn points(rings: &[Vec<[f32; 2]>]) -> Result<usize, String> {
    rings.iter().try_fold(0usize, |n, r| {
        n.checked_add(r.len())
            .ok_or_else(|| "label geometry size overflow".into())
    })
}

#[derive(Clone, Copy, Debug)]
struct Cell {
    centre: [f64; 2],
    half: f64,
    distance: f64,
    maximum: f64,
}
impl PartialEq for Cell {
    fn eq(&self, rhs: &Self) -> bool {
        self.maximum == rhs.maximum
    }
}
impl Eq for Cell {}
impl PartialOrd for Cell {
    fn partial_cmp(&self, rhs: &Self) -> Option<Ordering> {
        Some(self.cmp(rhs))
    }
}
impl Ord for Cell {
    fn cmp(&self, rhs: &Self) -> Ordering {
        self.maximum.total_cmp(&rhs.maximum)
    }
}

fn cell(
    centre: [f64; 2],
    half: f64,
    rings: &[Vec<[f32; 2]>],
    admit: &mut Admission<'_>,
) -> Result<Cell, String> {
    let mut inside = false;
    let mut distance = f64::INFINITY;
    for ring in rings {
        for i in 0..ring.len() {
            if i % 256 == 0 {
                admit(0)?;
            }
            let a = ring[i].map(f64::from);
            let b = ring[(i + 1) % ring.len()].map(f64::from);
            if (a[1] > centre[1]) != (b[1] > centre[1])
                && centre[0] < (b[0] - a[0]) * (centre[1] - a[1]) / (b[1] - a[1]) + a[0]
            {
                inside = !inside;
            }
            let d = [b[0] - a[0], b[1] - a[1]];
            let length = d[0] * d[0] + d[1] * d[1];
            let t = if length > 0.0 {
                (((centre[0] - a[0]) * d[0] + (centre[1] - a[1]) * d[1]) / length).clamp(0.0, 1.0)
            } else {
                0.0
            };
            distance =
                distance.min((centre[0] - a[0] - t * d[0]).hypot(centre[1] - a[1] - t * d[1]));
        }
    }
    if !inside {
        distance = -distance;
    }
    let maximum = distance + half * std::f64::consts::SQRT_2;
    if !maximum.is_finite() {
        return Err("polygon pole has a non-finite distance".into());
    }
    Ok(Cell {
        centre,
        half,
        distance,
        maximum,
    })
}

/// Half-pixel pole search with borrowed input and a fallible, admitted queue.
/// Uses the same best-first square subdivision and distance tolerance as the
/// canvas polylabel search. Queue admission precedes every capacity increase;
/// cancellation is checked during edge scans and every subdivision.
pub fn pole_bounded(
    rings: &[Vec<[f32; 2]>],
    admit: &mut Admission<'_>,
) -> Result<Option<[f32; 2]>, String> {
    admit(0)?;
    let Some(outer) = rings.first().filter(|r| r.len() >= 3) else {
        return Ok(None);
    };
    if rings
        .iter()
        .flatten()
        .any(|p| p.iter().any(|v| !v.is_finite()))
    {
        return Err("non-finite polygon pole input".into());
    }
    let mut lo = [f64::INFINITY; 2];
    let mut hi = [f64::NEG_INFINITY; 2];
    for p in outer {
        for k in 0..2 {
            lo[k] = lo[k].min(f64::from(p[k]));
            hi[k] = hi[k].max(f64::from(p[k]));
        }
    }
    let size = (hi[0] - lo[0]).min(hi[1] - lo[1]);
    if size <= 0.0 {
        return Ok(None);
    }
    // Area-weighted centroid, exterior minus holes, translated near the input.
    let mut area = 0.0;
    let mut moment = [0.0; 2];
    for (ri, ring) in rings.iter().enumerate() {
        let mut a = 0.0;
        let mut m = [0.0; 2];
        for i in 0..ring.len() {
            if i % 256 == 0 {
                admit(0)?;
            }
            let p = [f64::from(ring[i][0]) - lo[0], f64::from(ring[i][1]) - lo[1]];
            let q = [
                f64::from(ring[(i + 1) % ring.len()][0]) - lo[0],
                f64::from(ring[(i + 1) % ring.len()][1]) - lo[1],
            ];
            let cross = p[0] * q[1] - q[0] * p[1];
            a += cross;
            for k in 0..2 {
                m[k] += (p[k] + q[k]) * cross;
            }
        }
        let sign = a.signum() * if ri == 0 { 1.0 } else { -1.0 };
        area += a * sign;
        for k in 0..2 {
            moment[k] += m[k] * sign;
        }
    }
    if area <= 0.0 {
        return Ok(None);
    }
    let centroid = [
        lo[0] + moment[0] / (3.0 * area),
        lo[1] + moment[1] / (3.0 * area),
    ];
    let mut best = cell(centroid, 0.0, rings, admit)?;
    let bbox = cell(
        [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0],
        0.0,
        rings,
        admit,
    )?;
    // Preserve the pinned polylabel 3.3 initial-guess ordering.
    if bbox.distance < best.distance {
        best = bbox;
    }
    let nx = ((hi[0] - lo[0]) / size).ceil();
    let ny = ((hi[1] - lo[1]) / size).ceil();
    if nx >= usize::MAX as f64 || ny >= usize::MAX as f64 {
        return Err("polygon pole grid exceeds address space".into());
    }
    let initial = (nx as usize)
        .checked_mul(ny as usize)
        .ok_or("polygon pole grid overflow")?;
    let mut initial_cells = vec::<Cell>(initial, admit)?;
    for x in 0..nx as usize {
        for y in 0..ny as usize {
            initial_cells.push(cell(
                [
                    lo[0] + x as f64 * size + size / 2.0,
                    lo[1] + y as f64 * size + size / 2.0,
                ],
                size / 2.0,
                rings,
                admit,
            )?);
        }
    }
    let mut heap = BinaryHeap::from(initial_cells);
    while let Some(c) = heap.pop() {
        admit(0)?;
        if c.distance > best.distance {
            best = c;
        }
        if c.maximum - best.distance <= 0.5 {
            continue;
        }
        let h = c.half / 2.0;
        if h <= 0.0 || c.centre[0] + h == c.centre[0] || c.centre[1] + h == c.centre[1] {
            return Err("polygon pole subdivision lost precision".into());
        }
        if heap.capacity() - heap.len() < 4 {
            let allowed = heap
                .capacity()
                .checked_mul(2)
                .and_then(|n| n.checked_add(8))
                .ok_or("polygon pole queue overflow")?;
            admit(bytes(allowed, std::mem::size_of::<Cell>())?)?;
            heap.try_reserve_exact(allowed.saturating_sub(heap.len()))
                .map_err(|e| format!("polygon pole queue allocation failed: {e}"))?;
            if heap.capacity() > allowed {
                return Err("polygon pole queue exceeded admitted capacity".into());
            }
        }
        // BinaryHeap::extend has a different equal-priority heap layout than
        // repeated push for a small heap; preserve the pinned quadtree's exact
        // four-cell extension order as well as its comparator.
        let cells = [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)].map(|(sx, sy)| {
            cell(
                [c.centre[0] + sx * h, c.centre[1] + sy * h],
                h,
                rings,
                admit,
            )
        });
        let [a, b, c, d] = cells;
        heap.extend([a?, b?, c?, d?]);
    }
    let p = best.centre.map(|v| v as f32);
    Ok(crate::geom::point_in_rings(p, rings).then_some(p))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Budget, Candidate, candidates::*, obstacles::*};
    fn allowance(limit: u64) -> impl FnMut(u64) -> Result<(), String> {
        let mut used = 0u64;
        move |bytes| {
            used = used.checked_add(bytes).ok_or("overflow")?;
            if used > limit {
                Err("budget".into())
            } else {
                Ok(())
            }
        }
    }
    const EXTENT: [f32; 4] = [-10.0, -4.0, 10.0, 4.0];
    #[test]
    fn bounded_candidate_equations_match_canvas() {
        let mut admit = allowance(32 * 1024 * 1024);
        let point = PointOptions {
            leader: Some(30.0),
            ..Default::default()
        };
        assert_eq!(
            point_candidates_bounded(EXTENT, [20.0, 20.0], point, &mut admit).unwrap(),
            point_candidates(EXTENT, [20.0, 20.0], point)
        );
        let line = [[0.0, 0.0], [40.0, 1.0], [100.0, 0.0], [160.0, 5.0]];
        let options = LineOptions {
            repeat: Some(40.0),
            ..Default::default()
        };
        assert_eq!(
            line_candidates_bounded(EXTENT, &line, options, &mut admit).unwrap(),
            line_candidates(EXTENT, &line, options)
        );
        let parts = vec![vec![vec![
            [0.0, 0.0],
            [120.0, 0.0],
            [120.0, 40.0],
            [0.0, 40.0],
        ]]];
        for follow_shape in [false, true] {
            let options = PolygonOptions {
                follow_shape,
                ..Default::default()
            };
            assert_eq!(
                polygon_candidates_bounded(EXTENT, &parts, options, &mut admit).unwrap(),
                polygon_candidates(EXTENT, &parts, options)
            );
        }
    }
    #[test]
    fn short_candidate_paths_do_not_copy_the_entire_contour_but_repeats_stay_bounded() {
        let line: Vec<_> = (0..16_384).map(|i| [i as f32 * 10., 0.]).collect();
        const LIMIT: u64 = 2 << 20;
        // Even the old first candidate plus base Polyline charge exceeds this
        // allowance; actual20-point-wide labels contain at most4 path points.
        assert!((line.len() as u64 + 2) * 192 + line.len() as u64 * 64 > LIMIT);
        let options = LineOptions::default();
        let ordinary = line_candidates(EXTENT, &line, options);
        assert_eq!(ordinary.len(), 1);
        assert!(ordinary[0].len() > 1);
        assert!(
            ordinary[0]
                .iter()
                .all(|p| p.path.as_ref().unwrap().len() <= 4)
        );
        assert_eq!(
            line_candidates_bounded(EXTENT, &line, options, &mut allowance(LIMIT)).unwrap(),
            ordinary
        );
        let mut limit = allowance(LIMIT);
        let mut polls = 0;
        let error = line_candidates_bounded(
            EXTENT,
            &line,
            LineOptions {
                repeat: Some(20.),
                ..options
            },
            &mut |bytes| {
                if bytes == 0 {
                    polls += 1;
                }
                limit(bytes)
            },
        )
        .unwrap_err();
        assert_eq!(error, "budget");
        assert!(polls > 10, "real repeated candidate work must have started");
    }

    #[test]
    fn repeats_and_leaders_refuse_before_expansion() {
        let mut admit = allowance(4096);
        assert!(
            line_candidates_bounded(
                EXTENT,
                &[[0.0, 0.0], [1.0e9, 0.0]],
                LineOptions {
                    repeat: Some(1.0),
                    ..Default::default()
                },
                &mut admit
            )
            .is_err()
        );
        assert!(
            point_candidates_bounded(
                EXTENT,
                [0.0, 0.0],
                PointOptions {
                    leader: Some(1.0e9),
                    ..Default::default()
                },
                &mut allowance(4096)
            )
            .is_err()
        );
    }
    #[test]
    fn obstacle_incidence_budget_and_equations() {
        let rings = vec![
            vec![[0.0, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]],
            vec![[20.0, 20.0], [80.0, 20.0], [80.0, 80.0], [20.0, 80.0]],
        ];
        assert_eq!(
            fill_obstacles_bounded(&rings, 8.0, Some(1), &mut allowance(1 << 20)).unwrap(),
            fill_obstacles(&rings, 8.0, Some(1))
        );
        let line = [[0.0, 0.0], [70.0, 40.0]];
        assert_eq!(
            stroke_obstacles_bounded(&line, 2.0, 8.0, None, &mut allowance(1 << 20)).unwrap(),
            stroke_obstacles(&line, 2.0, 8.0, None)
        );
        assert!(fill_obstacles_bounded(&rings, 0.0001, None, &mut allowance(4096)).is_err());
    }
    #[test]
    fn pole_queue_admission_cancellation_and_holes() {
        let rings = vec![
            vec![[0.0, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]],
            vec![[20.0, 20.0], [80.0, 20.0], [80.0, 80.0], [20.0, 80.0]],
        ];
        let p = pole_bounded(&rings, &mut allowance(1 << 20))
            .unwrap()
            .unwrap();
        let ordinary = crate::pole(&rings).unwrap();
        assert_eq!(p, ordinary);
        let thin = vec![vec![[0.0, 0.0], [1.0e8, 0.0], [1.0e8, 0.01], [0.0, 0.01]]];
        assert!(pole_bounded(&thin, &mut allowance(4096)).is_err());
        let mut polls = 0;
        let err = pole_bounded(&rings, &mut |_| {
            polls += 1;
            if polls > 30 {
                Err("cancelled".into())
            } else {
                Ok(())
            }
        })
        .unwrap_err();
        assert_eq!(err, "cancelled");
    }
    #[test]
    fn placement_matches_and_cancels_after_admission() {
        let cs: Vec<_> = (0..30)
            .map(|i| {
                Candidate::boxed(
                    i,
                    [i as f32 * 5.0, 0.0, i as f32 * 5.0 + 7.0, 5.0],
                    1.0,
                    0.0,
                )
            })
            .collect();
        assert_eq!(
            crate::place_with_bounded(&cs, &[], Budget::default(), &mut allowance(1 << 20))
                .unwrap(),
            crate::place_with(&cs, &[], Budget::default())
        );
        let mut polls = 0;
        let error = crate::place_with_bounded(&cs, &[], Budget::default(), &mut |bytes| {
            if bytes == 0 {
                polls += 1;
            }
            if polls > 10 {
                Err("cancelled".into())
            } else {
                Ok(())
            }
        })
        .unwrap_err();
        assert_eq!(error, "cancelled");
        assert!(crate::place_with_bounded(&cs, &[], Budget::default(), &mut allowance(0)).is_err());
    }
}
