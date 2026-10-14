//! Host-owned agent execution identity and revocable commit admission (#44).
//! Neither run controls nor their replacement epoch are model arguments.

use std::sync::{Arc, Mutex, Weak};

use carto_core::command::CommitControl;

use crate::capabilities::{Capability, Kind};
use crate::jobs::{JobRegistry, JobTicket};
use crate::{InvokeRequest, Outcome, Session, SessionError};

#[derive(Debug, Default)]
pub(crate) struct AgentEpoch(Mutex<Vec<Weak<RunState>>>);

#[derive(Debug, Default)]
struct RunState {
    commit: CommitControl,
    jobs: Mutex<Vec<(Weak<JobRegistry>, String)>>,
}

/// An opaque native run, bound to one actual session incarnation. A reopened
/// document's UUID and revision cannot resurrect this control.
#[derive(Debug, Clone)]
pub struct AgentRunControl {
    document_id: String,
    epoch: Arc<AgentEpoch>,
    state: Arc<RunState>,
}

impl AgentRunControl {
    /// Does not acquire Session/Engine. Only the tiny publication gate is shared
    /// with commits; job cancellation/journal/observer callbacks happen after it.
    pub fn stop(&self) -> bool {
        let first = self.state.commit.stop();
        if !first {
            return false;
        }
        let jobs = self
            .state
            .jobs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if !jobs.is_empty() {
            // Acknowledgement never waits for a journal or observer callback.
            // The registry still reports the actual teardown asynchronously.
            let _ = std::thread::Builder::new()
                .name("agent-job-cancel".into())
                .spawn(move || {
                    for (registry, id) in jobs {
                        if let Some(registry) = registry.upgrade() {
                            let _ = registry.cancel(&id);
                        }
                    }
                });
        }
        first
    }

    pub fn is_stopped(&self) -> bool {
        self.state.commit.is_stopped()
    }
    pub fn document_id(&self) -> &str {
        &self.document_id
    }
    pub(crate) fn commit(&self) -> CommitControl {
        self.state.commit.clone()
    }

    /// Registration and callbacks never hold commit admission. Either Stop sees
    /// this newly owned job, or attachment sees Stop and cancels it immediately.
    pub(crate) fn attach_job(
        &self,
        registry: &Arc<JobRegistry>,
        ticket: &JobTicket,
    ) -> Result<(), SessionError> {
        let JobTicket::New(handle) = ticket else {
            return Ok(());
        };
        let id = handle.id().to_string();
        let accepted = {
            let mut jobs = self
                .state
                .jobs
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if jobs.len() >= 256 {
                false
            } else {
                jobs.push((Arc::downgrade(registry), id.clone()));
                true
            }
        };
        if !accepted {
            let _ = registry.cancel(&id);
            return Err(SessionError::Other(
                "Agent run reached its owned-job limit".into(),
            ));
        }
        if self.is_stopped() {
            let _ = registry.cancel(&id);
            return Err(SessionError::Cancelled);
        }
        Ok(())
    }
}

impl AgentEpoch {
    pub(crate) fn invalidate(&self) {
        let controls = std::mem::take(
            &mut *self
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        for state in controls.into_iter().filter_map(|weak| weak.upgrade()) {
            // Replacement may not wait on callbacks while holding Session. Jobs
            // are already quiescent at replacement; invalidate commit admission.
            state.commit.stop();
        }
    }
}

impl Session {
    pub(crate) fn active_agent_run(&self) -> Option<AgentRunControl> {
        self.active_agent_control.clone()
    }

    pub(crate) fn check_agent_control(
        &self,
        control: &AgentRunControl,
        scope: &str,
    ) -> Result<(), Outcome> {
        if !Arc::ptr_eq(&self.agent_epoch, &control.epoch)
            || control.document_id != self.document_id().to_string()
        {
            return Err(Outcome::Denied {
                reason_code: "host.document_closed_or_replaced".into(),
                scope: scope.into(),
            });
        }
        if control.is_stopped() {
            return Err(Outcome::Cancelled { job_id: None });
        }
        Ok(())
    }

