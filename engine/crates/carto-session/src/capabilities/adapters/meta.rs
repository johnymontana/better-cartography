//! `capability.*`: discovery of the registry, and `capability.registry.run`,
//! which dispatches another row through the same `invoke` path.

use serde_json::json;

use crate::capabilities::registry::{self, Arguments, Handler, Reply};
use crate::invoke::{InvokeRequest, Outcome};
use crate::{Session, SessionError};

fn list(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let domain = args.opt_str("domain")?;
    let mut doc = registry::listing(domain.as_deref(), None);
    if let Some(control) = s.active_agent_run()
        && let Some(operations) = doc["operations"].as_array_mut()
    {
        operations.retain(|operation| {
            operation["id"]
                .as_str()
                .is_some_and(|id| control.allows_capability(id))
        });
    }
    let n = doc["operations"].as_array().map_or(0, Vec::len);
    Ok(Reply::value(doc, format!("{n} operation(s)")))
}

fn describe(_: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let id = args.str("id")?;
    Ok(match registry::describe(&id) {
        Some(description) => Reply::value(description, format!("Operation {id}")),
        None => Reply::Outcome(Outcome::problem(
            "/id",
            "unknown_operation",
            format!("no operation has the id {id:?}"),
        )),
    })
}

/// One level only: `run` never runs `run`, so a call cannot hide behind
/// nested dispatches.
///
/// The inner call is a full `invoke` of the target row: validated, gated
/// and revision-checked as that row. Two revision checks may apply, both
/// against the same revision (`run` commits nothing before it dispatches):
/// the outer request's `expected_revision`, checked before `run` is
/// entered, and the `expected_revision` argument, checked by the inner
/// dispatch. Either one stale is `stale_revision`. The outer request's
/// `idempotency_key` is the inner call's, so a job started through `run`
/// keeps the caller's retry key (#497, #324).
pub(crate) fn prepare_registry_target(args: &mut Arguments) -> Result<InvokeRequest, Outcome> {
    let id = args
        .str("id")
        .map_err(|error| registry::decode_outcome(args, error))?;
    let arguments = args.json("arguments").unwrap_or_else(|| json!({}));
    let expected_revision = args
        .opt_u64("expected_revision")
        .map_err(|error| registry::decode_outcome(args, error))?;
    if id == "capability.registry.run" {
        return Err(Outcome::problem(
            "/id",
            "not_dispatchable",
            "capability.registry.run dispatches other operations, not itself",
        ));
    }
    let request = InvokeRequest {
        expected_revision,
        idempotency_key: args.idempotency_key().map(str::to_string),
        approval_id: args.approval_id().map(str::to_string),
        ..InvokeRequest::new(id, arguments)
    };
    Ok(request)
}
fn run(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let request = match prepare_registry_target(args) {
        Ok(request) => request,
        Err(outcome) => return Ok(Reply::Outcome(outcome)),
    };
    Ok(Reply::Transport(
        s.dispatch_transport(request, args.registry).0,
    ))
}

fn engine(_: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    let version = env!("CARGO_PKG_VERSION");
    Ok(Reply::value(version, format!("Engine {version}")))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("capability.engine.describe", engine),
    ("capability.registry.describe", describe),
    ("capability.registry.list", list),
    ("capability.registry.run", run),
];

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::Session;
    use crate::capabilities::conformance::{self, assert_inspect_matches};
    use crate::capabilities::registry;
    use crate::capabilities::{self, Availability};
    use crate::invoke::{InvokeRequest, Outcome};

    #[test]
    fn capability_registry_list_and_describe_match_manifest() {
        let mut s = Session::new("Registry");
        assert_inspect_matches(
            &mut s,
            "capability.registry.list",
            json!({}),
            capabilities::to_json(),
        );
        let terrain = registry::listing(Some("terrain"), None);
        let ops = terrain["operations"].as_array().unwrap();
        assert!(!ops.is_empty());
        assert!(ops.iter().all(|op| op["domain"] == "terrain"));
        assert_inspect_matches(
            &mut s,
            "capability.registry.list",
            json!({"domain": "terrain"}),
            terrain,
        );
        conformance::assert_reads_every_argument(
            &mut s,
            "capability.registry.list",
            json!({"domain": "layer"}),
        );
        // Every domain the manifest uses is a value of the filter.
        let row = capabilities::find("capability.registry.list").unwrap();
        let capabilities::ValueType::Enum { values } = row.arguments[0].value else {
            panic!("domain is an enum");
        };
        for op in capabilities::manifest() {
            assert!(values.contains(&op.domain.name()), "{}", op.id);
        }
        // The state filter of `carto capability list`.
        let implemented = registry::listing(None, Some("implemented"));
        let ids: Vec<&str> = implemented["operations"]
            .as_array()
            .unwrap()
            .iter()
            .map(|op| op["id"].as_str().unwrap())
            .collect();
        let expected: Vec<&str> = capabilities::manifest()
            .iter()
            .filter(|r| r.availability == Availability::Implemented)
            .map(|r| r.id)
            .collect();
        assert_eq!(ids, expected);

        // describe: the row as capabilities.json holds it, with its schema.
        let opacity = capabilities::find("layer.opacity.set").unwrap();
        let direct = json!({
            "capability": serde_json::to_value(opacity).unwrap(),
            "argument_schema": registry::argument_schema(opacity),
        });
        assert_eq!(
            registry::describe("layer.opacity.set"),
            Some(direct.clone())
        );
        let args = json!({"id": "layer.opacity.set"});
        assert_inspect_matches(&mut s, "capability.registry.describe", args.clone(), direct);
        conformance::assert_reads_every_argument(&mut s, "capability.registry.describe", args);
        let Outcome::ValidationError { errors } = s.invoke(InvokeRequest::new(
            "capability.registry.describe",
            json!({"id": "layer.opacity.sett"}),
        )) else {
            panic!("an unknown id was described");
        };
        assert_eq!(
            (errors[0].path.as_str(), errors[0].code.as_str()),
            ("/id", "unknown_operation")
        );
        conformance::assert_reads_every_argument(
            &mut s,
            "capability.registry.run",
            json!({"id": "document.revision.get", "arguments": {}, "expected_revision": 0}),
        );
    }

    #[test]
    fn capability_engine_describe_reports_the_version() {
        let mut s = Session::new("Version");
        let direct = json!(env!("CARGO_PKG_VERSION"));
        assert!(!direct.as_str().unwrap().is_empty());
        assert_inspect_matches(&mut s, "capability.engine.describe", json!({}), direct);
        conformance::assert_reads_every_argument(&mut s, "capability.engine.describe", json!({}));
    }
}
