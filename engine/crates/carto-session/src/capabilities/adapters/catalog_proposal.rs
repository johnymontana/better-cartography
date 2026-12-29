//! `catalog.proposal.get` (#362): the arguments as a [`ProposalRequest`]
//! for `Session::catalog_propose`. An inspection: nothing is sent, no job
//! starts and nothing commits.

use carto_catalog::ProposalRequest;

use super::super::registry::{Arguments, Handler, Reply, result_json};
use super::catalog::{area_argument_paths, plan_area_kind};
use crate::{Session, SessionError};

fn get(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let text = a.str("text")?;
    let dataset_ids: Vec<String> = a.opt("dataset_ids")?.unwrap_or_default();
    let filters = a.opt("filters")?.unwrap_or_default();
    let area = a.str("area")?;
    // The area arguments of catalog.acquisition.preview (#778), refused at
    // the same argument paths; last, so every argument is read first.
    let area = plan_area_kind(a, area)?;
    let proposal = s
        .catalog_propose(ProposalRequest {
            filters,
            text,
            area,
            dataset_ids,
        })
        .map_err(area_argument_paths)?;
    // Keep service titles inside the fenced result. A summary is a model instruction context.
    let ids: Vec<&str> = proposal
        .candidates
        .iter()
        .map(|c| c.dataset_id.as_str())
        .collect();
    let blocked = proposal.candidates.iter().filter(|c| !c.acquirable).count();
    let mut summary = if ids.is_empty() {
        "No cached dataset matches the request; nothing was sent".to_string()
    } else {
        format!(
            "Proposed {} for one area frozen at revision {}: {} blocked; nothing was sent and \
             nothing was added (the user adds from the catalog)",
            ids.join(", "),
            proposal.area.frozen_at_revision,
            blocked
        )
    };
    if let Some(comparison) = &proposal.natural_earth {
        summary.push_str(&format!(". {}", comparison.explanation()));
    }
    for candidate in &proposal.candidates {
        if let Some(review) = &candidate.release_review {
            summary.push_str(". ");
            summary.push_str(&review.message);
        }
    }
    if !proposal.unmatched.is_empty() {
        summary.push_str(&format!(
            "; no dataset matched: {}",
            proposal.unmatched.join(", ")
        ));
    }
    if !proposal.uncovered.is_empty() {
        summary.push_str(&format!(
            "; not in the proposal (at most three datasets; the catalog search lists them): {}",
            proposal.uncovered.join(", ")
        ));
    }
    if !proposal.not_searched.is_empty() {
        summary.push_str(&format!(
            "; not searched (at most eight words): {}",
            proposal.not_searched.join(", ")
        ));
    }
    Ok(Reply::value(result_json(&proposal)?, summary))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[("catalog.proposal.get", get)];

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::capabilities::conformance::{assert_inspect_matches, assert_reads_every_argument};
    use crate::capabilities::registry::result_json;
    use crate::capabilities::{Prerequisite, find};
    use crate::invoke::{InvokeRequest, Outcome};
    use crate::policy::{Rule, rule_for};
    use crate::{AreaKind, Bbox, ProposalRequest, Session};

    const GET: &str = "catalog.proposal.get";
    const TEXT: &str = "Get trails and huts for this valley";

    #[test]
    fn gbopen_commercial_and_restricted_goals_are_offline_and_redacted() {
        let mut s = Session::new("Boundary comparison");
        let before = s.revision();
        for text in [
            "US state boundaries for a commercial map",
            "Download and package GADM",
        ] {
            let outcome = s.invoke(InvokeRequest::new(
                GET,
                json!({"text":text, "area":"map_extent"}),
            ));
            let Outcome::Success { result, .. } = &outcome else {
                panic!("{}", outcome.to_json())
            };
            let choices = result["candidates"].as_array().unwrap();
            assert_eq!(choices.len(), 2);
            for entry in choices {
                if entry["dataset_id"] == carto_catalog::boundary::GADM {
                    assert_eq!(entry["acquirable"], false);
                    assert!(entry["blockers"].to_string().contains("permission"));
                } else {
                    assert_eq!(entry["acquirable"], true);
                    assert_eq!(entry["boundary"]["year"], 2018);
                    assert_eq!(entry["boundary"]["level"], "ADM1");
                    assert_eq!(entry["boundary"]["viewpoint"], "census");
                    assert!(
                        entry["attribution"]
                            .as_str()
                            .unwrap()
                            .contains("geoBoundaries")
                    );
                }
            }
            assert_eq!(
                choices[0]["dataset_id"],
                if text.contains("GADM") {
                    carto_catalog::boundary::GADM
                } else {
                    carto_catalog::boundary::FULL
                }
            );
            assert!(serde_json::to_vec(result).unwrap().len() < 8192);
        }
        for text in [
            "GADM https://example.test/?token=UNSAFE",
            "Get gbOpen USA ADM2",
            "Get gbOpen Canada ADM1",
        ] {
            let outcome = s.invoke(InvokeRequest::new(
                GET,
                json!({"text":text, "area":"map_extent"}),
            ));
            assert!(matches!(outcome, Outcome::ValidationError { .. }));
            assert!(!outcome.to_json().contains("UNSAFE"));
        }
        assert_eq!(rule_for(find(GET).unwrap()), Rule::Allow);
        assert!(matches!(
            rule_for(find("catalog.acquisition.run").unwrap()),
            Rule::Approve {
                reason_code: "policy.download"
            }
        ));
        assert_eq!(s.revision(), before);
    }

    #[test]
    fn catalog_proposal_get_matches_session() {
        let mut s = Session::new("Propose");
        let direct = s
            .catalog_propose(ProposalRequest {
                filters: Default::default(),
                text: TEXT.into(),
                area: AreaKind::MapExtent,
                dataset_ids: vec![],
            })
            .unwrap();
        assert_inspect_matches(
            &mut s,
            GET,
            json!({"text": TEXT, "area": "map_extent"}),
            result_json(&direct).unwrap(),
        );
        let view = Bbox::new(-12_340_000.0, 5_410_000.0, -12_320_000.0, 5_430_000.0);
        let direct = s
            .catalog_propose(ProposalRequest {
                filters: Default::default(),
                text: TEXT.into(),
                area: AreaKind::CurrentView { extent: view },
                dataset_ids: vec!["overture.places".into()],
            })
            .unwrap();
        assert_inspect_matches(
            &mut s,
            GET,
            json!({"text": TEXT, "area": "current_view", "view_extent": view,
                   "dataset_ids": ["overture.places"]}),
            result_json(&direct).unwrap(),
        );
        let filtered = json!({"text":"Get 1m DEM","area":{"kind":"map_extent"},"filters":{"role":"elevation","availability":"blocked"}});
        let direct = s
            .catalog_propose(serde_json::from_value(filtered.clone()).unwrap())
            .unwrap();
        assert_eq!(direct.candidates[0].dataset_id, "usgs.3dep-1m");
        assert!(!direct.candidates[0].acquirable);
        assert_inspect_matches(
            &mut s,
            GET,
            json!({"text":"Get 1m DEM","area":"map_extent","filters":filtered["filters"]}),
            result_json(&direct).unwrap(),
        );
        // Every argument at once: each is read before any is refused.
        assert_reads_every_argument(
            &mut s,
            GET,
            json!({"text": TEXT, "area": "current_view", "view_extent": view,
                "filters": {"provider":"overture"},
                "bounds": {"west": 0, "south": 0, "east": 1, "north": 1},
                "line": [[0, 0], [1, 1]], "distance_m": 500.0,
                "feature": {"layer_id": "x", "feature_id": 0},
                "dataset_ids": ["overture.places"]}),
        );
        // The session's refusals reach the caller at their arguments.
        for (arguments, path, code) in [
            (json!({"text": "", "area": "map_extent"}), "/text", "range"),
            (
                json!({"text": TEXT, "area": "map_extent", "dataset_ids": ["nope.none"]}),
                "/dataset_ids/0",
                "missing_target",
            ),
            (
                json!({"text": TEXT, "area": "current_view"}),
                "/view_extent",
                "required",
            ),
            (
                json!({"text": TEXT, "area": "selected_polygon",
                       "feature": {"layer_id": "no-such-layer", "feature_id": 1}}),
                "/feature",
                "missing_target",
            ),
        ] {
            let outcome = s.invoke(InvokeRequest::new(GET, arguments.clone()));
            let Outcome::ValidationError { errors } = outcome else {
                panic!("{arguments}: {}", outcome.to_json())
            };
            assert_eq!(
                (errors[0].path.as_str(), errors[0].code.as_str()),
                (path, code),
                "{arguments}"
            );
        }
    }

    #[test]
    fn catalog_proposal_get_reviews_retired_buildings_without_a_download() {
        let mut s = Session::new("Review");
        let before = s.project_json().unwrap();
        let args = json!({"text": "Get buildings from 2026-09-23.1 here", "area": "map_extent"});
        let Outcome::Success {
            summary, result, ..
        } = s.invoke(InvokeRequest::new(GET, args))
        else {
            panic!("offline proposal failed")
        };
        let c = &result["candidates"][0];
        assert_eq!(c["dataset_id"], "overture.buildings");
        assert_eq!(
            c["release_review"]["retired"],
            carto_catalog::RETIRED_OVERTURE_RELEASE
        );
        assert_eq!(c["release_review"]["replacement"], c["release_id"]);
        assert!(summary.contains("retired") && summary.contains("Preview Refresh"));
        assert!(!summary.contains("https://"));
        assert!(s.job_list().is_empty());
        assert_eq!(s.project_json().unwrap(), before);
    }

    #[test]
    fn catalog_proposal_get_is_an_allowed_offline_inspection() {
        let row = find(GET).unwrap();
        assert_eq!(rule_for(row), Rule::Allow);
        assert!(!row.prerequisites.contains(&Prerequisite::Network));
        assert!(!row.undoable && !row.cancellable);
        // The area values are the preview's (#778).
        let area = row.arguments.iter().find(|p| p.name == "area").unwrap();
        let preview = find("catalog.acquisition.preview").unwrap();
        let preview_area = preview.arguments.iter().find(|p| p.name == "area").unwrap();
        assert_eq!(area.value, preview_area.value);
        let mut s = Session::new("Propose");
        s.take_change_events();
        let before = s.revision();
        let outcome = s.invoke(InvokeRequest::new(
            GET,
            json!({"text": TEXT, "area": "map_extent"}),
        ));
        let Outcome::Success {
            revision,
            summary,
            result,
        } = outcome
        else {
            panic!("{}", outcome.to_json())
        };
        assert_eq!(revision, before);
        assert!(summary.contains("nothing was sent"), "{summary}");
        assert!(summary.contains("valley"), "{summary}");
        assert_eq!(result["candidates"][0]["dataset_id"], "overture.places");
        assert_eq!(s.revision(), before);
        assert!(s.take_change_events().is_empty());
        assert!(s.job_list().is_empty());
    }
}
