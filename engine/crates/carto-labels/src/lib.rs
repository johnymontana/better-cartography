//! Label placement (PLAN §3.3, §4.3).
//!
//! [`candidates`] generates the positions a label can take: eight around a
//! point (with optional leader lines), curved along a line with repeats, at
//! a polygon's pole of inaccessibility, or curved along its centreline or
//! straight along its longest chord.
//! [`obstacles`] turns symbols labels must not cover into boxes: along
//! strokes, and over the interiors of fills. The placer,
//! [`place_with`], seeds an R-tree with the obstacles, places labels greedily
//! by priority, each at its cheapest candidate that collides with nothing,
//! then refines the result within an iteration [`Budget`]:
//!
//! 1. **Repair.** For each unplaced label, in priority order, and each of its
//!    candidates: the placed labels in the way move to another of their
//!    candidates if they can; one that cannot is evicted if it has a lower
//!    priority. Either way the unplaced label goes in, or nothing changes.
//! 2. **Annealing.** Random moves of placed labels to other free
//!    candidates, a costlier one accepted with probability
//!    `exp(-Δcost / T)` as `T` cools, each round followed by a repair. This
//!    opens room that no single move would.
//! 3. **Polish.** Every label moves to its cheapest free candidate.
//!
//! No step removes a label except to place one of higher priority, so the
//! result never ranks below the greedy one. The output is deterministic: the
//! random moves come from a fixed xorshift seed, and ties are broken by label
//! id and position rather than input order, so shuffling the candidates
//! places the same labels at the same positions.

pub mod bounded;
pub mod candidates;
pub use bounded::pole_bounded;
mod geom;
pub mod obstacles;

pub use candidates::{
    LineOptions, PointOptions, PolygonOptions, Position, line_candidates, point_candidates, pole,
    polygon_candidates,
};
pub use geom::{clip_polyline, clip_polylines_bounded, clip_ring, ring_area};
pub use obstacles::{Obstacle, fill_obstacles, stroke_obstacles};

use geom::Box2;
pub use geom::overlaps;
use rstar::{AABB, RTree, RTreeObject};

/// One possible position for a label. Boxes are `[min_x, min_y, max_x,
/// max_y]` in output pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    /// Candidates with the same id are alternatives for one label, of which
    /// at most one is placed.
    pub label_id: u64,
    /// Higher-priority labels are placed first. A label's priority is the
    /// highest of its candidates'.
    pub priority: f32,
    /// The layer the label belongs to, for [`Obstacle::layer`].
    pub layer: Option<u32>,
    pub position: Position,
}

impl Candidate {
    pub fn new(label_id: u64, priority: f32, position: Position) -> Self {
        Candidate {
            label_id,
            priority,
            layer: None,
            position,
        }
    }

    /// A candidate covering one box, anchored at its centre.
    pub fn boxed(label_id: u64, bbox: Box2, priority: f32, cost: f32) -> Self {
        Candidate::new(label_id, priority, Position::boxed(bbox, cost))
    }

