//! Bounded explanations derived from the actual placer inputs and result.
//! Inspects alternatives in their original order. Evidence is one observed
//! blocker in the final arrangement, never a claim that no solution exists.
use super::*;
use carto_core::display_list::{LabelDecision, LabelDiagnostics, LabelReason, LabelState};
use carto_labels::{Placed, overlaps};

pub(super) const LIMIT: usize = 256;
const EVIDENCE_BUDGET: usize = 100_000;

#[derive(Default)]
pub(super) struct DecisionTrace {
    pub duplicate: Option<usize>,
    pub clipped: bool,
    unmeasured: bool,
    shield_limit: bool,
    first_candidate: Option<usize>,
    attempted: usize,
    drawn: usize,
}

impl DecisionTrace {
    pub fn start(requests: &[LabelRequest]) -> Vec<Self> {
        // Keys borrow resolved strings; the index never retains feature text.
        let key = |i: usize| {
            let r = &requests[i];
            (r.layer, r.class, r.text.as_str())
        };
        let mut seen = HashMap::new();
        let rank = |i: usize| {
            (
                requests[i].label_override.is_none(),
                requests[i].feature.feature_id,
            )
        };
        for (i, r) in requests.iter().enumerate() {
            if r.suppress_duplicates && !r.label_override.as_ref().is_some_and(|e| e.hidden) {
                let first = seen.entry(key(i)).or_insert(i);
                if rank(i) < rank(*first) {
                    *first = i;
                }
            }
        }
        requests
            .iter()
            .enumerate()
            .map(|(i, r)| {
                let duplicate = if r.suppress_duplicates && r.label_override.is_none() {
                    let first = seen[&key(i)];
                    (first != i).then_some(first)
                } else {
                    None
                };
                Self {
                    duplicate,
                    ..Self::default()
                }
            })
            .collect()
    }

    pub fn extent(&mut self, request: &LabelRequest) -> Option<[f32; 4]> {
        if self.duplicate.is_some() || request.label_override.as_ref().is_some_and(|o| o.hidden) {
            return None;
        }
        if shield::over_limit(request) {
            self.shield_limit = true;
            return None;
        }
        let Some(extent) = extent_of(request) else {
            self.unmeasured = true;
            return None;
        };
        if request.shield.is_some()
            && (extent[2] - extent[0] > 512. || extent[3] - extent[1] > 256.)
        {
            self.shield_limit = true;
            return None;
        }
        Some(extent)
    }

    fn classify(&self, r: &LabelRequest) -> (LabelState, LabelReason) {
        use LabelReason::*;
        use LabelState::*;
        if r.label_override.as_ref().is_some_and(|e| e.hidden) {
            (Hidden, HiddenByEditor)
        } else if self.duplicate.is_some() {
            (Suppressed, DuplicateName)
        } else if self.shield_limit {
            (Unplaced, ShieldLimit)
        } else if self.unmeasured {
            (Unplaced, CannotMeasure)
        } else if r.anchor_px.is_some() && self.clipped {
            (Clipped, OutsideViewport)
        } else if self.drawn > 0 {
            (
                Placed,
                if r.anchor_px.is_some() {
                    ManualPosition
                } else {
                    Automatic
                },
            )
        } else if self.attempted > 0 {
            (Unplaced, NoFreePosition)
        } else if self.clipped {
            (Clipped, OutsideViewport)
        } else {
            (Unplaced, NoCandidate)
        }
    }
}

fn id(r: &LabelRequest) -> String {
    format!(
        "{}:{}:{}:{}",
        r.feature.layer, r.feature.feature_id, r.class[0], r.class[1]
    )
}

