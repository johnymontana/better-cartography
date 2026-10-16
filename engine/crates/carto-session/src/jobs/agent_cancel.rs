//! Controlled tool cancellation publishes bounded metadata under originating
//! run admission. Journal, observer, hooks and displaced owners settle later.
use super::*;

pub(super) struct PreparedAgentCancellation<'a> {
    registry: &'a JobRegistry,
    table: MutexGuard<'a, Table>,
    id: JobId,
    next: Option<JobRecord>,
    event: Option<PreparedJobEvent>,
    hook: Option<CancelHook>,
    acknowledged: bool,
}
pub(super) struct PublishedAgentCancellation<'a> {
    registry: &'a JobRegistry,
    table: MutexGuard<'a, Table>,
    id: JobId,
    retired_record: Option<JobRecord>,
    retired_observation: Option<JobObservation>,
    retired_hook: Option<CancelHook>,
    hook: Option<CancelHook>,
    acknowledged: bool,
}
impl<'a> PreparedAgentCancellation<'a> {
    pub(super) fn publish(mut self) -> PublishedAgentCancellation<'a> {
        let mut retired_record = None;
        let mut retired_observation = None;
        let mut retired_hook = None;
        if let Some(next) = self.next.take() {
            let entry = self
                .table
                .jobs
                .get_mut(&self.id)
                .expect("prepared cancellation holds its exact table entry");
            if next.state.is_terminal() {
                retired_hook = entry.on_cancel.take();
            }
            retired_record = Some(std::mem::replace(&mut entry.record, next));
            if self.table.observations.len() >= OBSERVATION_RECORDS {
                retired_observation = self.table.observations.pop_front();
                if let Some(old) = &retired_observation {
                    self.table.observations_dropped_through = old.sequence;
                }
            }
            self.table
                .publish_job_event(self.event.take().expect("prepared event"));
        }
        PublishedAgentCancellation {
            registry: self.registry,
            table: self.table,
            id: self.id,
            retired_record,
            retired_observation,
            retired_hook,
            hook: self.hook,
            acknowledged: self.acknowledged,
        }
    }
}
impl PublishedAgentCancellation<'_> {
    pub(super) fn finish(mut self) -> bool {
        // The table remains locked across publication and retention cleanup;
        // no observer can see a half-retained terminal record. Run admission
        // has ended, so allocation and displaced journal/resource Drop is safe.
        if self.retired_record.is_some() && self.table.jobs[&self.id].record.state.is_terminal() {
            let sequence = self.table.sequence;
            let ring = match self.table.jobs[&self.id].record.terminal_class() {
                TerminalClass::Keyed => &mut self.table.keyed_terminal,
                TerminalClass::Unkeyed => &mut self.table.terminal,
                TerminalClass::TerrainRender => &mut self.table.terrain_terminal,
            };
            ring.push_back((sequence, self.id.clone()));
            let evicted = if ring.len() > TERMINAL_RECORDS {
                ring.pop_front()
            } else {
                None
            };
            self.table.live.retain(|live| live != &self.id);
            if let Some((sequence, old)) = evicted {
                if self.table.physical_live.contains_key(&old) {
                    self.table
                        .physically_retained_terminal
                        .push_back((sequence, old));
                } else {
                    self.table.jobs.remove(&old);
                }
            }
            if let Some(index) = self
                .table
                .retired
                .iter()
                .position(|(_, ids)| ids.contains(&self.id))
            {
                self.table.retired[index].1.remove(&self.id);
                if self.table.retired[index].1.is_empty() {
                    self.table.retired.swap_remove(index);
                }
            }
        }
        drop(self.table);
        drop(self.retired_record);
        drop(self.retired_observation);
        drop(self.retired_hook);
        self.registry.shared.changed.notify_all();
        // A faulty observer cannot suppress the actual native cancellation.
        self.registry.shared.deliver_in(true);
        if let Some(hook) = self.hook {
            hook();
        }
        self.acknowledged
    }
}
impl JobRegistry {
    pub(super) fn prepare_agent_cancellation(
        &self,
        id: &str,
    ) -> Result<PreparedAgentCancellation<'_>, SessionError> {
        let mut table = self.shared.lock();
        if table.closed {
            return Err(SessionError::Cancelled);
        }
        let id = JobId::from_raw(id);
        let entry = table
            .jobs
            .get(&id)
            .ok_or_else(|| SessionError::JobNotFound(id.to_string()))?;
        if entry.terrain.is_some() {
            return Err(SessionError::Other(
                "a terrain render job is cancelled through its exact render request".into(),
            ));
        }
        let state = entry.record.state;
        let acknowledged = matches!(
            state,
            JobState::Queued | JobState::Running | JobState::Cancelling
        );
        let hook = if matches!(state, JobState::Queued | JobState::Running) {
            entry.on_cancel.clone()
        } else {
            None
        };
        let next = if matches!(state, JobState::Queued | JobState::Running) {
            let mut record = entry.record.clone();
            record.cancel_requested = true;
            record.state = if state == JobState::Queued {
                JobState::Cancelled
            } else {
                JobState::Cancelling
            };
            Some(record)
        } else {
            None
        };
        let event = next
            .as_ref()
            .map(|record| table.prepare_cancellation_event(record.clone()));
        Ok(PreparedAgentCancellation {
            registry: self,
            table,
            id,
            next,
            event,
            hook,
            acknowledged,
        })
    }
}

impl Table {
    fn prepare_cancellation_event(&mut self, record: JobRecord) -> PreparedJobEvent {
        let sequence = self.sequence + 1;
        let observation = JobObservation {
            sequence,
            inspection: JobInspection::capture(&record),
        };
        // Unlike registration, abandoned cancellation must preserve polling
        // history too. Reserve one temporary extra slot; expire under admission
        // and move the displaced observation out for later Drop.
        self.observations.reserve(1);
        self.outbox.reserve(2);
        let journal = self
            .retired
            .iter()
            .find(|(_, ids)| ids.contains(&record.id))
            .map(|(journal, _)| journal.clone())
            .or_else(|| self.journal.clone());
        let event = JobEvent {
            sequence,
            job: record,
        };
        let observer = self
            .observer
            .as_ref()
            .map(|observer| (observer.clone(), event.clone()));
        let journal = journal.map(|journal| (journal as Arc<dyn JobObserver>, event));
        PreparedJobEvent {
            sequence,
            targets: [observer, journal],
            observation,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn abandoned_controlled_cancellation_preserves_full_polling_history() {
        let session = Session::new("polling history");
        let registry = session.jobs();
        let JobTicket::New(handle) = session
            .register_job(JobSpec::import(
                "terrain.layer.import",
                JobRequest::default(),
            ))
            .unwrap()
        else {
            panic!("new job")
        };
        handle.start().unwrap();
        for done in 0..(OBSERVATION_RECORDS as u64 + 4) {
            handle.progress("actual registered work", done, None);
        }
        let before =
            registry.observation_page(session.document_id().to_string(), 0, OBSERVATION_RECORDS);
        let prepared = registry
            .prepare_agent_cancellation(handle.id().as_str())
            .unwrap();
        assert_eq!(prepared.table.observations.len(), OBSERVATION_RECORDS);
        drop(prepared);
        let after =
            registry.observation_page(session.document_id().to_string(), 0, OBSERVATION_RECORDS);
        assert_eq!(
            serde_json::to_value(before).unwrap(),
            serde_json::to_value(after).unwrap()
        );
        assert_eq!(
            registry.record(handle.id().as_str()).unwrap().state,
            JobState::Running
        );
    }
}