    pub fn in_layer(self, layer: u32) -> Self {
        Candidate {
            layer: Some(layer),
            ..self
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placed {
    pub label_id: u64,
    /// Index into the input candidate slice.
    pub candidate_index: usize,
}

/// How much refinement [`place_with`] may do after the greedy pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budget {
    /// Candidate evaluations (collision tests) the refinement may spend. Zero
    /// is greedy placement alone.
    pub iterations: u32,
    /// Seed of the annealing's random moves.
    pub seed: u64,
}

impl Budget {
    /// No refinement.
    pub const GREEDY: Budget = Budget {
        iterations: 0,
        seed: DEFAULT_SEED,
    };
}

const DEFAULT_SEED: u64 = 0x2545_f491_4f6c_dd1d;

impl Default for Budget {
    /// 20 000 evaluations: a few milliseconds, within the label pass's
    /// 100 ms for 5 000 candidates (`benches/place.rs`).
    fn default() -> Self {
        Budget {
            iterations: 20_000,
            seed: DEFAULT_SEED,
        }
    }
}

/// [`place_with`] without obstacles, with the default [`Budget`].
pub fn place(candidates: &[Candidate]) -> Vec<Placed> {
    place_with(candidates, &[], Budget::default())
}

/// Place labels: at most one candidate per label, no two placed candidates'
/// boxes overlapping (touching is fine), none overlapping an obstacle that
/// [blocks](Obstacle::blocks) it. Sorted by label id. See the [crate
/// docs](crate) for the method.
pub fn place_with(candidates: &[Candidate], obstacles: &[Obstacle], budget: Budget) -> Vec<Placed> {
    let mut placer = Placer::new(candidates, obstacles, budget.iterations);
    placer.greedy();
    if budget.iterations > 0 {
        while placer.repair() {}
        placer.anneal(&mut XorShift::new(budget.seed));
    }
    placer.polish();
    while placer.repair() {}
    placer.result()
}

/// Export placement with pre-admitted tree/index/owner storage and cancellable
/// refinement. RTree's internal allocations have no fallible public allocator;
/// its nodes and temporary bulk-load copies are covered conservatively before
/// entering it. This is application admission, not a total native-RSS bound.
pub fn place_with_bounded(
    candidates: &[Candidate],
    obstacles: &[Obstacle],
    budget: Budget,
    admit: &mut bounded::Admission<'_>,
) -> Result<Vec<Placed>, String> {
    let boxes = candidates.iter().try_fold(0usize, |n, c| {
        n.checked_add(c.position.boxes.len())
            .ok_or("label box count overflow")
    })?;
    let bytes = bounded::bytes(candidates.len(), 1024)?
        .checked_add(bounded::bytes(boxes, 512)?)
        .and_then(|n| n.checked_add(bounded::bytes(obstacles.len(), 256).ok()?))
        .ok_or("label placement allocation overflow")?;
    admit(bytes)?;
    let error = std::cell::RefCell::new(None);
    let callback = std::cell::RefCell::new(admit);
    let cancelled = || {
        if error.borrow().is_some() {
            return true;
        }
        if let Err(e) = (callback.borrow_mut())(0) {
            *error.borrow_mut() = Some(e);
            true
        } else {
            false
        }
    };
    let mut placer =
        Placer::new_checked(candidates, obstacles, budget.iterations, Some(&cancelled));
    placer.greedy();
    if budget.iterations > 0 {
        while !cancelled() && placer.repair() {}
        placer.anneal(&mut XorShift::new(budget.seed));
    }
    placer.polish();
    while !cancelled() && placer.repair() {}
    if cancelled() {
        return Err(error
            .into_inner()
            .unwrap_or_else(|| "label placement cancelled".into()));
    }
    Ok(placer.result())
}

/// A label: its candidates, cheapest first.
#[derive(Debug)]
struct Label {
    id: u64,
    priority: f32,
    candidates: Vec<usize>,
}

/// A placed candidate's box in the R-tree.
#[derive(Debug, Clone, PartialEq)]
struct Occupied {
    aabb: AABB<[f32; 2]>,
    /// Index into `Placer::labels`.
    label: usize,
}

impl RTreeObject for Occupied {
    type Envelope = AABB<[f32; 2]>;
    fn envelope(&self) -> Self::Envelope {
        self.aabb
    }
}

#[derive(Debug, Clone)]
struct Blocker(Obstacle);

impl RTreeObject for Blocker {
    type Envelope = AABB<[f32; 2]>;
    fn envelope(&self) -> Self::Envelope {
        aabb(&self.0.bbox)
    }
}

fn aabb(b: &Box2) -> AABB<[f32; 2]> {
    AABB::from_corners([b[0], b[1]], [b[2], b[3]])
}

fn corners(a: &AABB<[f32; 2]>) -> Box2 {
    let (lo, hi) = (a.lower(), a.upper());
    [lo[0], lo[1], hi[0], hi[1]]
}

fn sane(p: f32) -> f32 {
    if p.is_nan() { f32::MIN } else { p }
}

struct Placer<'a> {
    cancelled: Option<&'a dyn Fn() -> bool>,
    candidates: &'a [Candidate],
    /// In placement order: priority, highest first, then label id.
    labels: Vec<Label>,
    /// Per candidate: whether an obstacle (or a non-finite box) rules it out.
    blocked: Vec<bool>,
    occupied: RTree<Occupied>,
    /// Per label: its placed candidate.
    at: Vec<Option<usize>>,
    spent: u32,
    limit: u32,
}

impl<'a> Placer<'a> {
    fn new(candidates: &'a [Candidate], obstacles: &[Obstacle], limit: u32) -> Self {
        Self::new_checked(candidates, obstacles, limit, None)
    }
    fn new_checked(
        candidates: &'a [Candidate],
        obstacles: &[Obstacle],
        limit: u32,
        cancelled: Option<&'a dyn Fn() -> bool>,
    ) -> Self {
        let stopped = || cancelled.is_some_and(|check| check());
        let obstacles = RTree::bulk_load(
            obstacles
                .iter()
                .filter(|o| o.bbox.iter().all(|v| v.is_finite()))
                .map(|o| Blocker(*o))
                .collect(),
        );
        let blocked = candidates
            .iter()
            .map(|c| {
                stopped()
                    || c.position.boxes.is_empty()
                    || c.position.boxes.iter().any(|b| {
                        stopped()
                            || !b.iter().all(|v| v.is_finite())
                            || obstacles
                                .locate_in_envelope_intersecting(&aabb(b))
                                .any(|o| {
                                    stopped() || (o.0.blocks(c.layer) && overlaps(&o.0.bbox, b))
                                })
                    })
            })
            .collect();

        // Group by label id, then order the labels and each label's
        // candidates without regard to input order.
        let mut order: Vec<usize> = (0..candidates.len()).collect();
        order.sort_by_key(|&i| candidates[i].label_id);
        let mut labels: Vec<Label> = Vec::new();
        for i in order {
            if stopped() {
                break;
            }
            let c = &candidates[i];
            match labels.last_mut() {
                Some(l) if l.id == c.label_id => {
                    l.priority = l.priority.max(sane(c.priority));
                    l.candidates.push(i);
                }
                _ => labels.push(Label {
                    id: c.label_id,
                    priority: sane(c.priority),
                    candidates: vec![i],
                }),
            }
        }
        for l in &mut labels {
            l.candidates.sort_by(|&a, &b| {
                let (pa, pb) = (&candidates[a].position, &candidates[b].position);
                pa.cost
                    .total_cmp(&pb.cost)
                    .then_with(|| cmp_boxes(&pa.bbox(), &pb.bbox()))
                    .then_with(|| pa.anchor[0].total_cmp(&pb.anchor[0]))
                    .then_with(|| pa.anchor[1].total_cmp(&pb.anchor[1]))
                    .then(a.cmp(&b))
            });
        }
        labels.sort_by(|a, b| b.priority.total_cmp(&a.priority).then(a.id.cmp(&b.id)));
        let n = labels.len();
        Placer {
            cancelled,
            candidates,
            labels,
            blocked,
            occupied: RTree::new(),
            at: vec![None; n],
            spent: 0,
            limit,
        }
    }

