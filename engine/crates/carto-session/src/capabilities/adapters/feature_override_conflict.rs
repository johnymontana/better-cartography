//! `feature.override_conflict.list` and `.set_resolution` (#883): each handler adapts
//! its arguments to one `Session` method; a resolve runs as the agent's
//! (`EditIntent::Capability`), so live region constraints apply.

use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::constraint_edits::EditIntent;
use crate::{FeatureOverrideResolution, Session, SessionError, ValidationProblem};

fn conflicts(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let layer = a.layer_id("layer_id")?;
    let list = s.feature_override_conflicts(&layer)?;
    let summary = format!("{} held-back feature override(s)", list.conflicts.len());
    Ok(Reply::value(result_json(&list)?, summary))
}

fn refused(path: &str, message: &str) -> SessionError {
    SessionError::Validation(vec![ValidationProblem {
        path: path.into(),
        code: "range".into(),
        message: message.into(),
    }])
}

fn resolve(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let layer = a.layer_id("layer_id")?;
    let key = a.str("key")?;
    let frame = a.opt_str("frame_id")?;
    let action = a.str("action")?;
    let to = a.opt_str("to")?;
    let resolution = match (action.as_str(), to) {
        ("keep", None) => FeatureOverrideResolution::Keep,
        ("reset", None) => FeatureOverrideResolution::Reset,
        ("relink", Some(to)) => FeatureOverrideResolution::Relink { to },
        ("relink", None) => return Err(refused("/to", "relink needs the key to relink to")),
        ("keep" | "reset", Some(_)) => {
            return Err(refused("/to", "only relink takes a key to relink to"));
        }
        _ => return Err(refused("/action", "action is keep, relink or reset")),
    };
    let edit = s.feature_override_resolve_for(
        &layer,
        &key,
        frame.as_deref(),
        resolution,
        EditIntent::Capability,
    )?;
    let summary = match (edit.changed, &edit.relinked_to) {
        (false, _) => format!("Feature “{key}” already kept"),
        (true, Some(to)) => format!("Feature “{key}” relinked to “{to}”"),
        (true, None) => format!("Feature “{key}”: {}", edit.action),
    };
    Ok(Reply::value(result_json(&edit)?, summary))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("feature.override_conflict.list", conflicts),
    ("feature.override_conflict.set_resolution", resolve),
];
