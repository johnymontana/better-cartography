//! Object-scoped validity and native-only atomic row compensation (#330).
//! Values alone never establish ownership: committed write provenance catches ABA.
use super::*;
use crate::{ChangeSetRecord, ChangeSetState, Conflict, ConflictKind};
use carto_core::command::WriteTarget;
use carto_core::{Crs, LayerId, LayerKind};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProposalValidity {
    Current,
    RefreshRequired,
    OutOfDate,
    Retired,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProposalRowRevertState {
    NotApplied,
    Available,
    Reverted,
    Conflict,
    Unavailable,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ProposalChangeRow {
    pub row_id: u32,
    pub operation: String,
    pub layer_id: Option<String>,
    pub path: String,
    pub before: Value,
    pub after: Option<Value>,
    pub revert_state: ProposalRowRevertState,
    pub conflicts: Vec<Conflict>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ProposalStatus {
    pub record: ProposalRecord,
    pub current_revision: u64,
    pub validity: ProposalValidity,
    pub reason: Option<String>,
    pub rows: Vec<ProposalChangeRow>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProposalRetrySpec {
    pub operation_id: String,
    pub replacement_operation_id: String,
    pub base_revision: u64,
    pub preview: ProposalPreviewOptions,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProposalRowRevertSpec {
    pub operation_id: String,
    pub proposal_operation_id: String,
    pub row_id: u32,
    pub expected_revision: u64,
}

#[derive(Clone)]
pub(super) struct ProposalDependencies {
    data: Option<DataVersion>,
    crs: Crs,
    constraints: Value,
    sources: BTreeMap<LayerId, Value>,
    pending: Vec<WriteTarget>,
    reads: Vec<WriteTarget>,
}
fn source(s: &Session, id: LayerId) -> Option<Value> {
    Some(match &s.project.layer(id)?.kind {
        LayerKind::Vector { source, .. } => json!(source),
        LayerKind::Raster { source, .. } => json!(source),
        LayerKind::Terrain { document } => {
            json!({"version":document.version,"sources":document.sources,
            "processing":document.processing,"preprocessing":document.preprocessing,"managed_files":document.managed_files})
        }
        LayerKind::Group { .. } => Value::Null,
    })
}
fn constraints(s: &Session) -> Value {
    json!(
        s.constraints()
            .iter()
            .map(|record| (record, record.is_live(s.revision())))
            .collect::<Vec<_>>()
    )
}
impl ProposalDependencies {
    pub(super) fn capture(s: &Session, steps: &[StepRecord], data: Option<DataVersion>) -> Self {
        let mut targets = Vec::new();
        let mut reads = Vec::new();
        let mut sources = BTreeMap::new();
        fn dependencies(s: &Session, value: &Value, out: &mut Vec<LayerId>) {
            match value {
                Value::String(id) => {
                    if let Ok(id) = s.existing_layer(id) {
                        out.push(id);
                    }
                }
                Value::Array(values) => {
                    for value in values {
                        dependencies(s, value, out);
                    }
                }
                Value::Object(values) => {
                    for value in values.values() {
                        dependencies(s, value, out);
                    }
                }
                _ => {}
            }
        }
        for step in steps {
            if crate::changeset::layout::supports(&step.operation) {
                targets.push(WriteTarget {
                    layer_id: None,
                    // A placement also depends on trim, margins and the other
                    // artwork that defined its clear space. Never auto-retry a
                    // translation at old coordinates after a layout change.
                    path: if step.path.ends_with("/transform") {
                        "/pages".into()
                    } else {
                        step.path.clone()
                    },
                });
                continue;
            }
            let target = step
                .layer_id
                .as_deref()
                .and_then(|id| s.existing_layer(id).ok());
            if let Some(id) = target {
                targets.push(WriteTarget {
                    layer_id: Some(id),
                    path: "/".into(),
                });
                for ancestor in s.project.lineage(id) {
                    reads.push(WriteTarget {
                        layer_id: Some(ancestor.id),
                        path: if ancestor.id == id { "/locked" } else { "/" }.into(),
                    });
                }
            }
            let mut ids = Vec::new();
            dependencies(s, &step.arguments, &mut ids);
            dependencies(s, &step.before, &mut ids);
            if let Some(after) = &step.after {
                dependencies(s, after, &mut ids);
            }
            for id in ids {
                if let Some(value) = source(s, id) {
                    sources.insert(id, value);
                }
                if Some(id) != target {
                    reads.push(WriteTarget {
                        layer_id: Some(id),
                        path: "/".into(),
                    });
                }
            }
        }
        Self {
            data,
            crs: s.project.crs.clone(),
            constraints: constraints(s),
            sources,
            pending: targets,
            reads,
        }
    }
    pub(super) fn source_layers(&self) -> impl Iterator<Item = LayerId> + '_ {
        self.sources.keys().copied()
    }
    pub(super) fn globals_match(&self, live: &Session) -> bool {
        self.data == live.proposal_data()
            && self.crs == live.project.crs
            && self.constraints == constraints(live)
            && self
                .sources
                .iter()
                .all(|(id, expected)| source(live, *id).as_ref() == Some(expected))
    }
    fn overlaps(&self, writes: &[WriteTarget], target: Option<&WriteTarget>) -> bool {
        writes.iter().any(|write| {
            self.reads
                .iter()
                .chain(target)
                .any(|read| write.overlaps(read))
                || target.is_none() && self.pending.iter().any(|read| write.overlaps(read))
                || write.layer_id.is_none() && write.path == "/"
        })
    }
}
#[derive(Clone)]
pub(super) struct AppliedProposalProof {
    pub(super) document: AgentDocumentControl,
    pub(super) revision: u64,
    pub(super) step_id: uuid::Uuid,
    pub(super) dependencies: ProposalDependencies,
}
#[derive(Clone)]
pub(super) struct CompensationReceipt {
    pub(super) spec: ProposalRowRevertSpec,
    record: ChangeSetRecord,
    document: AgentDocumentControl,
    step_id: Option<uuid::Uuid>,
}
fn row_target(step: &StepRecord) -> Option<WriteTarget> {
    Some(WriteTarget {
        layer_id: if crate::changeset::layout::supports(&step.operation) {
            None
        } else {
            Some(step.layer_id.as_ref()?.parse().ok()?)
        },
        path: step.path.clone(),
    })
}
fn conflict(
    s: &Session,
    index: usize,
    step: &StepRecord,
    kind: ConflictKind,
    actual: Option<Value>,
) -> Conflict {
    Conflict {
        step: Some(index),
        kind,
        path: Some(step.path.clone()),
        expected: step.after.clone(),
        actual,
        revision: s.revision(),
    }
}
impl Session {
    pub fn check_proposal(&self, operation_id: &str) -> Result<ProposalStatus, ProposalError> {
        let record = self
            .proposal(operation_id)
            .ok_or_else(|| invalid("/operation_id", "Unknown proposal"))?;
        let mut validity = ProposalValidity::Retired;
        let mut reason = None;
        if record.state == ProposalState::Previewing {
            let active = self
                .proposals
                .active
                .as_ref()
                .ok_or_else(|| denied("proposal.discarded"))?;
            let p = active
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let valid_owner =
                !p.document.is_closed() && p.document.same_document(&self.agent_document_control());
            if valid_owner {
                let dependencies = p
                    .dependencies
                    .as_ref()
                    .ok_or_else(|| invalid("/operation_id", "Dependency proof unavailable"))?;
                match self.history.writes_since(record.base_revision) {
                    Some(writes)
                        if dependencies.globals_match(self)
                            && !dependencies.overlaps(&writes, None) =>
                    {
                        validity = if self.revision() == record.base_revision {
                            ProposalValidity::Current
                        } else {
                            ProposalValidity::RefreshRequired
                        };
                        if validity == ProposalValidity::RefreshRequired {
                            reason = Some("Unrelated edits are retained; a fresh current-base comparison is required before Apply.".into());
                        }
                    }
                    _ => {
                        validity = ProposalValidity::OutOfDate;
                        reason = Some("The map changed: affected objects, dependencies or retained write history changed. Re-prepare from current reads; newer manual edits win.".into());
                    }
                }
            } else {
                reason = Some("Proposal document was closed or replaced.".into());
            }
        }
        let mut rows: Vec<_> = record
            .steps
            .iter()
            .enumerate()
            .map(|(index, step)| {
                let (revert_state, conflicts) =
                    if record.state != ProposalState::Applied || step.noop {
                        (ProposalRowRevertState::NotApplied, Vec::new())
                    } else {
                        self.proposal_row_metadata_state(&record, index, step)
                    };
                ProposalChangeRow {
                    row_id: index as u32,
                    operation: step.operation.clone(),
                    layer_id: step.layer_id.clone(),
                    path: step.path.clone(),
                    before: step.before.clone(),
                    after: step.after.clone(),
                    revert_state,
                    conflicts,
                }
            })
            .collect();
        // Fast object/value equality alone cannot establish Available. Reopen
        // exact pinned inputs once for all rows, without mutating render state.
        if record.state == ProposalState::Applied
            && rows.iter().any(|row| {
                matches!(
                    row.revert_state,
                    ProposalRowRevertState::Available | ProposalRowRevertState::Reverted
                )
            })
        {
            let proof = self
                .proposals
                .applied
                .get(&record.operation_id)
                .expect("eligible row has applied proof");
            match self.prepare_proposal_sources(&proof.dependencies) {
                Ok(prepared) => drop(prepared),
                Err(error) if super::source_proof::source_integrity_failure(&error) => {
                    for row in &mut rows {
                        if matches!(
                            row.revert_state,
                            ProposalRowRevertState::Available | ProposalRowRevertState::Reverted
                        ) {
                            row.revert_state = ProposalRowRevertState::Conflict;
                            row.conflicts = vec![conflict(
                                self,
                                row.row_id as usize,
                                &record.steps[row.row_id as usize],
                                ConflictKind::ReadChanged,
                                None,
                            )];
                        }
                    }
                    reason = Some(super::source_proof::SOURCE_CONFLICT.into());
                }
                Err(error) => return Err(error), // Preserve typed I/O/cancellation/resource failures.
            }
        }
        Ok(ProposalStatus {
            record,
            current_revision: self.revision(),
            validity,
            reason,
            rows,
        })
    }
    fn proposal_row_metadata_state(
        &self,
        proposal: &ProposalRecord,
        index: usize,
        step: &StepRecord,
    ) -> (ProposalRowRevertState, Vec<Conflict>) {
        let Some(proof) = self.proposals.applied.get(&proposal.operation_id) else {
            return (
                ProposalRowRevertState::Unavailable,
                vec![conflict(self, index, step, ConflictKind::ReadChanged, None)],
            );
        };
        if proof.document.is_closed()
            || !proof.document.same_document(&self.agent_document_control())
        {
            return (
                ProposalRowRevertState::Unavailable,
                vec![conflict(
                    self,
                    index,
                    step,
                    ConflictKind::DocumentReplaced,
                    None,
                )],
            );
        }
        if !self.history.has_applied_step(proof.step_id) {
            return (
                ProposalRowRevertState::Conflict,
                vec![conflict(
                    self,
                    index,
                    step,
                    ConflictKind::ReadChanged,
                    self.proposal_row_value(step).ok(),
                )],
            );
        }
        let Ok(value) = self.proposal_row_value(step) else {
            return (
                ProposalRowRevertState::Conflict,
                vec![conflict(
                    self,
                    index,
                    step,
                    ConflictKind::TargetRemoved,
                    None,
                )],
            );
        };
        let Some(target) = row_target(step) else {
            return (
                ProposalRowRevertState::Unavailable,
                vec![conflict(self, index, step, ConflictKind::ReadChanged, None)],
            );
        };
        if value == step.before {
            let reverted = self.proposals.compensations.iter().any(|receipt| {
                receipt.spec.proposal_operation_id == proposal.operation_id
                    && receipt.spec.row_id == index as u32
                    && receipt.document.same_document(&proof.document)
                    && receipt
                        .record
                        .committed_revision
                        .zip(receipt.step_id)
                        .is_some_and(|(revision, step_id)| {
                            self.history.has_applied_step(step_id)
                                && self
                                    .history
                                    .writes_since_except_step(revision, step_id)
                                    .is_some_and(|writes| {
                                        !proof.dependencies.overlaps(&writes, Some(&target))
                                    })
                        })
            }) && proof.dependencies.globals_match(self);
            if reverted {
                return (ProposalRowRevertState::Reverted, Vec::new());
            }
        }
        let Some(writes) = self.history.writes_since(proof.revision) else {
            return (
                ProposalRowRevertState::Unavailable,
                vec![conflict(
                    self,
                    index,
                    step,
                    ConflictKind::ReadChanged,
                    Some(value),
                )],
            );
        };
        if step.after.as_ref() != Some(&value)
            || !proof.dependencies.globals_match(self)
            || proof.dependencies.overlaps(&writes, Some(&target))
        {
            return (
                ProposalRowRevertState::Conflict,
                vec![conflict(
                    self,
                    index,
                    step,
                    ConflictKind::ValueChanged,
                    Some(value),
                )],
            );
        }
        (ProposalRowRevertState::Available, Vec::new())
    }
    pub fn revert_proposal_row(
        &mut self,
        spec: ProposalRowRevertSpec,
    ) -> Result<ChangeSetOutcome, ProposalError> {
        if spec.operation_id.trim().is_empty()
            || spec.operation_id.chars().count() > crate::changeset::MAX_OPERATION_ID_CHARS
        {
            return Err(invalid(
                "/operation_id",
                "Compensation requires a fresh bounded operation ID",
            ));
        }
        if let Some(receipt) = self
            .proposals
            .compensations
            .iter()
            .find(|r| r.spec.operation_id == spec.operation_id)
        {
            if receipt.spec != spec {
                return Err(invalid(
                    "/operation_id",
                    "Compensation ID was already used with different arguments",
                ));
            }
            if receipt.document.is_closed()
                || !receipt
                    .document
                    .same_document(&self.agent_document_control())
            {
                return Err(denied("host.document_closed_or_replaced"));
            }
            return Ok(ChangeSetOutcome::AlreadyCommitted(receipt.record.clone()));
        }
        if self.proposal(&spec.operation_id).is_some()
            || self.proposals.retired.contains(&spec.operation_id)
            || self.change_set(&spec.operation_id).is_some()
        {
            return Err(invalid("/operation_id", "Operation ID was already used"));
        }
        self.check_revision(Some(spec.expected_revision))?;
        let proposal = self
            .proposal(&spec.proposal_operation_id)
            .ok_or_else(|| invalid("/proposal_operation_id", "Unknown applied proposal"))?;
        if proposal.state != ProposalState::Applied {
            return Err(invalid(
                "/proposal_operation_id",
                "Proposal has not been applied",
            ));
        }
        let index = spec.row_id as usize;
        let step = proposal
            .steps
            .get(index)
            .ok_or_else(|| invalid("/row_id", "Unknown engine change row"))?
            .clone();
        let original = self
            .proposals
            .terminal
            .iter()
            .find(|(_, r, _, _)| r.operation_id == proposal.operation_id)
            .and_then(|(_, _, result, _)| result.clone())
            .ok_or_else(|| denied("proposal.receipt_unavailable"))?;
        let mut record = ChangeSetRecord {
            operation_id: spec.operation_id.clone(),
            label: "Assistant: Revert proposal change".into(),
            prepared_revision: self.revision(),
            committed_revision: None,
            reverted_revision: None,
            observed_revision: self.revision(),
            reads: Vec::new(),
            steps: vec![step.clone()],
            conflicts: Vec::new(),
            diagnostic: None,
            state: ChangeSetState::Prepared,
            ..original
        };
        let (state, conflicts) = self.proposal_row_metadata_state(&proposal, index, &step);
        if state != ProposalRowRevertState::Available {
            record.state = ChangeSetState::Conflict;
            record.conflicts = conflicts;
            record.diagnostic = Some(
                "Keep current: a newer write or unavailable provenance prevents safe compensation."
                    .into(),
            );
            return Ok(ChangeSetOutcome::Conflict(record));
        }
        let proof = self
            .proposals
            .applied
            .get(&proposal.operation_id)
            .expect("available row has applied proof");
        let sources = match self.prepare_proposal_sources(&proof.dependencies) {
            Ok(sources) => sources,
            Err(error) if super::source_proof::source_integrity_failure(&error) => {
                record.state = ChangeSetState::Conflict;
                record.conflicts = vec![conflict(
                    self,
                    index,
                    &step,
                    ConflictKind::ReadChanged,
                    None,
                )];
                record.diagnostic = Some(super::source_proof::SOURCE_CONFLICT.into());
                return Ok(ChangeSetOutcome::Conflict(record));
            }
            Err(error) => return Err(error),
        };
        let commands = self.prepare_proposal_row_inverse(&step)?;
        #[cfg(test)]
        if let Some(gate) = self.terrain_job_before_publication.take() {
            gate.hold(); // Actual sources/commands exist; no History/permit yet.
        }
        // A prepared native provider owns the verified acquired identities.
        // Recheck after command preparation, still before opening History or
        // acquiring its native/Stop publication permits.
        if let Some(sources) = &sources
            && let Err(error) = sources.check(self)
        {
            if !super::source_proof::source_integrity_failure(&error) {
                return Err(error);
            }
            record.state = ChangeSetState::Conflict;
            record.conflicts = vec![conflict(
                self,
                index,
                &step,
                ConflictKind::ReadChanged,
                None,
            )];
            record.diagnostic = Some(super::source_proof::SOURCE_CONFLICT.into());
            return Ok(ChangeSetOutcome::Conflict(record));
        }
        let before = self.revision();
        // Reserve receipt capacity before any short native/Stop admission.
        self.proposals.compensations.reserve(1);
        let result = self.run_proposal_compensation(spec.operation_id.clone(), commands);
        // run_proposal_compensation has released every History publication gate.
        // Native handles, staged roots and grants retire only after that return.
        drop(sources);
        record.observed_revision = self.revision();
        record.steps[0].before = step.after.clone().unwrap_or(Value::Null);
        record.steps[0].after = self.proposal_row_value(&step).ok();
        match result {
            Ok(()) if self.revision() != before => {
                record.state = ChangeSetState::Committed;
                record.committed_revision = Some(self.revision());
                let receipt = CompensationReceipt {
                    spec,
                    record: record.clone(),
                    document: self.agent_document_control(),
                    step_id: self.history.undo_step_id(),
                };
                self.proposals.compensations.push(receipt);
                if self.proposals.compensations.len() > 64 {
                    let old = self.proposals.compensations.remove(0);
                    self.proposals.retired.insert(old.spec.operation_id);
                }
                Ok(ChangeSetOutcome::Committed(record))
            }
            Ok(()) => {
                record.state = ChangeSetState::Unchanged;
                Ok(ChangeSetOutcome::Unchanged(record))
            }
            Err(carto_core::command::CommandError::Cancelled) => {
                record.state = ChangeSetState::Cancelled;
                Ok(ChangeSetOutcome::Cancelled(record))
            }
            Err(error) => {
                record.diagnostic = Some(error.to_string());
                if self.revision() != before {
                    record.state = ChangeSetState::IntegrityError;
                    Ok(ChangeSetOutcome::IntegrityError(record))
                } else {
                    record.state = ChangeSetState::Failed;
                    Ok(ChangeSetOutcome::Failed(record))
                }
            }
        }
    }
}