pub(super) fn diagnostics(
    pass: &LabelPass,
    mut trace: Vec<DecisionTrace>,
    fixed: &[(usize, Position)],
    owners: &[usize],
    candidates: &[Candidate],
    placed: &[Placed],
    obstacles: &[Obstacle],
) -> LabelDiagnostics {
    let mut result = LabelDiagnostics {
        total: trace.len(),
        ..Default::default()
    };
    for &(r, _) in fixed {
        trace[r].drawn += 1;
    }
    for &r in owners {
        trace[r].attempted += 1;
    }
    for (c, candidate) in candidates.iter().enumerate() {
        trace[owners[candidate.label_id as usize]]
            .first_candidate
            .get_or_insert(c);
    }
    for p in placed {
        trace[owners[p.label_id as usize]].drawn += 1;
    }

    if !pass.required_names.is_empty() {
        result.required_names = required_names(
            pass,
            &trace,
            fixed
                .iter()
                .map(|(i, p)| (*i, p))
                .chain(placed.iter().map(|p| {
                    (
                        owners[p.label_id as usize],
                        &candidates[p.candidate_index].position,
                    )
                })),
        );
    }

    // For ordinary diagnostics, never format a name or build a stable ID for
    // rows beyond the cap. Break ties by class and stable feature ID,
    // independent of the database scan order.
    let requests = &pass.requests;
    let mut rows = Vec::with_capacity(trace.len().min(LIMIT));
    let mut order = std::collections::BinaryHeap::with_capacity(rows.capacity() + 1);
    for (i, t) in trace.iter().enumerate() {
        let r = &requests[i];
        let (count, rank) = match t.classify(r).0 {
            LabelState::Unplaced => (&mut result.unplaced, 0),
            LabelState::Clipped => (&mut result.clipped, 1),
            LabelState::Hidden => (&mut result.hidden, 2),
            LabelState::Suppressed => (&mut result.suppressed, 3),
            LabelState::Placed => (&mut result.placed, 4),
        };
        *count += 1;
        let key = (rank, r.layer, r.class, r.feature.feature_id, i);
        if order.len() < LIMIT || order.peek().is_some_and(|last| key < *last) {
            order.push(key);
            if order.len() > LIMIT {
                order.pop();
            }
        }
    }
    let mut budget = EVIDENCE_BUDGET;
    for (_, _, _, _, i) in order.into_sorted_vec() {
        let t = &trace[i];
        let r = &requests[i];
        let (state, reason) = t.classify(r);
        let mut row = LabelDecision {
            id: id(r),
            layer_id: r.feature.layer,
            feature_id: r.feature.feature_id,
            rule: r.class[0],
            symbol: r.class[1],
            state,
            reason,
            text: r.text.chars().take(128).collect(),
            overridden: r.label_override.is_some(),
            placed: t.drawn,
            candidates: t.attempted,
            other_label: t.duplicate.map(|i| id(&requests[i])),
            obstacle: None,
            obstacle_layer: None,
            obstacle_box: None,
        };
        if state == LabelState::Unplaced
            && let Some(first) = t.first_candidate
        {
            // Alternatives for one request are contiguous. Check against
            // fixed edits before anonymous obstacle boxes for useful IDs.
            'evidence: for c in &candidates[first..] {
                if owners[c.label_id as usize] != i {
                    break;
                }
                for b in &c.position.boxes {
                    for (j, position) in
                        fixed
                            .iter()
                            .map(|(j, p)| (*j, p))
                            .chain(placed.iter().map(|p| {
                                (
                                    owners[p.label_id as usize],
                                    &candidates[p.candidate_index].position,
                                )
                            }))
                    {
                        for other in &position.boxes {
                            if budget == 0 {
                                result.evidence_limited = true;
                                break 'evidence;
                            }
                            budget -= 1;
                            if overlaps(b, other) {
                                row.reason = LabelReason::LabelCollision;
                                row.other_label = Some(id(&requests[j]));
                                break 'evidence;
                            }
                        }
                    }
                    for (index, o) in obstacles.iter().enumerate() {
                        if budget == 0 {
                            result.evidence_limited = true;
                            break 'evidence;
                        }
                        budget -= 1;
                        if o.blocks(c.layer) && overlaps(b, &o.bbox) {
                            row.reason = LabelReason::Obstacle;
                            row.obstacle = Some(index);
                            row.obstacle_box = Some(o.bbox);
                            row.obstacle_layer = o
                                .layer
                                .and_then(|n| pass.layers.get(n as usize))
                                .map(|l| l.id);
                            break 'evidence;
                        }
                    }
                }
            }
        }
        rows.push(row);
    }
    result.truncated = rows.len() < result.total;
    result.decisions = rows;
    result
}

/// Inspect *all* requests before the diagnostic sample is taken. Cap retained
/// state independently of the frame density, even for a very common name.
fn required_names<'a>(
    pass: &LabelPass,
    trace: &[DecisionTrace],
    positions: impl Iterator<Item = (usize, &'a Position)>,
) -> Vec<carto_core::display_list::RequiredName> {
    use carto_core::display_list::{RequiredLabel, RequiredName};
    let queries: Vec<_> = pass
        .required_names
        .iter()
        .take(12)
        .map(|q| q.trim().to_lowercase())
        .collect();
    let mut choices = vec![(0usize, Vec::new()); queries.len()];
    let by_id = queries.iter().any(|q| q.starts_with("id:"));
    for (i, r) in pass.requests.iter().enumerate() {
        let key = by_id.then(|| id(r));
        let text = r.text.trim();
        let folded = (text.chars().take(129).count() <= 128).then(|| text.to_lowercase());
        for (q, (count, examples)) in queries.iter().zip(&mut choices) {
            let found = match q.strip_prefix("id:") {
                Some(stable) => key.as_deref() == Some(stable),
                None => folded.as_ref() == Some(q),
            };
            if found {
                *count += 1;
                examples.push((r.layer, r.class, r.feature.feature_id, i));
                examples.sort_unstable();
                examples.truncate(3);
            }
        }
    }

    let mut bounds: HashMap<usize, Option<[f32; 4]>> = choices
        .iter()
        .flat_map(|(_, rows)| rows.iter().map(|row| (row.3, None)))
        .collect();
    for (i, position) in positions {
        if let Some(entry) = bounds.get_mut(&i) {
            for &[x, y, u, v] in &position.boxes {
                *entry = Some(match *entry {
                    Some([a, b, c, d]) => [a.min(x), b.min(y), c.max(u), d.max(v)],
                    None => [x, y, u, v],
                });
            }
        }
    }
    choices
        .into_iter()
        .map(|(count, rows)| RequiredName {
            count,
            examples: rows
                .into_iter()
                .map(|(_, _, _, i)| {
                    let r = &pass.requests[i];
                    let (state, reason) = trace[i].classify(r);
                    RequiredLabel {
                        id: id(r),
                        layer_id: r.feature.layer,
                        feature_id: r.feature.feature_id,
                        state,
                        reason,
                        pinned: r.anchor_px.is_some(),
                        overridden: r.label_override.is_some(),
                        opacity: pass.layers[r.layer].opacity,
                        bounds: bounds[&i],
                    }
                })
                .collect(),
        })
        .collect()
}
