//! Schema-checked proposal lifecycle. Apply is an explicit native/CLI action.
use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{Outcome, ProposalPreviewOptions, ProposalSpec, Session, SessionError};
fn begin(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let spec = ProposalSpec {
        operation_id: a.str("operation_id")?,
        title: a.str("title")?,
        rationale: a.str("rationale")?,
        base_revision: a.get("base_revision")?,
        steps: a.get("steps")?,
    };
    Ok(Reply::Outcome(match s.begin_proposal(spec) {
        Ok(record) => Outcome::Success {
            revision: s.revision(),
            result: result_json(&record)?,
            summary: "Proposal receipt; inspect its state. A previewing proposal requires the user's native Apply or explicit Discard.".into(),
        },
        Err(error) => error.into_outcome(),
    }))
}
fn begin_labels(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let request = crate::LabelOverlapRequest {
        operation_id: a.str("operation_id")?,
        preview_id: a.str("preview_id")?,
        layer_ids: a.get("layer_ids")?,
        max_iterations: a.opt::<u8>("max_iterations")?.unwrap_or(3),
    };
    let result = (|| {
        let completed = s.capture_label_overlap(request)?.run()?;
        s.finish_label_overlap(completed)
    })();
    Ok(match result {
        Ok(report) => Reply::value(
            result_json(&report)?,
            "Measured label repair; a proposal_ready result awaits the user's Apply or Discard.",
        ),
        Err(error) => Reply::Outcome(error.into_outcome()),
    })
}
fn get(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("operation_id")?;
    Ok(match s.proposal(&id) {
        Some(record) => Reply::value(result_json(&record)?, "Proposal record"),
        None => Reply::Outcome(Outcome::problem(
            "/operation_id",
            "missing_target",
            "Unknown proposal",
        )),
    })
}
fn check(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("operation_id")?;
    Ok(match s.check_proposal(&id) {
        Ok(status) => Reply::value(
            result_json(&status)?,
            "Proposal validity and actual engine change rows",
        ),
        Err(error) => Reply::Outcome(error.into_outcome()),
    })
}
fn retry(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let spec = crate::ProposalRetrySpec {
        operation_id: a.str("operation_id")?,
        replacement_operation_id: a.str("replacement_operation_id")?,
        base_revision: a.get("base_revision")?,
        preview: a.get("preview")?,
    };
    Ok(Reply::Outcome(match s.retry_proposal(spec) {
        Ok(record) => Outcome::Success {
            revision: s.revision(),
            result: result_json(&record)?,
            summary: "Current-base replacement staged and rendered; not applied".into(),
        },
        Err(error) => error.into_outcome(),
    }))
}
fn cancel(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("operation_id")?;
    Ok(Reply::Outcome(match s.cancel_proposal(&id) {
        Ok(record) => Outcome::Success {
            revision: s.revision(),
            result: result_json(&record)?,
            summary: "Proposal receipt; document unchanged by this call".into(),
        },
        Err(e) => e.into_outcome(),
    }))
}
fn preview(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("operation_id")?;
    let options = ProposalPreviewOptions {
        width: a.get("width")?,
        height: a.get("height")?,
        extent: a.opt("extent")?,
    };
    Ok(match s.preview_proposal(&id, options) {
        Ok(preview) => Reply::Transport(preview.transport(s.revision())?),
        Err(e) => Reply::Outcome(e.into_outcome()),
    })
}
pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("agent.proposal.begin", begin),
    ("agent.proposal.begin_labels", begin_labels),
    ("agent.proposal.get", get),
    ("agent.proposal.check", check),
    ("agent.proposal.retry", retry),
    ("agent.proposal.cancel", cancel),
    ("agent.proposal.preview", preview),
];
