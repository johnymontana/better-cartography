//! `catalog.comparison.get` (#779): the arguments as a [`CompareRequest`]
//! for `Session::catalog_compare`. An inspection: nothing is sent, no job
//! starts and nothing commits.

use carto_catalog::CompareRequest;

use super::super::registry::{Arguments, Handler, Reply, result_json};
use super::catalog::{area_argument_paths, plan_area_kind};
use crate::{Session, SessionError};

fn get(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let dataset_ids: Vec<String> = a.get("dataset_ids")?;
    let area = a.str("area")?;
    // The area arguments of catalog.acquisition.preview (#778), refused at
    // the same argument paths.
    let area = plan_area_kind(a, area)?;
    let comparison = s
        .catalog_compare(CompareRequest { dataset_ids, area })
        .map_err(area_argument_paths)?;
    // Keep service titles inside the fenced result. A summary is a model instruction context.
    let ids: Vec<&str> = comparison
        .entries
        .iter()
        .map(|e| e.dataset_id.as_str())
        .collect();
    let blocked = comparison.entries.iter().filter(|e| !e.acquirable).count();
    let summary = format!(
        "Compared {} for one area frozen at revision {}: {} blocked; nothing was sent",
        ids.join(", "),
        comparison.area.frozen_at_revision,
        blocked
    );
    Ok(Reply::value(result_json(&comparison)?, summary))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[("catalog.comparison.get", get)];

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::capabilities::conformance::{assert_inspect_matches, assert_reads_every_argument};
    use crate::capabilities::registry::result_json;
    use crate::capabilities::{Prerequisite, ValueType, find};
    use crate::invoke::{InvokeRequest, Outcome};
    use crate::policy::{Rule, rule_for};
    use crate::{AreaKind, Bbox, CompareRequest, Session};

    const GET: &str = "catalog.comparison.get";

    fn ids() -> Vec<String> {
        vec!["copernicus.glo-30".into(), "aws.terrain-tiles".into()]
    }

    #[test]
    fn gbopen_comparison_matches_the_shared_fixture() {
        let mut s = Session::new("Compare");
        let request: CompareRequest = serde_json::from_str(include_str!(
            "../../../../../../testdata/boundary-examples/usa-adm1.json"
        ))
        .unwrap();
        let ids = request.dataset_ids.clone();
        let direct = s.catalog_compare(request).unwrap();
        assert_eq!(
            direct.entries[0].boundary.as_ref().unwrap().year,
            Some(2018)
        );
        assert!(!direct.entries[2].acquirable);
        let result = result_json(&direct).unwrap();
        assert!(serde_json::to_vec(&result).unwrap().len() < 8192);
        assert_inspect_matches(
            &mut s,
            GET,
            json!({"dataset_ids": ids, "area":"map_extent"}),
            result,
        );
    }

    #[test]
    fn catalog_comparison_get_matches_session() {
        let mut s = Session::new("Compare");
        let direct = s
            .catalog_compare(CompareRequest {
                dataset_ids: ids(),
                area: AreaKind::MapExtent,
            })
            .unwrap();
        assert_inspect_matches(
            &mut s,
            GET,
            json!({"dataset_ids": ids(), "area": "map_extent"}),
            result_json(&direct).unwrap(),
        );
        let view = Bbox::new(800_000.0, 5_700_000.0, 900_000.0, 5_800_000.0);
        let direct = s
            .catalog_compare(CompareRequest {
                dataset_ids: ids(),
                area: AreaKind::CurrentView { extent: view },
            })
            .unwrap();
        let full = json!({"dataset_ids": ids(), "area": "current_view", "view_extent": view});
        assert_inspect_matches(&mut s, GET, full, result_json(&direct).unwrap());
        // Every argument at once, #778's area arguments included: each is
        // read before any is refused.
        assert_reads_every_argument(
            &mut s,
            GET,
            json!({"dataset_ids": ids(), "area": "current_view", "view_extent": view,
                "bounds": {"west": 0, "south": 0, "east": 1, "north": 1},
                "line": [[0, 0], [1, 1]], "distance_m": 500.0,
                "feature": {"layer_id": "x", "feature_id": 0}}),
        );
        // The session's refusals reach the caller with their pointers.
        let refused = s.invoke(InvokeRequest::new(
            GET,
            json!({"dataset_ids": ["copernicus.glo-30", "copernicus.glo-30"], "area": "map_extent"}),
        ));
        let Outcome::ValidationError { errors } = refused else {
            panic!("{}", refused.to_json())
        };
        assert_eq!(
            (errors[0].path.as_str(), errors[0].code.as_str()),
            ("/dataset_ids/1", "conflict")
        );
        // #778's areas: typed bounds is planned for every entry; a shaped
        // area's problem is refused at its own argument, as in preview.
        let bounds = carto_catalog::GeographicBounds {
            west: 7.52,
            south: 46.10,
            east: 7.62,
            north: 46.22,
        };
        let direct = s
            .catalog_compare(CompareRequest {
                dataset_ids: ids(),
                area: AreaKind::TypedBounds { bounds },
            })
            .unwrap();
        assert_eq!(direct.area.bounds, bounds);
        let typed = json!({"dataset_ids": ids(), "area": "typed_bounds", "bounds": bounds});
        assert_inspect_matches(&mut s, GET, typed, result_json(&direct).unwrap());
        for (arguments, path, code) in [
            (
                json!({"dataset_ids": ids(), "area": "selected_polygon",
                       "feature": {"layer_id": "no-such-layer", "feature_id": 1}}),
                "/feature",
                "missing_target",
            ),
            (
                json!({"dataset_ids": ids(), "area": "map_extent", "bounds": bounds}),
                "/bounds",
                "conflict",
            ),
        ] {
            let refused = s.invoke(InvokeRequest::new(GET, arguments));
            let Outcome::ValidationError { errors } = refused else {
                panic!("{}", refused.to_json())
            };
            assert_eq!(
                (errors[0].path.as_str(), errors[0].code.as_str()),
                (path, code)
            );
        }
    }

    #[test]
    fn catalog_comparison_get_is_an_allowed_offline_inspection() {
        let row = find(GET).unwrap();
        assert_eq!(rule_for(row), Rule::Allow);
        assert!(!row.prerequisites.contains(&Prerequisite::Network));
        assert!(!row.undoable && !row.cancellable);
        let mut s = Session::new("Compare");
        s.take_change_events();
        let before = s.revision();
        let outcome = s.invoke(InvokeRequest::new(
            GET,
            json!({"dataset_ids": ["copernicus.glo-30", "aws.terrain-tiles", "overture.land_cover"],
                   "area": "map_extent"}),
        ));
        let Outcome::Success {
            revision, result, ..
        } = outcome
        else {
            panic!("{}", outcome.to_json())
        };
        assert_eq!(revision, before);
        // A licence to check stays a blocker: comparing clears nothing.
        assert_eq!(result["entries"][2]["acquirable"], false);
        assert_eq!(
            result["entries"][2]["blockers"][0]["kind"],
            "licence_to_check"
        );
        assert_eq!(s.revision(), before);
        assert!(s.take_change_events().is_empty());
        assert!(s.job_list().is_empty());
    }

    /// The row's `area` values are catalog.acquisition.preview's: whichever
    /// change adds an area kind to one updates the other (#778).
    #[test]
    fn catalog_comparison_area_values_match_preview() {
        let values = |id: &str| -> Vec<&'static str> {
            let row = find(id).unwrap();
            let area = row.arguments.iter().find(|p| p.name == "area").unwrap();
            match area.value {
                ValueType::Enum { values } => values.to_vec(),
                ref other => panic!("{id}: area is {other:?}"),
            }
        };
        assert_eq!(values(GET), values("catalog.acquisition.preview"));
    }
}
