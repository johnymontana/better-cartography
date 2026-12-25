use super::*;
use crate::{ChangeStep, CompletedProposalBegin, ProposalSpec};

/// Bound on the canonical state serialized for oscillation detection.
const MAX_STATE_BYTES: usize = 2 << 20;

pub(super) struct Finished {
    pub(super) request: LabelOverlapRequest,
    pub(super) preview: Arc<CachedPreview>,
    pub(super) target: Target,
    pub(super) eligible: BTreeSet<LabelRef>,
    pub(super) report: LabelOverlapReport,
    pub(super) proposal: Option<CompletedProposalBegin>,
}
/// The override values and measured placements a search pass has seen.
pub(super) struct SearchStates(BTreeSet<String>);
impl SearchStates {
    pub(super) fn new() -> Self {
        Self(BTreeSet::new())
    }
    /// The state's hash, and whether it is new.
    pub(super) fn observe(
        &mut self,
        rendered: &Rendered,
        overrides: &BTreeMap<LabelRef, LabelOverride>,
    ) -> Result<(String, bool), ProposalError> {
        // JSON maps cannot have a struct key; sorted entries are canonical.
        let entries: Vec<_> = overrides.iter().collect();
        let bytes = serde_json::to_vec(&(&entries, &rendered.labels))
            .map_err(|e| SessionError::Other(e.to_string()))?;
        if bytes.len() > MAX_STATE_BYTES {
            return Err(bound("label search state exceeds 2 MiB"));
        }
        let id = hash(&bytes);
        let new = self.0.insert(id.clone());
        Ok((id, new))
    }
}
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Transition {
    Improved,
    NoImprovement,
    Oscillation,
}
pub(super) struct SearchState {
    pub(super) best: Rendered,
    pub(super) values: BTreeMap<LabelRef, LabelOverride>,
    states: SearchStates,
}
impl SearchState {
    pub(super) fn new(
        best: Rendered,
        values: BTreeMap<LabelRef, LabelOverride>,
    ) -> Result<Self, ProposalError> {
        let mut states = SearchStates::new();
        states.observe(&best, &values)?;
        Ok(Self {
            best,
            values,
            states,
        })
    }
    pub(super) fn consider(
        &mut self,
        candidate: Rendered,
        values: BTreeMap<LabelRef, LabelOverride>,
    ) -> Result<(String, Transition), ProposalError> {
        let (hash, fresh) = self.states.observe(&candidate, &values)?;
        if !fresh {
            return Ok((hash, Transition::Oscillation));
        }
        if candidate.collisions.len() >= self.best.collisions.len() {
            return Ok((hash, Transition::NoImprovement));
        }
        self.best = candidate;
        self.values = values;
        Ok((hash, Transition::Improved))
    }
}
pub(super) fn choose(rendered: &Rendered, eligible: &BTreeSet<LabelRef>) -> Option<LabelRef> {
    for pair in &rendered.collisions {
        if pair.a == pair.b {
            continue;
        }
        if let Some(target) = [&pair.a, &pair.b]
            .into_iter()
            .filter(|p| eligible.contains(*p))
            .min()
        {
            return Some(target.clone());
        }
    }
    None
}
fn displacement(
    s: &Session,
    target: &LabelRef,
    rendered: &Rendered,
) -> Result<LabelOverride, ProposalError> {
    let index = rendered
        .labels
        .iter()
        .position(|label| reference(label) == *target)
        .ok_or_else(|| invalid("/preview_id", "Target was not rendered"))?;
    let label = &rendered.labels[index];
    let lo = label
        .quad
        .iter()
        .map(|p| p[1])
        .fold(f32::INFINITY, f32::min);
    let hi = label
        .quad
        .iter()
        .map(|p| p[1])
        .fold(f32::NEG_INFINITY, f32::max);
    let d = (hi - lo + 4.).max(8.);
    let mut value = s
        .overrides_of(&target.layer_id)?
        .get(&target.feature_id)
        .cloned()
        .unwrap_or_default();
    for [dx, dy] in [
        [d, 0.],
        [-d, 0.],
        [0., d],
        [0., -d],
        [d, d],
        [-d, d],
        [d, -d],
        [-d, -d],
    ] {
        let shifted: Vec<_> = rendered.glyphs[index]
            .iter()
            .map(|quad| quad.map(|p| [p[0] + dx, p[1] + dy]))
            .collect();
        if shifted.iter().flatten().any(|p| {
            p.iter().any(|n| !n.is_finite())
                || p[0] < 0.
                || p[1] < 0.
                || p[0] > rendered.record.width as f32
                || p[1] > rendered.record.height as f32
        }) {
            continue;
        }
        if rendered.glyphs.iter().enumerate().any(|(other, glyphs)| {
            other != index
                && shifted
                    .iter()
                    .any(|a| glyphs.iter().any(|b| measurement::intersects(a, b)))
        }) {
            continue;
        }
        let [a, b, c, d, e, f] = rendered.record.pixel_to_map;
        let x = (label.anchor[0] + dx) as f64;
        let y = (label.anchor[1] + dy) as f64;
        let map = [a * x + c * y + e, b * x + d * y + f];
        let (_, _, crs) = s.layer_table(&target.layer_id)?;
        let Some(point) = carto_data::transform_points(&[map], &s.crs(), &crs.to_auth_string())[0]
        else {
            continue;
        };
        if point.iter().any(|v| !v.is_finite()) {
            continue;
        }
        value.position = Some(point);
        // The ordinary preparer decides finite/region/lock/preservation legality.
        if s.prepare_label_override(&target.layer_id, target.feature_id, value.clone())
            .is_ok()
        {
            return Ok(value);
        }
    }
    // No analytic displacement is legal. Hide only this eligible label, keeping
    // original position/text/rotation/other fields rather than the last trial.
    let mut original = s
        .overrides_of(&target.layer_id)?
        .get(&target.feature_id)
        .cloned()
        .unwrap_or_default();
    original.hidden = true;
    s.prepare_label_override(&target.layer_id, target.feature_id, original.clone())?;
    Ok(original)
}
pub(super) fn run(input: OverlapInput) -> Result<Finished, ProposalError> {
    let OverlapInput {
        request,
        preview,
        fork,
        database,
        target,
        mut eligible,
    } = input;
    let mut fork = fork.freeze(database)?;
    // Domain checks (regional constraints read the table) run on the frozen copy.
    eligible.retain(|label| fork.before.label_repair_eligible(label));
    let options = LabelPreviewOptions {
        width: preview.rendered.record.width,
        height: preview.rendered.record.height,
        extent: Some(preview.rendered.record.extent),
    };
    let best = measurement::render(
        &fork.before,
        &options,
        &target.control,
        &request.preview_id,
        target.revision,
    )?;
    if best.record.png_sha256 != preview.rendered.record.png_sha256 {
        return Err(invalid(
            "/preview_id",
            "Preview source changed; render a fresh preview",
        ));
    }
    let initial = best.collisions.len();
    let initially_placed: BTreeSet<LabelRef> = best.labels.iter().map(reference).collect();
    let preserved = best
        .labels
        .iter()
        .filter(|label| !eligible.contains(&reference(label)))
        .count() as u32;
    let mut search = SearchState::new(best, BTreeMap::new())?;
    let mut trace = Vec::new();
    let mut stop = if initial == 0 {
        LabelOverlapStop::NoCollisions
    } else {
        LabelOverlapStop::IterationBound
    };
    for iteration in 1..=request.max_iterations {
        target.control.terrain().check_cancelled()?;
        if search.best.collisions.is_empty() {
            break;
        }
        let Some(id) = choose(&search.best, &eligible) else {
            stop = LabelOverlapStop::NoEligibleLabel;
            break;
        };
        let value = displacement(&fork.after, &id, &search.best)?;
        let command =
            fork.after
                .prepare_label_override(&id.layer_id, id.feature_id, value.clone())?;
        if !fork.after.execute_command(command)? {
            stop = LabelOverlapStop::NoImprovement;
            break;
        }
        // Exactly one candidate render per attempted pass.
        let candidate = measurement::render(
            &fork.after,
            &options,
            &target.control,
            &request.preview_id,
            target.revision,
        )?;
        let mut attempted = search.values.clone();
        attempted.insert(id.clone(), value.clone());
        let collisions_before = search.best.collisions.len() as u32;
        let collisions_after = candidate.collisions.len() as u32;
        let (state_sha256, transition) = search.consider(candidate, attempted)?;
        trace.push(LabelOverlapIteration {
            iteration,
            target: id,
            collisions_before,
            collisions_after,
            hidden: value.hidden,
            state_sha256,
        });
        match transition {
            Transition::Oscillation => {
                stop = LabelOverlapStop::Oscillation;
                break;
            }
            Transition::NoImprovement => {
                stop = LabelOverlapStop::NoImprovement;
                break;
            }
            Transition::Improved => (),
        }
        if search.best.collisions.is_empty() {
            stop = LabelOverlapStop::Resolved;
            break;
        }
    }
    let SearchState { best, values, .. } = search;
    let improved = best.collisions.len() < initial;
    let mut report = LabelOverlapReport {
        state: if improved {
            LabelOverlapState::ProposalReady
        } else if initial == 0 {
            LabelOverlapState::NoChange
        } else {
            LabelOverlapState::Unresolved
        },
        preview: preview.rendered.record.clone(),
        proposal: None,
        iterations: trace,
        remaining_collisions: best.collisions.len() as u32,
        preserved_count: preserved,
        stop_reason: stop,
    };
    let proposal = if improved {
        let hidden = values.values().filter(|value| value.hidden).count();
        // Collisions are the objective; say so when a move cost other labels
        // their room rather than presenting the result as a pure improvement.
        let placed: BTreeSet<LabelRef> = best.labels.iter().map(reference).collect();
        let displaced = initially_placed
            .iter()
            .filter(|label| {
                !placed.contains(*label) && !values.get(*label).is_some_and(|v| v.hidden)
            })
            .count();
        let moved = values.len() - hidden;
        let steps = values
            .into_iter()
            .map(|(id, value)| ChangeStep {
                operation: "label.override.set".into(),
                arguments: serde_json::json!({
                    "layer_id": id.layer_id,
                    "feature_id": id.feature_id,
                    "override": value,
                }),
            })
            .collect();
        let remaining = best.collisions.len();
        let spec = ProposalSpec {
            alternative_steps: None,
            operation_id: request.operation_id.clone(),
            title: "Reduce overlapping labels".into(),
            rationale: format!(
                "Measured collision pairs: {initial} → {remaining}. Moved {moved}, hid {hidden}. {preserved} label(s) preserved{}{}.",
                if remaining == 0 {
                    ""
                } else {
                    "; remaining collisions require review"
                },
                if displaced == 0 {
                    String::new()
                } else {
                    format!("; {displaced} other label(s) lost their place")
                }
            ),
            base_revision: target.revision,
            steps,
        };
        let staged = fork.stage_label_result(spec, target.agent.clone())?;
        report.proposal = Some(staged.record().clone());
        Some(staged)
    } else {
        None
    };
    Ok(Finished {
        request,
        preview,
        target,
        eligible,
        report,
        proposal,
    })
}
