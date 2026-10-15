//! Bounded registry transport over the existing session jobs (#506).
//! Polling retains independent event history and never replaces native hooks.
use super::super::registry::{Arguments, Handler, Reply, result_json};
use crate::{Outcome, Session, SessionError};
use serde_json::json;

fn limit(a: &mut Arguments, default: usize) -> Result<usize, SessionError> {
    let limit = a.opt_u64("limit")?.unwrap_or(default as u64);
    if !(1..=32).contains(&limit) {
        return Err(a.refuse(
            "limit",
            "range",
            "limit must be between 1 and 32 records".into(),
        ));
    }
    Ok(limit as usize)
}

fn identity(s: &Session, a: &mut Arguments) -> Result<(), SessionError> {
    let document = a.str("document_id")?;
    let registry = a.str("registry_id")?;
    if document != s.document_id().to_string() {
        return Err(a.refuse(
            "document_id",
            "missing_target",
            "the originating document is no longer open in this session".into(),
        ));
    }
    if registry != s.jobs().registry_id() {
        return Err(a.refuse(
            "registry_id",
            "missing_target",
            "the originating job registry was replaced; list jobs again before choosing a target"
                .into(),
        ));
    }
    Ok(())
}

fn list(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let job = a.opt_str("job_id")?;
    let after = a.opt_str("after_job_id")?;
    let limit = limit(a, 16)?;
    if job.is_some() && after.is_some() {
        return Err(a.refuse(
            "after_job_id",
            "conflict",
            "a single job lookup cannot also use a page cursor".into(),
        ));
    }
    // Reconciliation is the same operation the native job list performs.
    s.terrain_render_status();
    let page = match s.jobs().inspection_page(
        s.document_id().to_string(),
        job.as_deref(),
        after.as_deref(),
        limit,
    ) {
        Ok(page) => page,
        Err(SessionError::JobNotFound(_)) => {
            return Ok(Reply::Outcome(Outcome::problem(
                "/job_id",
                "missing_target",
                "no such job in this document's registry or journal",
            )));
        }
        Err(error) => return Err(error),
    };
    Ok(Reply::value(
        result_json(&page)?,
        "Bounded current job records; omitted details and further pages are explicit",
    ))
}

fn observe(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    identity(s, a)?;
    let after = a.opt_u64("after_sequence")?.unwrap_or(0);
    let limit = limit(a, 8)?;
    s.terrain_render_status();
    let page = s
        .jobs()
        .observation_page(s.document_id().to_string(), after, limit);
    if after > page.latest_sequence {
        return Err(a.refuse(
            "after_sequence",
            "range",
            "the cursor is ahead of this registry; use its last reported sequence".into(),
        ));
    }
    Ok(Reply::value(
        result_json(&page)?,
        if page.gap {
            "Some old events expired; reconcile from job.registry.list before continuing"
        } else {
            "Bounded job events from the exact registry; native observers remain installed"
        },
    ))
}

/// Also used by export.job.cancel. The originating document/registry tokens
/// must match before asking the shared controller, including for terminal jobs.
pub(super) fn cancel(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    identity(s, a)?;
    let job = a.str("job_id")?;
    let acknowledged = match s.cancel_job(&job) {
        Ok(value) => value,
        Err(SessionError::JobNotFound(_)) => {
            return Ok(Reply::Outcome(Outcome::problem(
                "/job_id",
                "missing_target",
                "no such job in this document's registry or journal",
            )));
        }
        Err(error) => return Err(error),
    };
    Ok(Reply::Outcome(Outcome::Success {
        revision: s.revision(),
        result: json!(acknowledged),
        summary: if acknowledged {
            "Cancellation requested; physical completion is reported separately"
        } else {
            "The job already has a terminal outcome"
        }
        .into(),
    }))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("job.registry.list", list),
    ("job.registry.observe", observe),
    ("job.registry.cancel", cancel),
    ("export.job.cancel", cancel),
];

#[cfg(test)]
mod tests;
