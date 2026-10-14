//! `layer.*` inspections, and `layer.lock.set` (#322), a protection change
//! the policy stages for the user's approval.

use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{Session, SessionError};

fn tree(s: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    let layers = s.list_layers();
    let summary = format!("{} layer(s)", layers.len());
    Ok(Reply::value(result_json(&layers)?, summary))
}

/// Whether anything changed; `invoke` reports `unchanged` when not.
fn lock(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let id = args.layer_id("layer_id")?;
    let locked = args.bool("locked")?;
    let changed = s.set_layer_locked(&id, locked)?;
    let summary = if locked {
        "Layer locked"
    } else {
        "Layer unlocked"
    };
    Ok(Reply::value(changed, summary))
}

pub(super) const HANDLERS: &[(&str, Handler)] =
    &[("layer.lock.set", lock), ("layer.tree.list", tree)];

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::capabilities::conformance::{self, assert_inspect_matches};
    use crate::capabilities::registry::result_json;
    use crate::capabilities::{Effect, find};
    use crate::invoke::{InvokeRequest, Outcome};
    use crate::policy::{Decision, ScopeGrant};

    #[test]
    fn layer_tree_list_matches_session() {
        let (mut s, _dir, layer) = conformance::session_with_layer();
        s.set_layer_opacity(&layer, 0.6).unwrap();
        let group = s
            .group_layers(std::slice::from_ref(&layer), "Group")
            .unwrap()
            .id;
        s.take_change_events();
        let direct = result_json(&s.list_layers()).unwrap();
        // Ids, not names, and the tree's structure.
        assert_eq!(direct[0]["id"], group);
        assert_eq!(direct[1]["id"], layer);
        assert_eq!(direct[1]["parent_id"], group);
        assert_eq!(direct[1]["depth"], 1);
        assert_eq!(direct[1]["opacity"], 0.6);
        assert_inspect_matches(&mut s, "layer.tree.list", json!({}), direct);
        conformance::assert_reads_every_argument(&mut s, "layer.tree.list", json!({}));
    }

    /// Locking through `invoke` is what `Session::set_layer_locked` does,
    /// once the user approved it: one undo step, `unchanged` when already
    /// so, and every argument read.
    #[test]
    fn layer_lock_set_matches_session_once_approved() {
        let (mut s, _dir, layer) = conformance::session_with_layer();
        let (mut direct, _dir2, other) = conformance::session_with_layer();
        let args = json!({"layer_id": layer, "locked": true});
        let request = InvokeRequest::new("layer.lock.set", args.clone());
        let Ok(Decision::NeedsApproval { approval_id, .. }) = s.policy_check(&request) else {
            panic!("a lock change was not staged");
        };
        s.grant_approval(&approval_id).unwrap();
        let approved = InvokeRequest {
            approval_id: Some(approval_id),
            ..request
        };
        let outcome = s.invoke(approved);
        assert_eq!(
            outcome,
            Outcome::Success {
                revision: 2,
                result: json!(true),
                summary: "Layer locked".into()
            }
        );
        assert!(direct.set_layer_locked(&other, true).unwrap());
        assert_eq!(s.list_layers()[0].locked, direct.list_layers()[0].locked);
        assert_eq!(s.take_change_events().len(), 1);
        s.undo().unwrap();
        assert!(!s.list_layers()[0].locked, "one undo step");
        s.redo().unwrap();
        // Already locked: `unchanged`, under a scope grant this time.
        s.grant_scope(ScopeGrant {
            operations: vec!["layer.lock.set".into()],
            targets: vec![layer.clone()],
            effects: vec![Effect::ReversibleEdit],
            max_bytes: None,
            revision: s.revision(),
        });
        let revision = s.revision();
        assert_eq!(
            s.invoke(InvokeRequest::new("layer.lock.set", args.clone())),
            Outcome::Unchanged { revision }
        );
        conformance::assert_reads_every_argument(&mut s, "layer.lock.set", args);
        assert!(find("layer.lock.set").is_some());
    }
}
