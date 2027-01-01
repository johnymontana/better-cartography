//! The host owns Start/Resume. The assistant may inspect only by plan ID.
//! Anonymous transfers may retain strongly validated byte ranges. Mutable
//! pages only retain accounting, never a reusable partial traversal.

use carto_catalog::{
    CatalogDelivery, Licence, LicenceStatus, Release, ServiceKind, TransferState, TransferStatus,
};

use super::{
    AcquisitionLimits, AcquisitionPlan, CredentialRef, DatasetDescriptor, Session, SessionError,
    checkpoint, problem,
};

pub(super) fn failure(e: std::io::Error) -> SessionError {
    SessionError::Other(format!("catalog transfer: {e}"))
}

pub(super) fn limits(limits: &AcquisitionLimits) -> carto_catalog::TransferBudget {
    carto_catalog::TransferBudget::for_limits(
        limits.max_download_bytes,
        limits.chunk_bytes.max(1) as u64,
    )
}

/// Live descriptors date their discovery and the user's terms entry. Strip
/// only those generated stamps for comparison. In particular the digest in
/// the release ID, HTTP validators, custom notes and storage grant remain.
fn live_identity(
    kind: ServiceKind,
    release: &Release,
    licence: &Licence,
) -> Option<(Release, Licence)> {
    let day = release.date.as_deref()?;
    let checked = licence.checked_on.as_deref()?;
    if release.pinned
        || release.verified_on.as_deref() != Some(day)
        || licence.status != LicenceStatus::Known
        || [day, checked].iter().any(|d| {
            d.len() != 10
                || !d.is_ascii()
                || carto_catalog::rfc3339_seconds(&format!("{d}T00:00:00Z")).is_none()
        })
    {
        return None;
    }
    let prefix = match kind {
        ServiceKind::Stac => "a live catalog has no release: the collection document read on ",
        ServiceKind::OgcFeatures | ServiceKind::Wfs => {
            "a live service has no release: the capabilities read on "
        }
        _ => return None,
    };
    let suffix = release
        .note
        .as_deref()?
        .strip_prefix(prefix)?
        .strip_prefix(day)?;
    let user_note = licence
        .note
        .as_deref()?
        .strip_suffix(&format!("entered by the user on {checked}"))?;
    if !user_note.is_empty() && !user_note.ends_with("; ") {
        return None;
    }
    let mut release = release.clone();
    release.date = None;
    release.verified_on = None;
    release.note = Some(format!("{prefix}{suffix}"));
    let mut licence = licence.clone();
    licence.checked_on = None;
    licence.note = Some(user_note.to_string());
    Some((release, licence))
}

/// A CLI re-description can cross midnight. Use the current recorded terms
/// for provenance only when the same grant was entered again and the service
/// identity agrees. No comparison is relaxed for other plan fields.
pub(super) fn refresh_service_dates(session: &Session, plan: &mut AcquisitionPlan) {
    if plan
        .transfer
        .as_ref()
        .is_none_or(|t| t.checkpoint_budget.is_none())
    {
        return;
    }
    let Some(current) = session.catalog().describe(&plan.dataset_id) else {
        return;
    };
    let Some(service) = &current.service else {
        return;
    };
    if plan.release.date > current.release.date
        || plan.licence.checked_on > current.licence.checked_on
        || (plan.release == current.release && plan.licence == current.licence)
    {
        return;
    }
    if let Some(identity) = live_identity(service.kind, &current.release, &current.licence)
        && live_identity(service.kind, &plan.release, &plan.licence) == Some(identity)
    {
        plan.release.clone_from(&current.release);
        plan.licence.clone_from(&current.licence);
        if let Some(day) = &current.release.date {
            plan.cached_on.clone_from(day);
        }
    }
}

pub(super) fn scope(
    session: &Session,
    plan: &AcquisitionPlan,
    descriptor: &DatasetDescriptor,
) -> Result<String, SessionError> {
    let mut identity = std::borrow::Cow::Borrowed(descriptor);
    if carto_catalog::is_usgs_window(&descriptor.id) && descriptor.release.pinned {
        // A renewed survey search can cross midnight. Keep every source
        // id, object length, publication, FGDC digest and grid in scope.
        identity.to_mut().release.verified_on = None;
    }
    if let Some(service) = &descriptor.service
        && let Some((release, licence)) =
            live_identity(service.kind, &descriptor.release, &descriptor.licence)
    {
        let normalized = identity.to_mut();
        normalized.release = release;
        normalized.licence = licence;
        // This diagnostic includes the description day too. Keep the
        // count itself, which is part of the service descriptor.
        if matches!(service.kind, ServiceKind::OgcFeatures | ServiceKind::Wfs)
            && let (Some(n), Some(day)) = (service.number_matched, &descriptor.release.date)
            && descriptor.estimate_basis
                == format!(
                    "numberMatched: the service counted {n} features in the whole collection on {day}; the area's share is counted by the job"
                )
        {
            normalized.estimate_basis = format!("numberMatched: {n}");
        }
    }
    Ok(checkpoint::digest(serde_json::to_vec(&(
        session.document_id(),
        &plan.plan_id,
        identity.as_ref(),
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
                "no matching paused transfer to retry, review a fresh plan",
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
        let scope = scope(self, plan, descriptor)?;
        let mut budget = limits(bounds);
        budget.include_archive(descriptor);
        if let Some(t) = &plan.transfer
            && matches!(
                t.unit,
                carto_catalog::TransferUnit::CogWindow | carto_catalog::TransferUnit::ServicePage
            )
            && let Some(reviewed) = &t.checkpoint_budget
        {
            budget.buffer_bytes = reviewed.buffer_bytes.min(budget.body_bytes);
        }
        Ok(Some(
            checkpoint::Request {
                root,
                scope,
                revision: self.revision(),
                plan_id: plan.plan_id.clone(),
                budget,
                review,
            }
            .preflight()
            .map_err(failure)?,
        ))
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
        let mut status = TransferStatus {
            plan_id: plan_id.to_string(),
            budget: limits(&AcquisitionLimits::default()),
            attempt: None,
            can_resume: false,
            delivery: None,
        };
        // Storage permission can change without changing the plan ID. A
        // previous pause must not mask a fresh Add without checkpoints.
        // Prefer it only while the completed job and live source still match.
        if let Some((plan, job)) = &self.add_without_checkpoint
            && plan == plan_id
            && let Some(receipt) = self.committed_delivery(plan_id, job.as_str())
        {
            status.delivery = Some(receipt);
            return Ok(status);
        }
        let ledger = self
            .transfer_root()
            .map(|root| checkpoint::Ledger::inspect(&root, plan_id))
            .transpose()
            .map_err(failure)?
            .flatten();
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
        if job.id.as_str() != job_id
            || job.kind != crate::JobKind::Import
            || job.operation_id.as_deref() != Some(super::ACQUISITION_OPERATION)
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
            provider_id: snapshot.provider_id.clone(),
            role_id: snapshot.dataset_id.clone(),
            layer_id: layer_id.to_owned(),
            revision: self.revision(),
        })
    }
}