    fn cancelled(&self) -> bool {
        self.cancelled.is_some_and(|check| check())
    }

    fn cost(&self, c: usize) -> f32 {
        self.candidates[c].position.cost
    }

    /// The placed labels candidate `c` overlaps, each once, in placement order.
    fn blockers(&self, c: usize) -> Vec<usize> {
        let mut out = Vec::new();
        for b in &self.candidates[c].position.boxes {
            if self.cancelled() {
                return Vec::new();
            }
            for o in self.occupied.locate_in_envelope_intersecting(&aabb(b)) {
                if self.cancelled() {
                    return Vec::new();
                }
                if overlaps(&corners(&o.aabb), b) && !out.contains(&o.label) {
                    out.push(o.label);
                }
            }
        }
        out.sort_unstable();
        out
    }

    /// Whether `c` could go in with only label `except` (its own) moved out.
    fn is_free(&self, c: usize, except: Option<usize>) -> bool {
        !self.cancelled() && !self.blocked[c] && self.blockers(c).iter().all(|&b| Some(b) == except)
    }

    fn put(&mut self, label: usize, c: usize) {
        debug_assert!(self.at[label].is_none());
        for b in &self.candidates[c].position.boxes {
            if self.cancelled() {
                return;
            }
            self.occupied.insert(Occupied {
                aabb: aabb(b),
                label,
            });
        }
        self.at[label] = Some(c);
    }

