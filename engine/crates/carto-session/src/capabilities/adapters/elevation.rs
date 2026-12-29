//! `catalog.elevation_products.query` (#354): search The National Map
//! inline and keep the selection in the session's catalog. The policy has
//! asked first (the row's `network` prerequisite).

use carto_catalog::AreaKind;

use super::super::registry::{Arguments, Handler, Reply, result_json};
use super::catalog::area_kind;
use crate::{ElevationProductQuery, Session, SessionError};

fn query(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let dataset_id = a.str("dataset_id")?;
    let area = a.str("area")?;
    let area = area_kind(a, Some(area))?.unwrap_or(AreaKind::MapExtent);
    let accept: Vec<String> = a.opt("accept")?.unwrap_or_default();
    let search = s.catalog_query_elevation_products(ElevationProductQuery {
        dataset_id,
        project_id: a.opt("project_id")?,
        utm_zone: a.opt("utm_zone")?,
        area,
        accept,
    })?;
    let selected = search.candidates.iter().filter(|c| c.selected).count();
    let blocking: Vec<&str> = search
        .conflicts
        .iter()
        .filter(|c| c.blocking && !c.accepted)
        .map(|c| c.code.as_str())
        .collect();
    let summary = format!(
        "{} product(s) in The National Map for {}: {selected} selected, {} superseded, {} \
         excluded; {}",
        search.total,
        search.dataset_id,
        search
            .candidates
            .iter()
            .filter(|c| c.superseded_by.is_some())
            .count(),
        search.excluded.len(),
        if search.stored {
            "the selection is the dataset's release now; preview the plan".to_string()
        } else if search.dataset_id == carto_catalog::SEAMLESS_1M {
            carto_catalog::S1M_ALTERNATIVES.into()
        } else if search.coarser_alternative.is_some() {
            format!(
                "{} survey choices. Ask for a project and UTM zone, then preview. Coarser coverage requires a separate search for usgs.3dep-13as.",
                search.surveys.len()
            )
        } else if !blocking.is_empty() {
            format!("nothing stored until {} is accepted", blocking.join(", "))
        } else {
            "nothing to add".to_string()
        }
    );
    Ok(Reply::value(result_json(&search)?, summary))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[("catalog.elevation_products.query", query)];

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::capabilities::conformance::{assert_inspect_matches, assert_reads_every_argument};
    use crate::capabilities::registry::result_json;
    use crate::capabilities::{Prerequisite, find};
    use crate::invoke::{InvokeRequest, Outcome};
    use crate::policy::{Rule, rule_for};
    use crate::tnm::tests::{one_arc_second_server, session_over};
    use crate::{AreaKind, ElevationProductQuery};

    const QUERY: &str = "catalog.elevation_products.query";

    /// The row through invoke, once approved, is the direct call; the
    /// selection lands in the session's catalog, not the document.
    #[test]
    fn catalog_elevation_products_query_matches_session_after_approval() {
        let server = one_arc_second_server();
        let mut direct_session = session_over(&server);
        let direct = direct_session
            .catalog_query_elevation_products(ElevationProductQuery {
                project_id: None,
                utm_zone: None,
                dataset_id: "usgs.3dep-1as".into(),
                area: AreaKind::MapExtent,
                accept: vec!["metadata_missing".into()],
            })
            .unwrap();
        assert!(direct.stored);
        let mut s = session_over(&server);
        let undo = s.undo_label().map(str::to_owned);
        assert_inspect_matches(
            &mut s,
            QUERY,
            json!({"dataset_id": "usgs.3dep-1as", "area": "map_extent",
                   "accept": ["metadata_missing"]}),
            result_json(&direct).unwrap(),
        );
        assert_eq!(s.undo_label().map(str::to_owned), undo);
        let release = &s.catalog().describe("usgs.3dep-1as").unwrap().release;
        assert_eq!(release, &direct.selection.unwrap().release);
        let extent = s.view_extent();
        assert_reads_every_argument(
            &mut s,
            QUERY,
            json!({"dataset_id": "usgs.3dep-1as", "area": "current_view",
                   "view_extent": extent, "accept": [], "project_id": "Survey", "utm_zone": 13}),
        );
    }

    /// Unapproved, it is staged (policy.download) and sends nothing; an
    /// unknown accept code is refused by the schema.
    #[test]
    fn catalog_elevation_products_query_unapproved_makes_no_request() {
        let server = one_arc_second_server();
        let row = find(QUERY).unwrap();
        assert!(row.prerequisites.contains(&Prerequisite::Network));
        assert_eq!(
            rule_for(row),
            Rule::Approve {
                reason_code: "policy.download"
            }
        );
        let mut s = session_over(&server);
        let request = InvokeRequest::new(
            QUERY,
            json!({"dataset_id": "usgs.3dep-1as", "area": "map_extent"}),
        );
        match s.invoke(request) {
            Outcome::NeedsApproval { scope, .. } => assert_eq!(scope, QUERY),
            other => panic!("not staged: {}", other.to_json()),
        }
        let refused = s.invoke(InvokeRequest::new(
            QUERY,
            json!({"dataset_id": "usgs.3dep-1as", "area": "map_extent",
                   "accept": ["mixed_projects"]}),
        ));
        assert!(
            matches!(refused, Outcome::ValidationError { .. }),
            "{}",
            refused.to_json()
        );
        assert!(server.requests().is_empty());
    }

    #[test]
    fn boulder_choices_require_approval_and_hide_query_credentials() {
        use crate::tnm::tests::{route, session_at};
        use carto_testkit::catalog::{
            server::{FaultServer, Resource},
            usgs_project as fx,
        };
        let server = FaultServer::start();
        let path = route(&server, "3dep-1m", fx::NEAR, 0);
        fx::serve(&server, &path, false, false);
        let mut page = fx::products(&server);
        for item in page["items"].as_array_mut().unwrap() {
            for key in ["downloadURL", "metaUrl"] {
                item[key] =
                    format!("{}?token=never-in-history", item[key].as_str().unwrap()).into();
            }
        }
        server.set_resource(
            &path,
            Resource::new(
                serde_json::to_vec(&page).unwrap(),
                r#""tnm""#,
                "application/json",
            ),
        );
        let mut s = session_at(&server, fx::NEAR);
        let request =
            InvokeRequest::new(QUERY, json!({"dataset_id":fx::DATASET,"area":"map_extent"}));
        assert!(matches!(
            s.invoke(request.clone()),
            Outcome::NeedsApproval { .. }
        ));
        assert!(server.requests().is_empty());
        let outcome = crate::capabilities::conformance::invoke_approved(&mut s, request);
        let text = outcome.to_json();
        assert!(!text.contains("never-in-history"));
        assert!(
            text.contains(fx::PROJECT) && text.contains(fx::OTHER) && text.contains("NAVD88"),
            "{text}"
        );
        assert!(s.list_layers().is_empty());
    }

    #[test]
    fn s1m_footprints_require_approval_and_strip_urls() {
        use crate::tnm::tests::{route, session_at};
        use carto_testkit::catalog::{
            server::{FaultServer, Resource},
            usgs_seamless as fx,
        };
        let server = FaultServer::start();
        let path = route(&server, "3dep-s1m", fx::AREA, 0);
        fx::serve(&server, &path, true);
        let page =
            fx::json(&server, "products.json").replace(".tif", ".tif?token=never-in-history");
        server.set_resource(
            &path,
            Resource::new(page.into_bytes(), r#""tnm""#, "application/json"),
        );
        let mut s = session_at(&server, fx::AREA);
        let request =
            InvokeRequest::new(QUERY, json!({"dataset_id":fx::DATASET,"area":"map_extent"}));
        assert!(matches!(
            s.invoke(request.clone()),
            Outcome::NeedsApproval { .. }
        ));
        assert!(server.requests().is_empty());
        let outcome = crate::capabilities::conformance::invoke_approved(&mut s, request);
        let text = outcome.to_json();
        assert!(!text.contains("never-in-history"));
        for label in [
            "seamless_evidence",
            "survey (lidar)",
            "blend",
            "coarser backfill",
            "interpolated fill",
            "unknown",
            "EPSG:6350",
        ] {
            assert!(text.contains(label), "{text}");
        }
        assert!(s.list_layers().is_empty());
    }
}
