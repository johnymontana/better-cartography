//! `catalog.comparison.get` (#779): the arguments as a [`CompareRequest`]
//! for `Session::catalog_compare`. An inspection: nothing is sent, no job
//! starts and nothing commits.

use carto_catalog::{AreaKind, CompareRequest};

use super::super::registry::{Arguments, Handler, Reply, result_json};
use super::catalog::area_kind;
use crate::{Session, SessionError};

fn get(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let dataset_ids: Vec<String> = a.get("dataset_ids")?;
    let area = a.str("area")?;
    let area = area_kind(a, Some(area))?.unwrap_or(AreaKind::MapExtent);
    let comparison = s.catalog_compare(CompareRequest { dataset_ids, area })?;
    let titles: Vec<&str> = comparison
        .entries
        .iter()
        .map(|e| e.title.as_str())
        .collect();
    let blocked = comparison.entries.iter().filter(|e| !e.acquirable).count();
    let summary = format!(
        "Compared {} for one area frozen at revision {}: {} blocked; nothing was sent",
        titles.join(", "),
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
        assert_inspect_matches(&mut s, GET, full.clone(), result_json(&direct).unwrap());
        assert_reads_every_argument(&mut s, GET, full);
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