    fn take(&mut self, label: usize) {
        if let Some(c) = self.at[label].take() {
            for b in &self.candidates[c].position.boxes {
                if self.cancelled() {
                    return;
                }
                self.occupied.remove(&Occupied {
                    aabb: aabb(b),
                    label,
                });
            }
        }
    }

    fn greedy(&mut self) {
        for l in 0..self.labels.len() {
            if self.cancelled() {
                return;
            }
            let found = self.labels[l]
                .candidates
                .iter()
                .copied()
                .find(|&c| self.is_free(c, None));
            if let Some(c) = found {
                self.put(l, c);
            }
        }
    }

    /// One repair pass over the unplaced labels; whether anything changed.
    fn repair(&mut self) -> bool {
        let mut changed = false;
        for l in 0..self.labels.len() {
            if self.cancelled() {
                return false;
            }
            if self.at[l].is_some() {
                continue;
            }
            for k in 0..self.labels[l].candidates.len() {
                if self.cancelled() {
                    return false;
                }
                if self.spent >= self.limit {
                    return changed;
                }
                self.spent += 1;
                let c = self.labels[l].candidates[k];
                if self.blocked[c] {
                    continue;
                }
                let blockers = self.blockers(c);
                if blockers.is_empty() {
                    self.put(l, c);
                    changed = true;
                    break;
                }
                if self.make_room(l, c, &blockers) {
                    changed = true;
                    break;
                }
            }
        }
        changed
    }

    /// Put unplaced label `l` at `c`, moving `blockers` (placed labels in
    /// the way, in placement order) to their cheapest free candidates and
    /// evicting those that cannot move if they rank strictly below `l`.
    /// Returns `false`, having changed nothing, when a blocker can neither.
    fn make_room(&mut self, l: usize, c: usize, blockers: &[usize]) -> bool {
        let saved: Vec<(usize, usize)> = blockers
            .iter()
            .filter_map(|&b| Some((b, self.at[b]?)))
            .collect();
        for &(b, _) in &saved {
            if self.cancelled() {
                return false;
            }
            self.take(b);
        }
        self.put(l, c);
        let mut moved = Vec::new();
        let mut ok = true;
        for &(b, old) in &saved {
            if self.cancelled() {
                return false;
            }
            let mut found = None;
            for k in 0..self.labels[b].candidates.len() {
                if self.cancelled() {
                    return false;
                }
                let alt = self.labels[b].candidates[k];
                if alt == old {
                    continue;
                }
                self.spent = self.spent.saturating_add(1);
                if self.is_free(alt, None) {
                    found = Some(alt);
                    break;
                }
            }
            match found {
                Some(alt) => {
                    self.put(b, alt);
                    moved.push(b);
                }
                None if self.labels[b].priority < self.labels[l].priority => {}
                None => {
                    ok = false;
                    break;
                }
            }
        }
        if !ok {
            for b in moved {
                if self.cancelled() {
                    return false;
                }
                self.take(b);
            }
            self.take(l);
            for (b, old) in saved {
                if self.cancelled() {
                    return false;
                }
                self.put(b, old);
            }
        }
        ok
    }

    /// Rounds of random moves, each followed by a repair pass, while labels
    /// remain unplaced, the budget lasts and repairs keep succeeding.
    fn anneal(&mut self, rng: &mut XorShift) {
        const MOVES_PER_ROUND: usize = 64;
        const STALE_ROUNDS: u32 = 4;
        const COOLING: f32 = 0.8;
        let mut temperature = 1.0f32;
        let mut stale = 0;
        while self.spent < self.limit && stale < STALE_ROUNDS && self.at.contains(&None) {
            if self.cancelled() {
                return;
            }
            let movable: Vec<usize> = (0..self.labels.len())
                .filter(|&l| self.at[l].is_some() && self.labels[l].candidates.len() > 1)
                .collect();
            if movable.is_empty() {
                return;
            }
            for _ in 0..MOVES_PER_ROUND {
                if self.cancelled() {
                    return;
                }
                if self.spent >= self.limit {
                    break;
                }
                self.spent += 1;
                let l = movable[rng.below(movable.len())];
                let Some(current) = self.at[l] else { continue };
                let options = &self.labels[l].candidates;
                let alt = options[rng.below(options.len())];
                if alt == current || !self.is_free(alt, Some(l)) {
                    continue;
                }
                let delta = self.cost(alt) - self.cost(current);
                if delta <= 0.0 || rng.unit() < (-delta / temperature).exp() {
                    self.take(l);
                    self.put(l, alt);
                }
            }
            stale = if self.repair() { 0 } else { stale + 1 };
            temperature *= COOLING;
        }
    }

