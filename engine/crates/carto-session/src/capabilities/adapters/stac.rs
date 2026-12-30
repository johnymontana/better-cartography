//! `catalog.stac.query` (#347): search a STAC dataset's scenes inline and
//! keep the result in the session. The policy has asked first (the row's
//! `network` prerequisite).

use carto_catalog::{AreaKind, SceneSearchRequest};

use super::super::registry::{Arguments, Handler, Reply, result_json};
use crate::invoke::Outcome;
use crate::{Session, SessionError};

fn query(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let dataset_id = a.str("dataset_id")?;
    let area = a.str("area")?;
    let area = super::catalog::area_kind(a, Some(area))?.unwrap_or(AreaKind::MapExtent);
    let datetime = a.opt_str("datetime")?;
    let max_cloud: Option<f64> = a.opt("max_cloud")?;
    let limit = a
        .opt_u64("limit")?
        .map(|n| u32::try_from(n).unwrap_or(u32::MAX));
    if s.catalog().describe(&dataset_id).is_none() {
        return Ok(Reply::Outcome(Outcome::problem(
            "/dataset_id",
            "missing_target",
            format!("no catalog dataset {dataset_id}; describe its STAC service first"),
        )));
    }
    let search = s.catalog_stac_search(SceneSearchRequest {
        dataset_id,
        area,
        datetime,
        max_cloud,
        limit,
    })?;
    let usable = search
        .candidates
        .iter()
        .filter(|c| c.problem.is_none())
        .count();
    let summary = format!(
        "{} scene(s) found ({} usable for a composite){}; nothing was added",
        search.candidates.len(),
        usable,
        search
            .truncated
            .as_deref()
            .map(|t| format!(", truncated: {t}"))
            .unwrap_or_default()
    );
    Ok(Reply::value(result_json(&search)?, summary))
}

fn evidence(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let page = s.catalog_scene_evidence_for(
        a.opt::<u32>("offset")?.unwrap_or(0),
        a.opt::<bool>("landsat")?.unwrap_or(false),
    );
    Ok(Reply::value(result_json(&page)?, page.guidance.clone()))
}

fn aerial(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let survey = s.catalog_naip(
        &a.str("dataset_id")?,
        a.opt::<bool>("rendered")?.unwrap_or(false),
        a.opt::<bool>("nir")?.unwrap_or(false),
    )?;
    Ok(Reply::value(result_json(&survey)?, survey.cost.clone()))
}

