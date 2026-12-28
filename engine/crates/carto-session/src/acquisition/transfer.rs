//! The host owns Start/Resume. The assistant may inspect only by plan ID.
//! Reuse is restricted to anonymous files and bounded AWS tile sets. An authenticated
//! service, a mutable listing or an incomplete preview cannot opt itself in.

use carto_catalog::{CatalogDelivery, TransferState, TransferStatus};

use super::{
    AcquisitionLimits, AcquisitionPlan, CredentialRef, DatasetDescriptor, Session, SessionError,
    checkpoint, problem,
};

pub(super) fn failure(e: std::io::Error) -> SessionError {
    SessionError::Other(format!("catalog transfer: {e}"))
}

fn limits(limits: &AcquisitionLimits) -> carto_catalog::TransferBudget {
    carto_catalog::TransferBudget::for_limits(
        limits.max_download_bytes,
        limits.chunk_bytes.max(1) as u64,
    )
}

pub(super) fn scope(
    session: &Session,
    plan: &AcquisitionPlan,
    descriptor: &DatasetDescriptor,
) -> Result<String, SessionError> {
    Ok(checkpoint::digest(serde_json::to_vec(&(
        session.document_id(),
        &plan.plan_id,
        descriptor,
    ))?))
}

impl Session {
    fn transfer_root(&self) -> Option<std::path::PathBuf> {
        self.job_journal_root.as_ref().map(|root| {
            root.join(self.document_id().to_string())
                .join("transfers-v1")
        })
    }

    pub(super) fn transfer_request(
        &self,
        plan: &AcquisitionPlan,
        descriptor: &DatasetDescriptor,
        bounds: &AcquisitionLimits,
        review: Option<checkpoint::Review>,
    ) -> Result<Option<checkpoint::Request>, SessionError> {
        let unavailable = || {
            problem(
                "/job_id",
                "stale",
                "no matching paused transfer to resume, review a fresh plan",
            )
        };
        let Some(root) = self.transfer_root().filter(|_| {
            plan.transfer
                .as_ref()
                .is_some_and(|p| p.checkpoint_budget.is_some())
                && plan.credential == CredentialRef::None
        }) else {
            return if review.is_some() {
                Err(unavailable())
            } else {
                Ok(None)
            };
        };
        if let Some(ref prior) = review {
            let status = self.catalog_transfer_status(&plan.plan_id)?;
            if status
                .attempt
                .as_ref()
                .is_none_or(|a| !prior.matches(&a.job_id, a.state, status.can_resume))
            {
                return Err(unavailable());
            }
        }
        let scope = scope(self, plan, descriptor)?;
        Ok(Some(checkpoint::Request {
            root,
            scope,
            revision: self.revision(),
            plan_id: plan.plan_id.clone(),
            budget: limits(bounds),
            review,
        }))
    }

    /// Read bounded transfer facts without sending anything, granting a
    /// permission or creating a checkpoint. A receipt is derived from the
    /// *current document* and a matching completed job, never the disk cache.
    pub fn catalog_transfer_status(&self, plan_id: &str) -> Result<TransferStatus, SessionError> {
        if !checkpoint::valid_digest(plan_id) {
            return Err(problem(
                "/plan_id",
                "range",
                "use the plan ID from the acquisition preview",
            ));
        }
        let ledger = self
            .transfer_root()
            .map(|root| checkpoint::Ledger::inspect(&root, plan_id))
            .transpose()
            .map_err(failure)?
            .flatten();
        let mut status = TransferStatus {
            plan_id: plan_id.to_string(),
            budget: limits(&AcquisitionLimits::default()),
            attempt: None,
            can_resume: false,
            delivery: None,
        };
        if let Some(ledger) = ledger {
            status.can_resume = ledger.resumable(self.revision());
            if ledger.attempt.state == TransferState::Committed {
                status.delivery = self.committed_delivery(plan_id, &ledger.attempt.job_id);
            }
            status.budget = ledger.budget;
            status.attempt = Some(ledger.attempt);
        }
        Ok(status)
    }

    fn committed_delivery(&self, plan_id: &str, job_id: &str) -> Option<CatalogDelivery> {
        let job = self.job_record(job_id)?;
        if job.operation_id.as_deref() != Some(super::ACQUISITION_OPERATION)
            || job.state != crate::JobState::Completed
        {
            return None;
        }
        let result = job.result?;
        let layer_id = result.get("layer_id")?.as_str()?;
        let source = self.layer_source(layer_id).ok()??;
        let snapshot = &source.snapshot;
        if snapshot.completeness != carto_catalog::Completeness::Complete
            || snapshot.plan_id != plan_id
            || snapshot.requested_area.frozen_at_revision.checked_add(1) != Some(self.revision())
            || result.get("snapshot")? != &serde_json::to_value(snapshot).ok()?
        {
            return None;
        }
        Some(CatalogDelivery {
            plan_id: plan_id.to_owned(),
            job_id: job_id.to_owned(),
            snapshot_id: checkpoint::digest(serde_json::to_vec(snapshot).ok()?),
            dataset_id: snapshot.dataset_id.clone(),
            layer_id: layer_id.to_owned(),
            revision: self.revision(),
        })
    }
}
