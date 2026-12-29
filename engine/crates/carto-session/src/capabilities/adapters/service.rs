//! `catalog.service_url.describe` (#349): describe a service inline and keep
//! its descriptors in the session. The policy has asked first (the row's
//! `network` prerequisite); the URL schema has refused anything but
//! `http(s)://`. `catalog.service_licence.set` is host-only and has no
//! handler: the assistant never records a licence.

use super::super::registry::{Arguments, Handler, Reply, result_json};
use crate::{Session, SessionError};

fn describe(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let url = a.str("url")?;
    let description = s.catalog_describe_service(&url)?;
    let summary = format!(
        "{} {} at {}: {} dataset(s), each blocked by licence to check until the user records \
         the licence; {} not supported",
        description.kind.title(),
        description.version,
        description.service_url,
        description.datasets.len(),
        description.unsupported.len()
    );
    Ok(Reply::value(result_json(&description)?, summary))
}

fn directory(_s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let query = a.get("query")?;
    let offset = a.opt::<u32>("offset")?.unwrap_or(0);
    let result = crate::catalog_directory::lookup(&query, offset, false)?;
    let n: usize = result.pages.iter().map(|p| p.records.len()).sum();
    Ok(Reply::value(
        result_json(&result)?,
        format!(
            "{n} cached results. Review the portals and search terms in Catalog before going online."
        ),
    ))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("catalog.service_url.describe", describe),
    ("catalog.directory.query", directory),
];

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::capabilities::conformance::{assert_inspect_matches, assert_reads_every_argument};
    use crate::capabilities::registry::result_json;
    use crate::capabilities::{Prerequisite, find};
    use crate::catalog_service::tests::serve_wfs;
    use crate::invoke::{InvokeRequest, Outcome};
    use crate::policy::{Rule, rule_for};
    use crate::{ServiceDescription, Session};
    use carto_testkit::catalog::server::FaultServer;

    const DESCRIBE: &str = "catalog.service_url.describe";

    /// The row through invoke, once approved, is the direct call; its
    /// descriptors land in the session's catalog, not the document.
    #[test]
    fn catalog_service_url_describe_matches_session_after_approval() {
        let server = FaultServer::start();
        let base = serve_wfs(&server, "ogc/wfs-capabilities.xml");
        let direct: ServiceDescription = Session::new("Direct")
            .catalog_describe_service(&base)
            .unwrap();
        let mut s = Session::new("Invoke");
        assert_inspect_matches(
            &mut s,
            DESCRIBE,
            json!({"url": base}),
            result_json(&direct).unwrap(),
        );
        assert!(s.catalog().describe(&direct.datasets[0].id).is_some());
        assert!(!s.can_undo());
        assert_reads_every_argument(&mut s, DESCRIBE, json!({"url": base}));
    }

    /// Unapproved, it is staged with the URL as its destination and sends
    /// nothing; a non-http URL is refused by the schema.
    #[test]
    fn catalog_service_url_describe_unapproved_makes_no_request() {
        let server = FaultServer::start();
        let base = serve_wfs(&server, "ogc/wfs-capabilities.xml");
        let row = find(DESCRIBE).unwrap();
        assert!(row.prerequisites.contains(&Prerequisite::Network));
        assert_eq!(
            rule_for(row),
            Rule::Approve {
                reason_code: "policy.download"
            }
        );
        let mut s = Session::new("Unapproved");
        let request = InvokeRequest::new(DESCRIBE, json!({"url": base}));
        match s.invoke(request.clone()) {
            Outcome::NeedsApproval { scope, .. } => assert_eq!(scope, DESCRIBE),
            other => panic!("not staged: {}", other.to_json()),
        }
        match s.policy_check(&request) {
            Ok(crate::policy::Decision::NeedsApproval { destination, .. }) => {
                assert_eq!(destination.as_deref(), Some(base.as_str()));
            }
            other => panic!("{other:?}"),
        }
        assert!(server.requests().is_empty());
        let refused = s.invoke(InvokeRequest::new(
            DESCRIBE,
            json!({"url": "file:///etc/passwd"}),
        ));
        assert!(
            matches!(refused, Outcome::ValidationError { .. }),
            "{}",
            refused.to_json()
        );
        assert!(server.requests().is_empty());
    }

    /// The assistant cannot record a licence: the row is host-only.
    #[test]
    fn catalog_service_licence_set_is_host_only() {
        let row = find("catalog.service_licence.set").unwrap();
        assert!(row.prerequisites.contains(&Prerequisite::UserConsent));
        let mut s = Session::new("Licence");
        let outcome = s.invoke(InvokeRequest::new(
            "catalog.service_licence.set",
            json!({"dataset_id": "wfs.x-00000000", "name": "CC0", "attribution": "x"}),
        ));
        match outcome {
            Outcome::Unavailable { state, .. } => assert_eq!(state, "host-only"),
            other => panic!("{}", other.to_json()),
        }
    }

    #[test]
    fn intake_is_host_only_and_sends_nothing_from_assistant() {
        let server = FaultServer::start();
        let id = "catalog.service_url.list";
        let row = find(id).unwrap();
        assert!(row.prerequisites.contains(&Prerequisite::Network));
        assert!(row.prerequisites.contains(&Prerequisite::UserConsent));
        let mut s = Session::new("Handoff");
        let outcome = s.invoke(InvokeRequest::new(id, json!({"url":server.url("/ogc")})));
        assert!(matches!(outcome,Outcome::Unavailable { ref state, .. } if state=="host-only"));
        assert!(server.requests().is_empty());
        assert!(!s.can_undo());
    }

    #[test]
    fn directory_lookup_is_offline_and_contact_is_host_only() {
        let _offline = carto_data::http::NetworkDenied::enter();
        let mut s = Session::new("Public metadata");
        let args = json!({"query":{"terms":"trails","portals":["arcgis"]},"offset":0});
        let query = serde_json::from_value(args["query"].clone()).unwrap();
        let expected = crate::catalog_directory::lookup(&query, 0, false).unwrap();
        let id = "catalog.directory.query";
        assert_inspect_matches(&mut s, id, args.clone(), result_json(&expected).unwrap());
        assert_eq!(rule_for(find(id).unwrap()), Rule::Allow);
        assert!(
            matches!(s.invoke(InvokeRequest::new("catalog.directory.list",args)),Outcome::Unavailable{ref state,..} if state=="host-only")
        );
        assert!(!s.can_undo());
    }
}
