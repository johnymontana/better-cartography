//! `agent.changeset.*` (#44): prepared change-sets, their commit, revert
//! and cancel. Every handler returns its outcome explicitly
//! ([`ChangeSetOutcome::into_outcome`]): preparing and cancelling commit
//! nothing, and a conflict is `stale_revision` with the record readable
//! through `agent.changeset.get`.

use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::capabilities::{self, Capability};
use crate::invoke::{Outcome, outcome_of_error};
use crate::{
    ChangeSetError, ChangeSetOutcome, ChangeSetSpec, ChangeSetState, ChangeStep, ReadScope,
    Session, SessionError,
};

fn row(id: &str) -> &'static Capability {
    capabilities::find(id).expect("an agent.changeset row")
}

fn unknown(operation_id: &str) -> Reply {
    Reply::Outcome(Outcome::problem(
        "/operation_id",
        "missing_target",
        format!(
            "no change-set has the operation id {operation_id:?}; agent.changeset.list lists them"
        ),
    ))
}

fn begin(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let spec = ChangeSetSpec {
        operation_id: args.str("operation_id")?,
        label: args.str("label")?,
        expected_revision: args.opt_u64("expected_revision")?,
        reads: args.opt::<Vec<ReadScope>>("reads")?.unwrap_or_default(),
        steps: args.get::<Vec<ChangeStep>>("steps")?,
    };
    match s.begin_change_set(spec) {
        Ok(record) => {
            let summary = format!(
                "Prepared “{}” at revision {}: {} step(s), {} no-op; nothing is applied until \
                 agent.changeset.commit",
                record.label,
                record.prepared_revision,
                record.steps.len(),
                record.steps.iter().filter(|s| s.noop).count()
            );
            let summary = match record.state {
                ChangeSetState::Prepared => summary,
                state => format!(
                    "The operation id was used already for this change-set, now {}",
                    serde_json::to_value(state)?.as_str().unwrap_or_default()
                ),
            };
            Ok(Reply::Outcome(Outcome::Success {
                revision: s.revision(),
                result: result_json(&record)?,
                summary,
            }))
        }
        Err(ChangeSetError::Invalid(problems)) => Ok(Reply::Outcome(Outcome::validation(problems))),
        Err(ChangeSetError::Session(e)) => Ok(Reply::Outcome(outcome_of_error(
            row("agent.changeset.begin"),
            &serde_json::Value::Object(args.values().clone()),
            e,
        ))),
    }
}

fn run(
    s: &mut Session,
    args: &mut Arguments,
    f: fn(&mut Session, &str) -> Result<ChangeSetOutcome, SessionError>,
) -> Result<Reply, SessionError> {
    let operation_id = args.str("operation_id")?;
    if s.change_set(&operation_id).is_none() {
        return Ok(unknown(&operation_id));
    }
    Ok(Reply::Outcome(f(s, &operation_id)?.into_outcome()))
}

fn commit(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    run(s, args, Session::commit_change_set)
}

fn revert(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    run(s, args, Session::revert_change_set)
}

fn cancel(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    run(s, args, Session::cancel_change_set)
}

fn get(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let operation_id = args.str("operation_id")?;
    let Some(record) = s.change_set(&operation_id) else {
        return Ok(unknown(&operation_id));
    };
    let summary = format!(
        "Change-set “{}”: {}",
        record.label,
        serde_json::to_value(record.state)?
            .as_str()
            .unwrap_or_default()
    );
    Ok(Reply::value(result_json(record)?, summary))
}

fn list(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let state: Option<ChangeSetState> = args.opt("state")?;
    let records: Vec<_> = s
        .change_sets()
        .into_iter()
        .filter(|r| state.is_none_or(|state| r.state == state))
        .collect();
    let summary = format!("{} change-set(s)", records.len());
    Ok(Reply::value(result_json(&records)?, summary))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("agent.changeset.begin", begin),
    ("agent.changeset.cancel", cancel),
    ("agent.changeset.commit", commit),
    ("agent.changeset.get", get),
    ("agent.changeset.list", list),
    ("agent.changeset.revert", revert),
];