    /// Move every placed label to its cheapest free candidate.
    fn polish(&mut self) {
        for l in 0..self.labels.len() {
            if self.cancelled() {
                return;
            }
            let Some(current) = self.at[l] else { continue };
            let better = self.labels[l]
                .candidates
                .iter()
                .copied()
                .take_while(|&c| self.cost(c) < self.cost(current))
                .find(|&c| self.is_free(c, Some(l)));
            if let Some(c) = better {
                self.take(l);
                self.put(l, c);
            }
        }
    }

    fn result(&self) -> Vec<Placed> {
        let mut out: Vec<Placed> = self
            .labels
            .iter()
            .zip(&self.at)
            .filter_map(|(label, at)| {
                Some(Placed {
                    label_id: label.id,
                    candidate_index: (*at)?,
                })
            })
            .collect();
        out.sort_by_key(|p| p.label_id);
        out
    }
}

fn cmp_boxes(a: &Box2, b: &Box2) -> std::cmp::Ordering {
    a.iter()
        .zip(b)
        .map(|(x, y)| x.total_cmp(y))
        .find(|o| o.is_ne())
        .unwrap_or(std::cmp::Ordering::Equal)
}

/// xorshift64: a tiny deterministic generator, so the placer needs no `rand`.
struct XorShift(u64);

impl XorShift {
    fn new(seed: u64) -> Self {
        XorShift(seed | 1)
    }

    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    /// Uniform in `0..n` (`n > 0`), near enough.
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    /// Uniform in `0..1`.
    fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(label_id: u64, bbox: Box2, priority: f32, cost: f32) -> Candidate {
        Candidate::boxed(label_id, bbox, priority, cost)
    }

    #[test]
    fn non_overlapping_all_placed() {
        let cs = vec![
            c(1, [0.0, 0.0, 10.0, 5.0], 1.0, 0.0),
            c(2, [20.0, 0.0, 30.0, 5.0], 1.0, 0.0),
        ];
        assert_eq!(place(&cs).len(), 2);
    }