fn cover(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.opt_str("dataset_id")?;
    let compare = a.opt_str("compare_with")?;
    let result = s.catalog_land_cover(
        id.as_deref().unwrap_or("worldcover.map-2021-v200"),
        compare.as_deref(),
    )?;
    Ok(Reply::value(result_json(&result)?, result.guidance.clone()))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("catalog.aerial.get", aerial),
    ("catalog.legend.get", cover),
    ("catalog.stac.query", query),
    ("catalog.scene.get", evidence),
];

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::capabilities::conformance::{assert_inspect_matches, assert_reads_every_argument};
    use crate::capabilities::registry::result_json;
    use crate::capabilities::{Prerequisite, find};
    use crate::invoke::{InvokeRequest, Outcome};
    use crate::policy::{Rule, rule_for};
    use crate::stac::tests::{AREA, serve_api};
    use crate::{Bbox, Session};
    use carto_testkit::catalog::server::FaultServer;

    const QUERY: &str = "catalog.stac.query";
    #[test]
    fn naip_offline_inspection_matches_host() {
        let _offline = carto_data::http::NetworkDenied::enter();
        let mut s = Session::new("NAIP");
        let id = "naip.co-2023-30cm";
        let result = s.catalog_naip(id, false, true).unwrap();
        let args = json!({"dataset_id":id,"rendered":false,"nir":true});
        assert_inspect_matches(
            &mut s,
            "catalog.aerial.get",
            args.clone(),
            result_json(&result).unwrap(),
        );
        assert_reads_every_argument(&mut s, "catalog.aerial.get", args);
        assert_eq!(rule_for(find("catalog.aerial.get").unwrap()), Rule::Allow);
        assert!(s.catalog_naip(id, true, true).is_err());
    }

    fn session(base: &str) -> (Session, String) {
        let mut s = Session::new("STAC");
        s.set_crs("EPSG:4326").unwrap();
        s.set_view_extent(Bbox::new(AREA[0], AREA[1], AREA[2], AREA[3]))
            .unwrap();
        let d = s.catalog_describe_service(base).unwrap();
        s.take_change_events();
        (s, d.datasets[0].id.clone())
    }

    #[test]
    fn catalog_legend_checks_methods_offline() {
        let _offline = carto_data::http::NetworkDenied::enter();
        let mut s = Session::new("Forest");
        let other = "worldcover.map-2020-v100";
        let result = s
            .catalog_land_cover("worldcover.map-2021-v200", Some(other))
            .unwrap();
        assert_eq!(result.comparable, Some(false));
        assert_inspect_matches(
            &mut s,
            "catalog.legend.get",
            json!({"compare_with":other}),
            result_json(&result).unwrap(),
        );
        // Reverse the editions to catch a handler that always chooses the default.
        let current = "worldcover.map-2021-v200";
        let explicit = json!({"dataset_id": other, "compare_with": current});
        let reversed = s.catalog_land_cover(other, Some(current)).unwrap();
        assert_inspect_matches(
            &mut s,
            "catalog.legend.get",
            explicit.clone(),
            result_json(&reversed).unwrap(),
        );
        assert_reads_every_argument(&mut s, "catalog.legend.get", explicit);
        assert_eq!(rule_for(find("catalog.legend.get").unwrap()), Rule::Allow);
        assert!(
            s.catalog_land_cover("https://example.invalid/path", None)
                .is_err()
        );
    }

    /// The row through invoke, once approved, is the direct call.
    #[test]
    fn catalog_scene_cached_evidence_is_offline_and_pixel_reads_are_host_only() {
        let _offline = carto_data::http::NetworkDenied::enter();
        let mut s = Session::new("July");
        let expected = s.catalog_scene_evidence(0);
        assert!(expected.scenes.is_empty() && expected.incomplete);
        assert_inspect_matches(
            &mut s,
            "catalog.scene.get",
            json!({"offset":0}),
            result_json(&expected).unwrap(),
        );
        let paid = s.catalog_scene_evidence_for(0, true);
        assert!(paid.scenes.is_empty() && paid.guidance.contains("No Landsat AWS credential"));
        assert!(paid.guidance.contains(carto_catalog::LANDSAT_HOST));
        let args = json!({"offset":0,"landsat":true});
        assert_inspect_matches(
            &mut s,
            "catalog.scene.get",
            args.clone(),
            result_json(&paid).unwrap(),
        );
        assert_reads_every_argument(&mut s, "catalog.scene.get", args);
        assert_eq!(rule_for(find("catalog.scene.get").unwrap()), Rule::Allow);
        assert!(
            matches!(s.invoke(InvokeRequest::new("catalog.acquisition.run_paid",json!({}))),Outcome::Unavailable{ref state,..} if state=="host-only")
        );
        assert!(
            matches!(s.invoke(InvokeRequest::new("catalog.scene.preview",json!({}))),Outcome::Unavailable{ref state,..} if state=="host-only")
        );
    }

    #[test]
    fn catalog_stac_query_matches_session_after_approval() {
        let server = FaultServer::start();
        let base = serve_api(&server);
        let datetime = "2026-07-01T00:00:00Z/..";
        server.set_resource(
            &crate::stac::tests::search_route(&server, AREA, Some(datetime)),
            carto_testkit::catalog::server::Resource::new(
                crate::stac::tests::doc(&server, "stac/api/search-page-2.json"),
                "\"p\"",
                "application/json",
            ),
        );
        let (mut direct, id) = session(&base);
        let expected = direct
            .catalog_stac_search(carto_catalog::SceneSearchRequest {
                dataset_id: id.clone(),
                area: carto_catalog::AreaKind::MapExtent,
                datetime: Some("2026-07-01T00:00:00Z/..".into()),
                max_cloud: Some(50.0),
                limit: Some(100),
            })
            .unwrap();
        let (mut s, _) = session(&base);
        let mut value = result_json(&expected).unwrap();
        // The date the search ran on is today's for both.
        value["searched_on"] = json!(expected.searched_on);
        let args = json!({"dataset_id": id, "area": "map_extent",
            "datetime": "2026-07-01T00:00:00Z/..", "max_cloud": 50.0, "limit": 100});
        assert_inspect_matches(&mut s, QUERY, args, value);
        let extent =
            json!({"min_x": AREA[0], "min_y": AREA[1], "max_x": AREA[2], "max_y": AREA[3]});
        assert_reads_every_argument(
            &mut s,
            QUERY,
            json!({"dataset_id": id, "area": "current_view", "view_extent": extent,
                "datetime": "2026-07-01T00:00:00Z/..", "max_cloud": 50.0, "limit": 100}),
        );
    }

    /// Unapproved, it is staged for download approval and sends nothing.
    #[test]
    fn catalog_stac_query_unapproved_makes_no_request() {
        let server = FaultServer::start();
        let base = serve_api(&server);
        let row = find(QUERY).unwrap();
        assert!(row.prerequisites.contains(&Prerequisite::Network));
        assert_eq!(
            rule_for(row),
            Rule::Approve {
                reason_code: "policy.download"
            }
        );
        let (mut s, id) = session(&base);
        let before = server.requests().len();
        let request = InvokeRequest::new(QUERY, json!({"dataset_id": id, "area": "map_extent"}));
        match s.invoke(request) {
            Outcome::NeedsApproval { scope, .. } => assert_eq!(scope, QUERY),
            other => panic!("not staged: {}", other.to_json()),
        }
        assert_eq!(server.requests().len(), before);
    }
}
