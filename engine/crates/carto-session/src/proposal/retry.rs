//! One bounded current-base replacement worker. Original specs are immutable.
use super::*;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone)]
pub(super) struct RetryReceipt {
    spec: ProposalRetrySpec,
    record: ProposalRecord,
    document: AgentDocumentControl,
}
struct RetrySlot(Arc<AtomicBool>);
impl Drop for RetrySlot {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}
struct RetryWork {
    old: Arc<Mutex<ProposalSession>>,
    begin: ProposalBeginInvocation,
    spec: ProposalRetrySpec,
    _slot: RetrySlot,
    _memory: carto_terrain::TerrainMemoryReservation,
    #[cfg(test)]
    gate: Option<Arc<crate::jobs::TerrainJobPublicationGate>>,
}
enum RetryInput {
    Existing(Box<RetryReceipt>, Option<AgentRunControl>),
    New(Box<RetryWork>),
}
/// Opaque exact-origin work; callers run it outside Engine.session.
pub struct ProposalRetryInvocation(RetryInput);
enum RetryResult {
    Existing(Box<RetryReceipt>, Option<AgentRunControl>),
    New {
        work: Box<RetryWorkFinish>,
        fork: Box<ProposalSession>,
    },
}
struct RetryWorkFinish {
    old: Arc<Mutex<ProposalSession>>,
    spec: ProposalRetrySpec,
    agent: Option<AgentRunControl>,
    _cancel: Option<crate::agent_control::AgentReadCancellationLease>,
    _slot: RetrySlot,
    _memory: carto_terrain::TerrainMemoryReservation,
}
pub struct CompletedProposalRetry(RetryResult);
impl Session {
    pub fn capture_proposal_retry(
        &self,
        spec: ProposalRetrySpec,
    ) -> Result<ProposalRetryInvocation, ProposalError> {
        if let Some(receipt) =
            self.proposals.retries.iter().find(|receipt| {
                receipt.spec.replacement_operation_id == spec.replacement_operation_id
            })
        {
            if receipt.spec != spec {
                return Err(invalid(
                    "/replacement_operation_id",
                    "Retry key was already used with different arguments",
                ));
            }
            if receipt.document.is_closed()
                || !receipt
                    .document
                    .same_document(&self.agent_document_control())
            {
                return Err(denied("host.document_closed_or_replaced"));
            }
            return Ok(ProposalRetryInvocation(RetryInput::Existing(
                Box::new(receipt.clone()),
                self.active_agent_run(),
            )));
        }
        self.check_revision(Some(spec.base_revision))?;
        if spec.operation_id == spec.replacement_operation_id {
            return Err(invalid(
                "/replacement_operation_id",
                "Replacement requires a fresh operation ID",
            ));
        }
        let status = self.check_proposal(&spec.operation_id)?;
        if !matches!(
            status.validity,
            ProposalValidity::Current | ProposalValidity::RefreshRequired
        ) {
            return Err(invalid(
                "/operation_id",
                "Affected objects or dependencies changed; explicitly Re-prepare from current reads",
            ));
        }
        let old = self
            .proposals
            .active
            .as_ref()
            .ok_or_else(|| denied("proposal.discarded"))?
            .clone();
        let p = old
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut replacement = p.spec.clone().expect("staged proposal");
        replacement.operation_id = spec.replacement_operation_id.clone();
        replacement.base_revision = spec.base_revision;
        if self
            .validate_proposal_candidate(&replacement, Some(&old))?
            .is_some()
        {
            return Err(invalid(
                "/replacement_operation_id",
                "Replacement ID already belongs to a proposal receipt",
            ));
        }
        if let Some(agent) = self.active_agent_run() {
            for step in replacement.all_steps() {
                self.check_agent_scope_for_control(&agent, &step.operation)
                    .map_err(ProposalError::Outcome)?;
            }
        }
        if spec.preview.width == 0
            || spec.preview.height == 0
            || spec.preview.width > 1024
            || spec.preview.height > 1024
        {
            return Err(invalid("/preview", "Preview dimensions must be 1 to 1024"));
        }
        // Reserve replacement overhead against the old retained proposal's real
        // budget before creating another captured project or starting native work.
        let model = self.project_json()?.len() as u64;
        let pixels = spec.preview.width as u64 * spec.preview.height as u64 * 8;
        let memory = p.control.terrain().reserve_bytes(
            model
                .saturating_mul(16)
                .saturating_add(pixels)
                .saturating_add(1 << 20),
        )?;
        self.proposals
            .retry_busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| denied("proposal.retry_in_progress"))?;
        let slot = RetrySlot(self.proposals.retry_busy.clone());
        let (fork, database) = self.capture_proposal_fork(spec.base_revision)?;
        let agent = self.active_agent_run();
        let cancel = agent
            .as_ref()
            .map(|agent| agent.track_read_cancellation(fork.control.terrain().cancellation_token()))
            .transpose()?;
        drop(p);
        let begin = ProposalBeginInvocation {
            fork,
            database,
            spec: replacement,
            agent,
            _cancel: cancel,
        };
        Ok(ProposalRetryInvocation(RetryInput::New(Box::new(
            RetryWork {
                old,
                begin,
                spec,
                _slot: slot,
                _memory: memory,
                #[cfg(test)]
                gate: self.terrain_job_before_publication.clone(),
            },
        ))))
    }
    pub fn retry_proposal(
        &mut self,
        spec: ProposalRetrySpec,
    ) -> Result<ProposalRecord, ProposalError> {
        let completed = self.capture_proposal_retry(spec)?.run()?;
        self.finish_proposal_retry(completed)
    }
    pub fn finish_proposal_retry(
        &mut self,
        completed: CompletedProposalRetry,
    ) -> Result<ProposalRecord, ProposalError> {
        match completed.0 {
            RetryResult::Existing(receipt, agent) => {
                if receipt.document.is_closed()
                    || !receipt
                        .document
                        .same_document(&self.agent_document_control())
                {
                    return Err(denied("host.document_closed_or_replaced"));
                }
                if let Some(agent) = agent {
                    self.check_agent_control(&agent, "agent.proposal.retry")
                        .map_err(ProposalError::Outcome)?;
                }
                self.proposal(&receipt.record.operation_id)
                    .ok_or_else(|| denied("proposal.receipt_unavailable"))
            }
            RetryResult::New { work, fork } => {
                fork.check(self)?;
                if let Some(agent) = &work.agent {
                    self.check_agent_control(agent, "agent.proposal.retry")
                        .map_err(ProposalError::Outcome)?;
                    for step in fork.spec.as_ref().expect("staged spec").all_steps() {
                        self.check_agent_scope_for_control(agent, &step.operation)
                            .map_err(ProposalError::Outcome)?;
                    }
                }
                if self
                    .proposals
                    .active
                    .as_ref()
                    .is_none_or(|active| !Arc::ptr_eq(active, &work.old))
                {
                    return Err(denied("proposal.discarded"));
                }
                let status = self.check_proposal(&work.spec.operation_id)?;
                if !matches!(
                    status.validity,
                    ProposalValidity::Current | ProposalValidity::RefreshRequired
                ) {
                    return Err(invalid(
                        "/operation_id",
                        "Proposal dependencies changed during replacement; Re-prepare",
                    ));
                }
                if self
                    .validate_proposal_candidate(
                        fork.spec.as_ref().expect("staged spec"),
                        Some(&work.old),
                    )?
                    .is_some()
                {
                    return Err(invalid(
                        "/replacement_operation_id",
                        "Replacement ID already belongs to a proposal receipt",
                    ));
                }
                let record = fork.record.clone().expect("rendered replacement");
                let document = self.agent_document_control();
                let old = work
                    .old
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let old_spec = old.spec.clone().expect("old spec");
                let mut old_record = old.record.clone().expect("old record");
                old_record.state = ProposalState::Discarded;
                drop(old);
                // Allocate all containers and retire overflow before admission.
                // The closure performs a fixed number of owner moves only.
                let mut applied = self.proposals.applied.clone();
                let mut terminal = self.proposals.terminal.clone();
                terminal.push((old_spec, old_record, None, document.clone()));
                let mut retired = self.proposals.retired.clone();
                if terminal.len() > 64 {
                    let evicted = terminal.remove(0).0.operation_id;
                    applied.remove(&evicted);
                    retired.insert(evicted);
                }
                let mut retries = self.proposals.retries.clone();
                retries.push(RetryReceipt {
                    spec: work.spec.clone(),
                    record: record.clone(),
                    document: document.clone(),
                });
                if retries.len() > 64 {
                    retired.insert(retries.remove(0).spec.replacement_operation_id);
                }
                let next = Arc::new(Mutex::new(*fork));
                // The ledger is exclusively owned by this Session. Move it out
                // so the existing final epoch/Stop gate can publish every slot
                // and receipt together using bounded owner swaps only.
                let mut ledger = std::mem::take(&mut self.proposals);
                let publication = self.publish_captured_runtime_state(
                    &document,
                    work.agent
                        .as_ref()
                        .map(|agent| (agent, record.base_revision)),
                    || {
                        let old_active = ledger.active.replace(next);
                        let old_applied = std::mem::replace(&mut ledger.applied, applied);
                        let old_terminal = std::mem::replace(&mut ledger.terminal, terminal);
                        let old_retries = std::mem::replace(&mut ledger.retries, retries);
                        let old_retired = std::mem::replace(&mut ledger.retired, retired);
                        Ok((
                            old_active,
                            old_applied,
                            old_terminal,
                            old_retries,
                            old_retired,
                        ))
                    },
                );
                self.proposals = ledger;
                let displaced = publication?;
                drop((displaced, work));
                Ok(record)
            }
        }
    }
}
impl ProposalRetryInvocation {
    pub fn run(self) -> Result<CompletedProposalRetry, ProposalError> {
        match self.0 {
            RetryInput::Existing(receipt, agent) => Ok(CompletedProposalRetry(
                RetryResult::Existing(receipt, agent),
            )),
            RetryInput::New(work) => {
                let RetryWork {
                    old,
                    begin,
                    spec,
                    _slot,
                    _memory,
                    #[cfg(test)]
                    gate,
                } = *work;
                let completed = begin.run()?;
                let mut fork = completed.fork;
                let extent = spec
                    .preview
                    .extent
                    .unwrap_or(fork.before.project.view.extent);
                let options = ProposalPreviewOptions {
                    extent: Some(extent),
                    ..spec.preview.clone()
                };
                let (before, after, alternative) = if fork.page.is_some() {
                    layout::PageComparison::capture(&fork, fork.control.terrain())?
                        .render(&options)?
                } else {
                    let map = MapExportOptions {
                        size: crate::ExportSize::Pixels {
                            width: options.width,
                            height: options.height,
                            dpi: 72.,
                        },
                        extent: Some(extent),
                        ..crate::RasterExportOptions::default().into()
                    };
                    let before = fork
                        .before
                        .finish_map_preview(
                            fork.before
                                .capture_map_preview(map, &fork.control)?
                                .with_url_resolver(crate::terrain::local_only_url_resolver())
                                .prepare()?,
                        )?
                        .render_preview()?;
                    let after = fork
                        .after
                        .finish_map_preview(
                            fork.after
                                .capture_map_preview(map, &fork.control)?
                                .with_url_resolver(crate::terrain::local_only_url_resolver())
                                .prepare()?,
                        )?
                        .render_preview()?;
                    (before, after, None)
                };
                let pixels = after
                    .png()
                    .ok_or_else(|| invalid("/preview", "After rendering returned no PNG"))?;
                if before.png().is_none() {
                    return Err(invalid("/preview", "Before rendering returned no PNG"));
                }
                let second = alternative.as_ref().and_then(|image| image.png());
                fork.preview_memory = Some(
                    fork.control
                        .terrain()
                        .reserve_bytes((pixels.len() + second.map_or(0, <[u8]>::len)) as u64)?,
                );
                fork.alternative_pixels = second.map(<[u8]>::to_vec);
                fork.previewed = Some((options, pixels.to_vec()));
                drop((before, after));
                #[cfg(test)]
                if let Some(gate) = gate {
                    gate.hold();
                }
                Ok(CompletedProposalRetry(RetryResult::New {
                    fork: Box::new(fork),
                    work: Box::new(RetryWorkFinish {
                        old,
                        spec,
                        agent: completed.agent,
                        _cancel: completed._cancel,
                        _slot,
                        _memory,
                    }),
                }))
            }
        }
    }
}