    #[test]
    fn higher_priority_wins_conflict() {
        let cs = vec![
            c(1, [0.0, 0.0, 10.0, 5.0], 1.0, 0.0),
            c(2, [5.0, 0.0, 15.0, 5.0], 5.0, 0.0),
        ];
        let p = place(&cs);
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].label_id, 2);
    }

    #[test]
    fn falls_back_to_next_candidate() {
        let cs = vec![
            c(1, [0.0, 0.0, 10.0, 5.0], 5.0, 0.0),
            c(2, [5.0, 0.0, 15.0, 5.0], 1.0, 0.0), // collides with label 1
            c(2, [0.0, 10.0, 10.0, 15.0], 1.0, 1.0), // free
        ];
        let p = place(&cs);
        assert_eq!(p.len(), 2);
        assert_eq!(
            p[1],
            Placed {
                label_id: 2,
                candidate_index: 2
            }
        );
    }

    #[test]
    fn touching_boxes_do_not_collide() {
        let cs = vec![
            c(1, [0.0, 0.0, 10.0, 5.0], 1.0, 0.0),
            c(2, [10.0, 0.0, 20.0, 5.0], 1.0, 0.0),
        ];
        assert_eq!(place(&cs).len(), 2);
    }

    #[test]
    fn every_box_of_a_candidate_is_tested_not_its_bounding_box() {
        // A diagonal chain of two boxes, and a box in the empty corner of
        // the chain's bounding box: both fit.
        let chain = Position {
            boxes: vec![[0.0, 0.0, 10.0, 10.0], [20.0, 20.0, 30.0, 30.0]],
            ..Position::boxed([0.0; 4], 0.0)
        };
        let cs = vec![
            Candidate::new(1, 2.0, chain.clone()),
            c(2, [20.0, 0.0, 30.0, 10.0], 1.0, 0.0),
            // Over the chain's second box: loses.
            c(3, [25.0, 25.0, 35.0, 35.0], 1.0, 0.0),
        ];
        let ids: Vec<u64> = place(&cs).iter().map(|p| p.label_id).collect();
        assert_eq!(ids, [1, 2]);
    }

    #[test]
    fn obstacles_block_other_layers_only() {
        let cs = [
            c(1, [0.0, 0.0, 10.0, 5.0], 1.0, 0.0),
            c(1, [0.0, 20.0, 10.0, 25.0], 1.0, 1.0),
            c(2, [0.0, 0.0, 10.0, 5.0], 1.0, 0.0).in_layer(7),
        ];
        // A marker under the first position: label 1 moves, label 2 (on
        // the same spot, separately) cannot.
        let marker = Obstacle::new([2.0, 2.0, 4.0, 4.0]);
        let p = place_with(&cs[..2], &[marker], Budget::default());
        assert_eq!(p[0].candidate_index, 1);
        assert!(place_with(&cs[2..], &[marker], Budget::default()).is_empty());
        // A road of layer 7 blocks label 1 but not label 2, of layer 7.
        let road = Obstacle {
            bbox: [0.0, 1.0, 50.0, 2.0],
            layer: Some(7),
        };
        assert_eq!(
            place_with(&cs[..2], &[road], Budget::default())[0].candidate_index,
            1
        );
        assert_eq!(place_with(&cs[2..], &[road], Budget::default()).len(), 1);
    }

    #[test]
    fn refinement_moves_a_label_to_make_room() {
        // A takes its cheapest spot, which is B's only one; A has another.
        let cs = vec![
            c(1, [0.0, 0.0, 10.0, 5.0], 2.0, 0.0),
            c(1, [0.0, 10.0, 10.0, 15.0], 2.0, 1.0),
            c(2, [5.0, 0.0, 15.0, 5.0], 1.0, 0.0),
        ];
        assert_eq!(place_with(&cs, &[], Budget::GREEDY).len(), 1);
        let p = place_with(&cs, &[], Budget::default());
        assert_eq!(
            p,
            [
                Placed {
                    label_id: 1,
                    candidate_index: 1
                },
                Placed {
                    label_id: 2,
                    candidate_index: 2
                }
            ]
        );
    }

    #[test]
    fn annealing_opens_room_no_single_move_would() {
        // H (3) blocks M (2); H's other spot is taken by L (1), which has a
        // costlier spot free. Greedy places H and L; repair alone cannot
        // place M (H cannot move while L sits there, and H outranks M).
        let cs = vec![
            c(1, [0.0, 0.0, 10.0, 10.0], 3.0, 0.0), // H
            c(1, [20.0, 0.0, 30.0, 10.0], 3.0, 1.0),
            c(2, [5.0, 0.0, 15.0, 10.0], 2.0, 0.0), // M, under H
            c(3, [25.0, 0.0, 35.0, 10.0], 1.0, 0.0), // L, on H's other spot
            c(3, [25.0, 20.0, 35.0, 30.0], 1.0, 1.0), // L's free spot
        ];
        assert_eq!(place_with(&cs, &[], Budget::GREEDY).len(), 2);
        let p = place_with(&cs, &[], Budget::default());
        let at: Vec<(u64, usize)> = p.iter().map(|p| (p.label_id, p.candidate_index)).collect();
        assert_eq!(at, [(1, 1), (2, 2), (3, 4)]);
    }

    #[test]
    fn a_lower_priority_label_is_evicted_for_a_higher_one() {
        // U's only spot overlaps H's first spot and L's only spot. Greedy
        // places H and L. The repair moves H to its other spot and evicts L,
        // which ranks below U.
        let cs = vec![
            c(1, [0.0, 0.0, 10.0, 10.0], 3.0, 0.0), // H
            c(1, [0.0, 30.0, 10.0, 40.0], 3.0, 1.0),
            c(2, [5.0, 0.0, 25.0, 10.0], 2.0, 0.0),  // U
            c(3, [15.0, 0.0, 30.0, 10.0], 1.0, 0.0), // L
        ];
        let greedy: Vec<u64> = place_with(&cs, &[], Budget::GREEDY)
            .iter()
            .map(|p| p.label_id)
            .collect();
        assert_eq!(greedy, [1, 3]);
        let p = place(&cs);
        let at: Vec<(u64, usize)> = p.iter().map(|p| (p.label_id, p.candidate_index)).collect();
        assert_eq!(at, [(1, 1), (2, 2)]);

        // At equal priorities nothing is evicted: the lower id keeps its spot.
        let tie = vec![
            c(1, [0.0, 0.0, 10.0, 10.0], 1.0, 0.0),
            c(2, [5.0, 0.0, 15.0, 10.0], 1.0, 0.0),
        ];
        let p = place(&tie);
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].label_id, 1);
    }

    /// Many overlapping candidates from a fixed seed.
    fn crowd(n: u64) -> Vec<Candidate> {
        let mut rng = XorShift::new(42);
        let mut out = Vec::new();
        for id in 0..n {
            let (x, y) = (rng.unit() * 400.0, rng.unit() * 300.0);
            let priority = (rng.below(5)) as f32;
            for (k, &(ux, uy)) in candidates::POINT_DIRECTIONS.iter().enumerate() {
                let (x0, y0) = (x + f32::from(ux) * 25.0, y + f32::from(uy) * 8.0);
                out.push(c(id, [x0, y0, x0 + 40.0, y0 + 12.0], priority, k as f32));
            }
        }
        out
    }

    fn placed_boxes(cs: &[Candidate], p: &[Placed]) -> Vec<(u64, [u32; 4])> {
        let mut out: Vec<(u64, [u32; 4])> = p
            .iter()
            .map(|p| {
                let b = cs[p.candidate_index].position.bbox();
                (p.label_id, b.map(f32::to_bits))
            })
            .collect();
        out.sort();
        out
    }

    #[test]
    fn placement_is_deterministic_and_ignores_input_order() {
        let cs = crowd(150);
        let a = place(&cs);
        assert_eq!(a, place(&cs), "same input, same output");
        assert!(a.windows(2).all(|w| w[0].label_id < w[1].label_id));
        // No two placed boxes overlap.
        for (i, p) in a.iter().enumerate() {
            for q in &a[i + 1..] {
                let (bp, bq) = (
                    cs[p.candidate_index].position.bbox(),
                    cs[q.candidate_index].position.bbox(),
                );
                assert!(!overlaps(&bp, &bq), "{p:?} {q:?}");
            }
        }
        // Reversed and interleaved: the same labels in the same places.
        let mut shuffled: Vec<Candidate> = cs.iter().rev().cloned().collect();
        let half = shuffled.len() / 2;
        let (front, back) = shuffled.split_at(half);
        shuffled = back
            .iter()
            .zip(front)
            .flat_map(|(x, y)| [x.clone(), y.clone()])
            .chain(back[front.len()..].iter().cloned())
            .collect();
        assert_eq!(shuffled.len(), cs.len());
        let b = place(&shuffled);
        assert_eq!(placed_boxes(&cs, &a), placed_boxes(&shuffled, &b));
    }

    #[test]
    fn refinement_never_places_fewer_or_lower_ranked_labels() {
        let cs = crowd(300);
        let greedy = place_with(&cs, &[], Budget::GREEDY);
        let refined = place(&cs);
        assert!(refined.len() >= greedy.len());
        let weight = |p: &[Placed]| -> Vec<usize> {
            // Placed labels per priority, highest first.
            let mut counts = vec![0; 5];
            for x in p {
                counts[4 - cs[x.candidate_index].priority as usize] += 1;
            }
            counts
        };
        assert!(
            weight(&refined) >= weight(&greedy),
            "{:?} {:?}",
            weight(&refined),
            weight(&greedy)
        );
    }
}