    /// External work uses an owned issued-effect record, then performs its I/O
    /// after this short section. The mark closure must only move in-memory state
    /// and return displaced owners for later Drop. After issue, report the actual
    /// completion even if Stop arrives; this is not a History rollback claim.
    pub(crate) fn claim_agent_external_effect<T>(
        &mut self,
        control: &AgentRunControl,
        scope: &str,
        mark_owned_issued: impl FnOnce(&mut Self) -> T,
    ) -> Result<T, Outcome> {
        self.check_agent_control(control, scope)?;
        let previous = self.active_agent_control.replace(control.clone());
        let result = self
            .publish_agent_state(mark_owned_issued)
            .map_err(|_| Outcome::Cancelled { job_id: None });
        self.active_agent_control = previous;
        result
    }

    /// Exact native decision, bound atomically to the run's session incarnation.
    /// A precheck followed by generic grant_approval could authorize a replacement.
    pub fn grant_agent_approval(
        &mut self,
        control: &AgentRunControl,
        approval_id: &str,
    ) -> Result<crate::policy::PendingApproval, Outcome> {
        self.check_agent_control(control, "policy.approval.grant")?;
        let previous = self.active_agent_control.replace(control.clone());
        let result = self
            .grant_approval(approval_id)
            .map_err(|error| match error {
                crate::policy::PolicyError::Cancelled => Outcome::Cancelled { job_id: None },
                other => Outcome::Failed {
                    message: other.to_string(),
                },
            });
        self.active_agent_control = previous;
        result
    }
    /// Host-only, called once per explicit new run under the engine lock.
    pub fn begin_agent_run(&self, document_id: &str) -> Result<AgentRunControl, SessionError> {
        if document_id != self.document_id().to_string() {
            return Err(SessionError::Other(
                "Agent run target was closed or replaced".into(),
            ));
        }
        let mut controls = self
            .agent_epoch
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        controls.retain(|weak| weak.strong_count() != 0);
        if controls.len() >= 64 {
            return Err(SessionError::Other(
                "Too many live agent run controls for this document".into(),
            ));
        }
        let state = Arc::new(RunState::default());
        controls.push(Arc::downgrade(&state));
        Ok(AgentRunControl {
            document_id: document_id.into(),
            epoch: self.agent_epoch.clone(),
            state,
        })
    }

    pub(crate) fn invalidate_agent_runs(&mut self) {
        self.agent_epoch.invalidate();
        self.agent_epoch = Arc::new(AgentEpoch::default());
    }

    /// The actual dispatcher, with scoped History and commandless-state guards.
    /// A caller must serialize this with the session, as the FFI does.
    pub fn invoke_agent_controlled(
        &mut self,
        control: &AgentRunControl,
        request: InvokeRequest,
    ) -> Outcome {
        if let Err(refused) = self.check_agent_control(control, &request.operation_id) {
            return refused;
        }
        let previous = self.active_agent_control.replace(control.clone());
        let previous_history = self.history.set_commit_control(Some(control.commit()));
        let published = control.state.commit.publication_count();
        let revision = self.revision();
        let outcome = self.invoke(request);
        self.history.set_commit_control(previous_history);
        self.active_agent_control = previous;
        // A late read/no-op has no committed evidence. Already recorded edits,
        // state publications and real job identities keep their actual result.
        if control.is_stopped()
            && self.revision() == revision
            && control.state.commit.publication_count() == published
            && matches!(outcome, Outcome::Success { .. } | Outcome::Unchanged { .. })
        {
            Outcome::Cancelled { job_id: None }
        } else {
            outcome
        }
    }

    /// Guard only a bounded in-memory publication. Construct/validate the value
    /// first; return displaced values so expensive drops occur after the permit.
    pub(crate) fn publish_agent_state<T>(
        &mut self,
        publish: impl FnOnce(&mut Self) -> T,
    ) -> Result<T, SessionError> {
        let control = self
            .active_agent_control
            .as_ref()
            .map(AgentRunControl::commit);
        let mut admission = control.as_ref().map(CommitControl::admit).transpose()?;
        let value = publish(self);
        if let Some(admission) = &mut admission {
            admission.published();
        }
        Ok(value)
    }

