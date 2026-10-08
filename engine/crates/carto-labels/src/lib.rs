//! Label placement.
//!
//! M0 ships the data model and a deterministic greedy placer with R-tree
//! collision. Candidate generation (point offsets, curved line labels,
//! polygon interiors), obstacles and the bounded refinement pass land in M1.

use rstar::{AABB, RTree, RTreeObject};

/// One possible position for a label. Boxes are `[min_x, min_y, max_x, max_y]`
/// in output pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub label_id: u64,
    pub bbox: [f32; 4],
    /// Higher-priority labels are placed first.
    pub priority: f32,
    /// Lower cost is preferred among a label's own candidates.
    pub cost: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placed {
    pub label_id: u64,
    /// Index into the input candidate slice.
    pub candidate_index: usize,
}

#[derive(Debug, Clone)]
struct Occupied {
    aabb: AABB<[f32; 2]>,
}

impl RTreeObject for Occupied {
    type Envelope = AABB<[f32; 2]>;
    fn envelope(&self) -> Self::Envelope {
        self.aabb
    }
}

fn aabb(b: &[f32; 4]) -> AABB<[f32; 2]> {
    AABB::from_corners([b[0], b[1]], [b[2], b[3]])
}

/// Greedy placement: labels by descending priority, each label's candidates
/// by ascending cost; the first candidate that collides with nothing wins.
/// Deterministic for a given input order.
pub fn place(candidates: &[Candidate]) -> Vec<Placed> {
    // Group candidate indices by label, remembering the label's best priority.
    let mut labels: Vec<(u64, f32, Vec<usize>)> = Vec::new();
    for (i, c) in candidates.iter().enumerate() {
        match labels.iter_mut().find(|(id, _, _)| *id == c.label_id) {
            Some((_, prio, idx)) => {
                *prio = prio.max(c.priority);
                idx.push(i);
            }
            None => labels.push((c.label_id, c.priority, vec![i])),
        }
    }
    labels.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));

    let mut tree: RTree<Occupied> = RTree::new();
    let mut placed = Vec::new();
    for (label_id, _, mut idx) in labels {
        idx.sort_by(|a, b| {
            candidates[*a]
                .cost
                .partial_cmp(&candidates[*b].cost)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        for i in idx {
            let env = aabb(&candidates[i].bbox);
            if tree.locate_in_envelope_intersecting(&env).next().is_none() {
                tree.insert(Occupied { aabb: env });
                placed.push(Placed {
                    label_id,
                    candidate_index: i,
                });
                break;
            }
        }
    }
    placed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(label_id: u64, bbox: [f32; 4], priority: f32, cost: f32) -> Candidate {
        Candidate {
            label_id,
            bbox,
            priority,
            cost,
        }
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
}
