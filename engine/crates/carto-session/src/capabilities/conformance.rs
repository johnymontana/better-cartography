//! Conformance scaffolding (#43): what a domain adapter's tests call to
//! show that a row's path through `invoke` does what the direct `Session`
//! call does. #326, #327 and #328 register their rows' tests here; a row is
//! `implemented` only with such tests named in its `tests`.

use std::collections::BTreeSet;

use serde_json::Value;

use super::registry::{Registry, handlers};
use super::{Availability, Kind, fake, manifest};
use crate::Session;
use crate::invoke::{InvokeRequest, Outcome};

fn run(session: &mut Session, id: &str, args: Value) -> (Outcome, Option<Vec<String>>) {
    let request = InvokeRequest::new(id, args);
    let (mut outcome, mut read) = session.dispatch(request.clone(), Registry::with_fakes());
    // A row the policy stages (#322) runs once the user approves it.
    if let Outcome::NeedsApproval { approval_id, .. } = &outcome {
        session
            .grant_approval(approval_id)
            .expect("the staged call is granted");
        let approved = InvokeRequest {
            approval_id: Some(approval_id.clone()),
            ..request
        };
        (outcome, read) = session.dispatch(approved, Registry::with_fakes());
    }
    let read = read.map(|a| a.names_read().map(str::to_string).collect());
    (outcome, read)
}

/// `session.invoke(request)` as the user approving whatever the policy
/// stages (#322): a `needs_approval` outcome is granted and the call is
/// made again with its `approval_id`, as the host's approval sheet does.
/// For the tests of rows whose effect the policy stages (a settings change
/// or a file overwrite), so they test the handler behind the gate.
pub(crate) fn invoke_approved(session: &mut Session, request: InvokeRequest) -> Outcome {
    let outcome = session.invoke(request.clone());
    let Outcome::NeedsApproval { approval_id, .. } = outcome else {
        return outcome;
    };
    session
        .grant_approval(&approval_id)
        .expect("the staged call is granted");
    session.invoke(InvokeRequest {
        approval_id: Some(approval_id),
        ..request
    })
}

/// A session with one imported square layer (revision 1), the directory
/// holding its source, and the layer's id.
pub(crate) fn session_with_layer() -> (Session, tempfile::TempDir, String) {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let path = dir.path().join("square.geojson");
    std::fs::write(
        &path,
        r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"name":"a"},
        "geometry":{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,1],[0,0]]]}}]}"#,
    )
    .expect("the square is written");
    let mut s = Session::new("Conformance");
    let layer = s.import_vector(&path, None).expect("the square imports").id;
    s.take_change_events();
    (s, dir, layer)
}

/// Runs inspection `id` through `invoke` and asserts a `success` whose
/// result is `direct` (what the `Session` call returns, as
/// `registry::result_json` serializes it), at the revision the session had,
/// which the call leaves unchanged.
pub(crate) fn assert_inspect_matches(session: &mut Session, id: &str, args: Value, direct: Value) {
    let row = (Registry::with_fakes().row)(id).unwrap_or_else(|| panic!("no row {id}"));
    assert_eq!(row.kind, Kind::Inspect, "{id} is not an inspection");
    let before = session.revision();
    let (outcome, _) = run(session, id, args);
    match outcome {
        Outcome::Success {
            revision, result, ..
        } => {
            assert_eq!(result, direct, "{id}: invoke and the direct call differ");
            assert_eq!(revision, before, "{id}: reports another revision");
        }
        other => panic!("{id}: {}", other.to_json()),
    }
    assert_eq!(session.revision(), before, "{id}: an inspection committed");
    assert!(
        session.take_change_events().is_empty(),
        "{id}: an inspection emitted change events"
    );
}

/// Runs `id` with `full_args` (every declared argument given) and asserts
/// that its handler read each declared argument: a parameter the handler
/// ignores would be accepted and silently dropped.
pub(crate) fn assert_reads_every_argument(session: &mut Session, id: &str, full_args: Value) {
    let row = (Registry::with_fakes().row)(id).unwrap_or_else(|| panic!("no row {id}"));
    let given: BTreeSet<&str> = full_args
        .as_object()
        .map(|m| m.keys().map(String::as_str).collect())
        .unwrap_or_default();
    for p in row.arguments {
        assert!(given.contains(p.name), "{id}: {} not given", p.name);
    }
    let (outcome, read) = run(session, id, full_args.clone());
    let Some(read) = read else {
        panic!("{id}: no handler ran: {}", outcome.to_json());
    };
    let unread: Vec<&str> = row
        .arguments
        .iter()
        .map(|p| p.name)
        .filter(|name| !read.iter().any(|r| r == name))
        .collect();
    assert!(
        unread.is_empty(),
        "{id}: the handler never reads {unread:?} (outcome {})",
        outcome.to_json()
    );
}

/// Every `implemented` row has a handler, and every handler a row that is
/// `implemented` (fakes included).
pub(crate) fn assert_implemented_rows_have_handlers() {
    let rows: Vec<_> = manifest().iter().chain(fake::ROWS.iter()).collect();
    let ids: BTreeSet<&str> = handlers().iter().map(|(id, _)| *id).collect();
    let mut problems = Vec::new();
    for row in &rows {
        let implemented = row.availability == Availability::Implemented;
        match (implemented, ids.contains(row.id)) {
            (true, false) => problems.push(format!("{}: implemented without a handler", row.id)),
            (false, true) => problems.push(format!(
                "{}: a handler for a row that is not implemented",
                row.id
            )),
            _ => {}
        }
    }
    for id in &ids {
        if !rows.iter().any(|r| r.id == *id) {
            problems.push(format!("{id}: a handler without a row"));
        }
    }
    assert!(problems.is_empty(), "{problems:?}");
}