    pub(crate) fn guard_agent_dispatch(&self, row: &Capability) -> Result<(), Outcome> {
        let Some(control) = &self.active_agent_control else {
            return Ok(());
        };
        if control.is_stopped() {
            return Err(Outcome::Cancelled { job_id: None });
        }
        if row.kind == Kind::Action && !SAFE_ACTIONS.contains(&row.id) {
            // Temporary until staged/owned external (#579) and presentation/job
            // (#44) effects acquire their own publication contract.
            let owner = if row.id.starts_with("terrain.") || row.id.starts_with("host.settings.") {
                "#44"
            } else {
                "#579"
            };
            return Err(Outcome::Unavailable {
                state: "pending-adapter".into(),
                owner: Some(owner.into()),
                milestone: None,
            });
        }
        Ok(())
    }
}

/// Audited command/short-state paths. New action rows must explicitly acquire
/// commit admission or an owned external-effect contract before joining this list.
const SAFE_ACTIONS: &[&str] = &[
    "agent.changeset.begin",
    "agent.changeset.cancel",
    "agent.changeset.commit",
    "agent.changeset.revert",
    "agent.constraint.add",
    "agent.constraint.remove",
    "agent.constraint.set",
    "capability.registry.run",
    "data.column.add",
    "data.column.remove",
    "data.column.set",
    "data.raster.import",
    "data.raster_url.import",
    "document.history.redo",
    "document.history.undo",
    "host.context.set",
    "label.layer_overrides.remove",
    "label.override.remove",
    "label.override.set",
    "layer.blend.set",
    "layer.lock.set",
    "layer.name.set",
    "layer.opacity.set",
    "layer.scale_range.set",
    "layer.style.set",
    "layer.style.set_patch",
    "layer.tree.group",
    "layer.tree.move",
    "layer.tree.remove",
    "layer.tree.ungroup",
    "layer.visibility.set",
    "projection.crs.set",
    "style.preset.apply",
    "style.raster.set",
    "style.simple.set",
    "terrain.baseline.revert",
    "terrain.builtin_preset.apply",
    "terrain.lake_flattening.add",
    "terrain.layer.remove",
    "terrain.node.add",
    "terrain.node.move",
    "terrain.node.remove",
    "terrain.node.set",
    "terrain.node.set_enabled",
    "terrain.node.set_parameter",
    "terrain.node.set_port",
    "terrain.output.set",
    "terrain.pipeline.set",
    "terrain.preset.add_copy",
    "terrain.preset.apply",
    "terrain.preset.import",
    "terrain.preset.remove",
    "terrain.preset.rename",
    "terrain.preset.save",
    "terrain.preset.set",
    "terrain.scale.set",
    "terrain.tint.add",
    "terrain.tone.add",
    "tile.mvt.add",
    "tile.pmtiles.import",
    "tile.xyz.add",
    "view.extent.set",
    "view.extent.set_to_data",
    "view.extent.set_to_features",
];

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn old_run_cannot_grant_an_identical_approval_in_a_same_uuid_replacement() {
        let mut session = Session::new("Approval binding");
        let control = session
            .begin_agent_run(&session.document_id().to_string())
            .unwrap();
        let request = || {
            InvokeRequest::new(
                "asset.file.import",
                json!({"path":"/tmp/never-owned-agent-symbol.svg"}),
            )
        };
        let Outcome::NeedsApproval { approval_id, .. } = session.invoke(request()) else {
            panic!("expected pending approval")
        };
        let project = session.project_json().unwrap();
        session.load_project_json(&project).unwrap();
        let Outcome::NeedsApproval {
            approval_id: replacement_id,
            ..
        } = session.invoke(request())
        else {
            panic!("expected replacement approval")
        };
        assert_eq!(
            approval_id, replacement_id,
            "the regression must exercise identical old binding IDs"
        );
        assert_eq!(session.document_id().to_string(), control.document_id());
        assert!(matches!(
            session.grant_agent_approval(&control, &approval_id),
            Err(Outcome::Denied { .. })
        ));
        assert!(
            matches!(session.invoke(request()), Outcome::NeedsApproval { .. }),
            "replacement must not inherit authorization"
        );
    }

    #[test]
    fn stop_at_real_approval_publication_preserves_the_pending_call_without_a_grant() {
        let mut session = Session::new("Stopped approval");
        let request = || {
            InvokeRequest::new(
                "asset.file.import",
                json!({"path":"/tmp/never-owned-agent-symbol.svg"}),
            )
        };
        let Outcome::NeedsApproval { approval_id, .. } = session.invoke(request()) else {
            panic!("expected pending approval")
        };
        let control = session
            .begin_agent_run(&session.document_id().to_string())
            .unwrap();
        session.active_agent_control = Some(control.clone());
        control.stop();
        // Invoke the actual shared grant method with its active run installed:
        // the final swap must refuse even after validation/preparation has run.
        assert!(matches!(
            session.grant_approval(&approval_id),
            Err(crate::policy::PolicyError::Cancelled)
        ));
        session.active_agent_control = None;
        assert!(matches!(
            session.invoke(request()),
            Outcome::NeedsApproval { .. }
        ));
        assert_eq!(session.pending_approvals().len(), 1);
        assert_eq!(session.revision(), 0);
    }

