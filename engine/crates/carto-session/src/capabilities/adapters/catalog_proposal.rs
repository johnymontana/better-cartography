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
    if let crate::AreaKind::SelectedPolygon { feature } = &area
        && crate::catalog_proposal::district_outlines(&text)
        && (!s.stale_selection().is_empty()
            || !s.host_context().is_some_and(|context| {
                context.revision == s.revision()
                    && matches!(context.selected_feature_ids.as_slice(), [(layer, id)]
                    if *id == feature.feature_id && layer == &feature.layer_id)
            }))
    {
        return Err(SessionError::Validation(vec![crate::ValidationProblem {
            path: "/feature".into(),
            code: "stale".into(),
            message: "Select one current district polygon and ask again.".into(),
        }]));
    }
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
        if let Some(usage) = &candidate.service_use {
            summary.push_str(&format!("; {}: {usage}", candidate.dataset_id));
        }
        if let Some(text) = candidate.review_text() {
            summary.push_str(". ");
            summary.push_str(text);
        }
        if candidate
            .plan_request
            .service_options
            .as_ref()
            .is_some_and(|o| o.overture.is_some())
        {
            summary.push_str(&format!(
                ". {}. {}",
                candidate.release_id, candidate.summary
            ));
        }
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
    fn hydrosheds_proposal_is_offline_bounded_and_reports_unknown_links() {
        let _offline = carto_data::http::NetworkDenied::enter();
        let mut s = Session::new("Water");
        s.set_crs("EPSG:4326").unwrap();
        s.set_view_extent(Bbox::new(-110.85, 43.65, -110.70, 43.8))
            .unwrap();
        s.take_change_events();
        let text = "rivers and lakes in this watershed";
        let proposal = |s: &Session, text: &str| {
            s.catalog_propose(ProposalRequest {
                filters: Default::default(),
                text: text.into(),
                area: AreaKind::MapExtent,
                dataset_ids: vec![],
            })
        };
        let p = proposal(&s, text).unwrap();
        let ids: Vec<_> = p.candidates.iter().map(|c| c.dataset_id.as_str()).collect();
        assert_eq!(ids, ["hydrosheds.rivers-na", "hydrosheds.lakes"]);
        assert!(p.candidates.iter().all(|c| c.acquirable
            && c.summary.contains("unknown")
            && c.attribution.as_ref().unwrap().contains("doi:")));
        assert!(p.candidates[0].summary.contains("external"));
        let encoded = serde_json::to_string(&p).unwrap();
        assert!(
            encoded.len() < 8192 && !encoded.contains("/Users/") && !encoded.contains("Bearer")
        );
        assert_eq!(rule_for(find(GET).unwrap()), Rule::Allow);
        assert_inspect_matches(
            &mut s,
            GET,
            json!({"text":text,"area":"map_extent"}),
            result_json(&p).unwrap(),
        );
        let global = proposal(&s, "Get global HydroSHEDS lakes").unwrap();
        assert!(global.natural_earth.is_none());
        assert_eq!(global.candidates[0].dataset_id, "hydrosheds.lakes");
        let trails =
            proposal(&s, r#"Get trails for the valley named "watershed streams""#).unwrap();
        assert!(
            trails
                .candidates
                .iter()
                .any(|c| c.matched.iter().any(|m| m.term == "trails"))
        );
        let small = proposal(&s, "Get small streams and ponds").unwrap();
        assert!(small.candidates[0].summary.contains("0.1 m³/s"));
        assert!(small.candidates[1].summary.contains("10 ha"));
        let filtered = |filters| {
            s.catalog_propose(
                serde_json::from_value(json!({
                    "text": text, "area":{"kind":"map_extent"}, "filters":filters
                }))
                .unwrap(),
            )
            .unwrap()
        };
        let lakes = filtered(json!({"dataset_ids": ["hydrosheds.lakes"]}));
        assert_eq!(lakes.candidates.len(), 1);
        assert_eq!(lakes.candidates[0].dataset_id, "hydrosheds.lakes");
        // The two regional matches are supported. A blocked-only filter
        // must not substitute a blocked archive from another continent.
        let blocked = filtered(json!({"availability":"blocked"}));
        assert!(blocked.candidates.is_empty());
        assert!(s.job_list().is_empty());
    }

    #[test]
    fn overture_district_proposal_requires_one_current_feature() {
        use super::super::host::tests::context;
        let mut s = Session::new("Selected polygon");
        let data: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../../../testdata/overture-district.json"
        ))
        .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("district.geojson");
        std::fs::write(&path, data["district"].to_string()).unwrap();
        s.import_vector(&path, None).unwrap();
        let layer = s.list_layers()[0].id.clone();
        let before = s.job_list().len();
        let args = json!({"text":"Get building outlines for this district","area":"selected_polygon",
            "feature":{"layer_id":layer,"feature_id":0}});
        let _offline = carto_data::http::NetworkDenied::enter();
        assert!(matches!(
            s.invoke(InvokeRequest::new(GET, args.clone())),
            Outcome::ValidationError { .. }
        ));
        s.set_host_context(context(&s, &[&layer], &[(&layer, 0)], &[]))
            .unwrap();
        let Outcome::Success {
            summary, result, ..
        } = s.invoke(InvokeRequest::new(GET, args))
        else {
            panic!("selected polygon request refused")
        };
        assert_eq!(
            result["candidates"][0]["plan_request"]["service_options"]["overture"],
            json!({"fields":["id", "geometry"], "split":true})
        );
        assert!(summary.contains("256 MiB") && !summary.contains("https://"));
        assert_eq!(s.job_list().len(), before);
    }

    #[test]
    fn opentopography_proposal_discloses_blockers_without_substitution() {
        let mut s = Session::new("Eligibility");
        let text = "get a 1 m DEM via OpenTopography";
        let request = ProposalRequest {
            filters: Default::default(),
            text: text.into(),
            area: AreaKind::MapExtent,
            dataset_ids: vec![],
        };
        let direct = s.catalog_propose(request.clone()).unwrap();
        assert_eq!(direct.candidates.len(), 1);
        let c = &direct.candidates[0];
        assert!(!c.acquirable);
        assert_eq!(c.dataset_id, "opentopography.usgs-1m");
        for hint in [
            "Enterprise",
            "250 km²",
            "quota",
            "Separate option",
            "USGS direct",
        ] {
            assert!(c.summary.contains(hint), "{hint}");
        }
        assert_inspect_matches(
            &mut s,
            GET,
            json!({"text":text,"area":"map_extent"}),
            result_json(&direct).unwrap(),
        );
        for text in [
            "Add data: 1m DEM via OpenTopography",
            "Find a 1 m DEM via Open Topography",
            "Review OpenTopography terrain limits",
            "Find OpenTopography quota",
        ] {
            let p = s
                .catalog_propose(ProposalRequest {
                    text: text.into(),
                    ..request.clone()
                })
                .unwrap();
            assert_eq!(p.text, text);
            assert_eq!(p.candidates.len(), 1);
            assert_eq!(p.candidates[0].dataset_id, c.dataset_id);
            assert!(!p.candidates[0].acquirable);
        }
        for bad in [
            ProposalRequest {
                text: "Add data: 1m DEM via OpenTopography https://hidden-secret".into(),
                ..request.clone()
            },
            ProposalRequest {
                text: "Add data: 1m DEM via OpenTopography: hidden-secret".into(),
                ..request.clone()
            },
            ProposalRequest {
                dataset_ids: vec!["usgs.3dep-1m".into()],
                ..request.clone()
            },
            ProposalRequest {
                text: "Get a 1 m DEM via “OpenTopography” API_Key=hidden-secret".into(),
                ..request.clone()
            },
            ProposalRequest {
                text: format!("{text} API_Key=hidden-secret"),
                ..request.clone()
            },
            ProposalRequest {
                text: "Get a 30 m DEM via OpenTopography".into(),
                ..request
            },
        ] {
            let error = s.catalog_propose(bad).unwrap_err().to_string();
            assert!(!error.contains("hidden-secret"));
        }
        assert!(s.job_list().is_empty() && s.list_layers().is_empty());
    }

    #[test]
    fn swiss_proposal_is_offline_and_does_not_echo_pasted_keys() {
        let mut s = Session::new("Swiss terrain");
        s.set_crs("EPSG:4326").unwrap();
        s.set_view_extent(carto_catalog::swiss::ALPS.to_bbox())
            .unwrap();
        // Drain setup events before checking that the inspection emits none.
        s.take_change_events();
        let denied = carto_data::http::NetworkDenied::enter();
        let text = "half-metre Alpine terrain";
        let proposal = s
            .catalog_propose(ProposalRequest {
                text: text.into(),
                area: AreaKind::MapExtent,
                filters: Default::default(),
                dataset_ids: vec![],
            })
            .unwrap();
        assert_eq!(proposal.candidates[0].dataset_id, carto_catalog::swiss::ID);
        assert_inspect_matches(
            &mut s,
            GET,
            json!({"text":text,"area":"map_extent"}),
            result_json(&proposal).unwrap(),
        );
        let bad = s.invoke(InvokeRequest::new(
            GET,
            json!({"text":"SwissALTI3D ?key=private-value","area":"map_extent"}),
        ));
        assert!(matches!(&bad, Outcome::ValidationError { .. }));
        assert!(!bad.to_json().contains("private-value"));
        for (id, args) in [
            ("catalog.swiss.preview", json!({})),
            (
                "catalog.swiss.query",
                json!({"request":proposal.candidates[0].plan_request}),
            ),
        ] {
            assert!(matches!(s.invoke(InvokeRequest::new(id, args)),
                Outcome::Unavailable{ref state,..} if state == "host-only"));
        }
        assert!(s.job_list().is_empty());
        drop(denied);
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
        let filtered = json!({"text":"Get 1m DEM","area":{"kind":"map_extent"},"filters":{"role":"elevation","availability":"supported"}});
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