    #[test]
    fn old_controls_cannot_follow_reload_save_as_or_another_engine_with_the_same_uuid() {
        let mut session = Session::new("Bound");
        let document = session.document_id().to_string();
        let reload = session.begin_agent_run(&document).unwrap();
        let json = session.project_json().unwrap();
        session.load_project_json(&json).unwrap();
        assert_eq!(session.document_id().to_string(), document);
        assert!(reload.is_stopped());
        let request = || InvokeRequest::new("projection.crs.set", json!({"crs":"EPSG:4326"}));
        assert!(matches!(
            session.invoke_agent_controlled(&reload, request()),
            Outcome::Denied { .. }
        ));
        let copy = session.begin_agent_run(&document).unwrap();
        session.fork_document_identity();
        assert!(copy.is_stopped());
        assert!(matches!(
            session.invoke_agent_controlled(&copy, request()),
            Outcome::Denied { .. }
        ));
        let current = session
            .begin_agent_run(&session.document_id().to_string())
            .unwrap();
        let mut other = Session::new("Other");
        other
            .load_project_json(&session.project_json().unwrap())
            .unwrap();
        assert_eq!(other.document_id(), session.document_id());
        assert!(matches!(
            other.invoke_agent_controlled(&current, request()),
            Outcome::Denied { .. }
        ));
        assert!(session.invoke_agent_controlled(&current, request()).is_ok());
        let revision = session.revision();
        current.stop();
        assert!(matches!(
            session.invoke_agent_controlled(
                &current,
                InvokeRequest::new("document.history.undo", json!({}))
            ),
            Outcome::Cancelled { .. }
        ));
        assert_eq!(session.revision(), revision);
        session.undo().unwrap();
        assert!(session.revision() > revision);
    }

    #[test]
    fn live_controls_are_bounded_and_dropped_ones_do_not_leak_the_epoch() {
        let session = Session::new("Controls");
        let document = session.document_id().to_string();
        let held: Vec<_> = (0..64)
            .map(|_| session.begin_agent_run(&document).unwrap())
            .collect();
        assert!(session.begin_agent_run(&document).is_err());
        drop(held);
        assert!(session.begin_agent_run(&document).is_ok());
    }

    #[test]
    fn unaudited_external_rows_are_refused_before_policy_staging_or_any_file_effect() {
        let mut session = Session::new("External");
        let control = session
            .begin_agent_run(&session.document_id().to_string())
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("must-not-exist");
        let request = InvokeRequest::new(
            "data.database.import",
            json!({"path":missing,"database":missing}),
        );
        assert!(
            matches!(session.invoke_agent_controlled(&control,request),Outcome::Unavailable {ref owner,..} if owner.as_deref()==Some("#579"))
        );
        assert!(session.pending_approvals().is_empty());
        assert!(!missing.exists());
        assert_eq!(session.revision(), 0);
        for id in SAFE_ACTIONS {
            let row = crate::capabilities::find(id).unwrap();
            assert_eq!(row.kind, Kind::Action, "{id}");
            assert_eq!(
                row.availability,
                crate::capabilities::Availability::Implemented,
                "{id}"
            );
        }
    }

    #[test]
    fn bounded_commandless_publication_checks_stop_at_the_actual_state_swap() {
        let mut session = Session::new("Context");
        let control = session
            .begin_agent_run(&session.document_id().to_string())
            .unwrap();
        session.active_agent_control = Some(control.clone());
        let context = crate::HostContext {
            document_id: session.document_id().to_string(),
            revision: session.revision(),
            selected_layer_ids: vec![],
            selected_feature_ids: vec![],
            selected_label_ids: vec![],
            view_extent: crate::Bbox::new(0., 0., 1., 1.),
            canvas_size: (800, 600),
        };
        control.stop();
        assert!(matches!(
            session.set_host_context(context),
            Err(SessionError::Command(
                carto_core::command::CommandError::Cancelled
            ))
        ));
        assert!(session.host_context().is_none());
        session.active_agent_control = None;
        assert_eq!(session.revision(), 0);
        assert!(session.take_change_events().is_empty());
    }
}
