//! The catalog rows (#51, ADR 0014): each handler adapts its arguments to
//! one `Session` catalog call. All three are inspections over the bundled
//! descriptors; none reaches the network or commits.

use carto_catalog::{AreaKind, PlanRequest};

use super::super::registry::{Arguments, Handler, Reply, result_json};
use crate::invoke::Outcome;
use crate::{Bbox, CatalogSearchRequest, Session, SessionError};

/// The `area` and `view_extent` arguments as an [`AreaKind`]: `view_extent`
/// is required with `current_view` and refused without it.
fn area_kind(a: &mut Arguments, area: Option<String>) -> Result<Option<AreaKind>, SessionError> {
    let extent: Option<Bbox> = a.opt("view_extent")?;
    match (area.as_deref(), extent) {
        (Some("current_view"), Some(extent)) => {
            let finite = [extent.min_x, extent.min_y, extent.max_x, extent.max_y]
                .iter()
                .all(|v| v.is_finite());
            if !finite || extent.min_x >= extent.max_x || extent.min_y >= extent.max_y {
                return Err(a.refuse(
                    "view_extent",
                    "range",
                    "view_extent must have finite increasing bounds".into(),
                ));
            }
            Ok(Some(AreaKind::CurrentView { extent }))
        }
        (Some("current_view"), None) => Err(a.refuse(
            "view_extent",
            "required",
            "area current_view needs view_extent, the view's extent in map CRS units".into(),
        )),
        (_, Some(_)) => Err(a.refuse(
            "view_extent",
            "conflict",
            "view_extent is only read with area current_view".into(),
        )),
        (Some(_), None) => Ok(Some(AreaKind::MapExtent)),
        (None, None) => Ok(None),
    }
}

fn unknown_dataset(id: &str) -> Reply {
    Reply::Outcome(Outcome::problem(
        "/dataset_id",
        "missing_target",
        format!("no catalog dataset {id}; catalog.dataset.query lists them"),
    ))
}

fn query(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let text = a.str("text")?;
    let area = a.opt_str("area")?;
    let area = area_kind(a, area)?;
    let limit = a
        .opt::<u32>("limit")?
        .unwrap_or(carto_catalog::DEFAULT_SEARCH_LIMIT);
    let offset = a.opt::<u32>("offset")?.unwrap_or(0);
    let page = s.catalog_search(CatalogSearchRequest {
        text,
        area,
        limit,
        offset,
    })?;
    let summary = format!(
        "{} of {} bundled dataset(s), descriptors cached {}",
        page.hits.len(),
        page.total,
        page.cached_on
    );
    Ok(Reply::value(result_json(&page)?, summary))
}

fn describe(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("dataset_id")?;
    if carto_catalog::Catalog::bundled().describe(&id).is_none() {
        return Ok(unknown_dataset(&id));
    }
    let descriptor = s.catalog_describe(&id)?;
    let summary = format!("{} ({})", descriptor.title, descriptor.provider_name);
    Ok(Reply::value(result_json(&descriptor)?, summary))
}

fn preview(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let dataset_id = a.str("dataset_id")?;
    let area = a.str("area")?;
    let area = area_kind(a, Some(area))?.unwrap_or(AreaKind::MapExtent);
    let clip = a.opt_bool("clip")?.unwrap_or(true);
    let layer_name = a.opt_str("layer_name")?;
    if carto_catalog::Catalog::bundled()
        .describe(&dataset_id)
        .is_none()
    {
        return Ok(unknown_dataset(&dataset_id));
    }
    let plan = s.catalog_plan(PlanRequest {
        dataset_id,
        area,
        clip,
        layer_name,
        credential: carto_catalog::CredentialRef::None,
    })?;
    // No blockers is not "can be acquired": running a plan is
    // catalog.acquisition.run, which #336 adds; this build has no such row.
    let summary = if plan.acquirable {
        format!(
            "Plan for {}: no blockers; nothing was sent. Running it needs the acquisition job \
             (#336), which this build does not have",
            plan.title
        )
    } else {
        let reasons: Vec<String> = plan.blockers.iter().map(|b| b.reason()).collect();
        format!(
            "Plan for {}: cannot be acquired ({}); nothing was sent",
            plan.title,
            reasons.join("; ")
        )
    };
    Ok(Reply::value(result_json(&plan)?, summary))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("catalog.dataset.query", query),
    ("catalog.dataset.describe", describe),
    ("catalog.acquisition.preview", preview),
];

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use crate::capabilities::conformance::{assert_inspect_matches, assert_reads_every_argument};
    use crate::capabilities::registry::result_json;
    use crate::capabilities::{Prerequisite, find};
    use crate::invoke::{InvokeRequest, Outcome};
    use crate::policy::{Rule, rule_for};
    use crate::{AreaKind, Bbox, CatalogSearchRequest, PlanRequest, Session};

    const IDS: [&str; 3] = [
        "catalog.dataset.query",
        "catalog.dataset.describe",
        "catalog.acquisition.preview",
    ];

    fn problem(outcome: Outcome) -> (String, String) {
        match outcome {
            Outcome::ValidationError { errors: problems } => {
                (problems[0].path.clone(), problems[0].code.clone())
            }
            other => panic!("{}", other.to_json()),
        }
    }

    #[test]
    fn catalog_dataset_query_matches_session() {
        let mut s = Session::new("Catalog");
        let direct = s
            .catalog_search(CatalogSearchRequest {
                text: "buildings".into(),
                area: None,
                limit: 20,
                offset: 0,
            })
            .unwrap();
        assert_eq!(direct.hits[0].dataset_id, "overture.buildings");
        assert_inspect_matches(
            &mut s,
            "catalog.dataset.query",
            json!({"text":"buildings"}),
            result_json(&direct).unwrap(),
        );
        let view = Bbox::new(-1_000_000.0, -1_000_000.0, 1_000_000.0, 1_000_000.0);
        let direct = s
            .catalog_search(CatalogSearchRequest {
                text: "elevation".into(),
                area: Some(AreaKind::CurrentView { extent: view }),
                limit: 5,
                offset: 1,
            })
            .unwrap();
        let full = json!({"text":"elevation","area":"current_view","view_extent":view,"limit":5,"offset":1});
        assert_inspect_matches(
            &mut s,
            "catalog.dataset.query",
            full.clone(),
            result_json(&direct).unwrap(),
        );
        assert_reads_every_argument(&mut s, "catalog.dataset.query", full);
        // current_view needs view_extent; view_extent needs current_view.
        let (path, code) = problem(s.invoke(InvokeRequest::new(
            "catalog.dataset.query",
            json!({"text":"x","area":"current_view"}),
        )));
        assert_eq!((path.as_str(), code.as_str()), ("/view_extent", "required"));
        let (path, _) = problem(s.invoke(InvokeRequest::new(
            "catalog.dataset.query",
            json!({"text":"x","view_extent":view}),
        )));
        assert_eq!(path, "/view_extent");
        let (path, _) = problem(s.invoke(InvokeRequest::new(
            "catalog.dataset.query",
            json!({"text":"x","limit":51}),
        )));
        assert_eq!(path, "/limit");
    }

    #[test]
    fn catalog_dataset_describe_matches_session_and_refuses_unknown_ids() {
        let mut s = Session::new("Catalog");
        let id = "copernicus.glo-30";
        let direct = result_json(&s.catalog_describe(id).unwrap()).unwrap();
        assert_inspect_matches(
            &mut s,
            "catalog.dataset.describe",
            json!({"dataset_id":id}),
            direct,
        );
        assert_reads_every_argument(&mut s, "catalog.dataset.describe", json!({"dataset_id":id}));
        let error = s.catalog_describe("nope.none").unwrap_err();
        assert_eq!(error.to_string(), "no catalog dataset nope.none");
        let (path, code) = problem(s.invoke(InvokeRequest::new(
            "catalog.dataset.describe",
            json!({"dataset_id":"nope.none"}),
        )));
        assert_eq!(
            (path.as_str(), code.as_str()),
            ("/dataset_id", "missing_target")
        );
    }

    #[test]
    fn catalog_acquisition_preview_matches_session_and_freezes_the_view() {
        let mut s = Session::new("Catalog");
        let view = Bbox::new(800_000.0, 5_700_000.0, 900_000.0, 5_800_000.0);
        let request = PlanRequest {
            dataset_id: "overture.buildings".into(),
            area: AreaKind::CurrentView { extent: view },
            clip: false,
            layer_name: Some("Footprints".into()),
            credential: Default::default(),
        };
        let direct = s.catalog_plan(request.clone()).unwrap();
        assert!(direct.acquirable);
        assert_eq!(direct.area.crs, "EPSG:4326");
        assert_eq!(direct.area.axis_order, "lon_lat");
        assert_eq!(direct.area.source_crs, s.crs());
        assert_eq!(direct.area.source_extent, view);
        assert_eq!(direct.area.frozen_at_revision, s.revision());
        // EPSG:3857 x 800 km to 900 km is 7.1865° to 8.0848° east, exactly:
        // the view itself, not a query envelope padded by 1/32 per side.
        let lon = |x: f64| (x / 6_378_137.0).to_degrees();
        assert!((direct.area.bounds.west - lon(800_000.0)).abs() < 1e-6);
        assert!((direct.area.bounds.east - lon(900_000.0)).abs() < 1e-6);
        assert!(direct.area.bounds.south > 45.0 && direct.area.bounds.north < 47.0);
        let full = json!({"dataset_id":"overture.buildings","area":"current_view","view_extent":view,"clip":false,"layer_name":"Footprints"});
        assert_inspect_matches(
            &mut s,
            "catalog.acquisition.preview",
            full.clone(),
            result_json(&direct).unwrap(),
        );
        assert_reads_every_argument(&mut s, "catalog.acquisition.preview", full);
        // A frozen view does not follow the map: after the view changes the
        // snapshot's bounds are the same, but the revision it was read at,
        // and so the plan id #336 binds to, are not (CAT-02A).
        s.set_view_extent(Bbox::new(0.0, 0.0, 1.0, 1.0)).unwrap();
        let later = s.catalog_plan(request).unwrap();
        assert_eq!(later.area.bounds, direct.area.bounds);
        assert!(later.area.frozen_at_revision > direct.area.frozen_at_revision);
        assert_ne!(later.plan_id, direct.plan_id);
        // The licence-to-check negative case through invoke.
        let Outcome::Success { result, .. } = s.invoke(InvokeRequest::new(
            "catalog.acquisition.preview",
            json!({"dataset_id":"overture.land_cover","area":"map_extent"}),
        )) else {
            panic!("land cover plan")
        };
        assert_eq!(result["acquirable"], false);
        assert_eq!(result["blockers"][0]["kind"], "licence_to_check");
        let (path, code) = problem(s.invoke(InvokeRequest::new(
            "catalog.acquisition.preview",
            json!({"dataset_id":"nope.none","area":"map_extent"}),
        )));
        assert_eq!(
            (path.as_str(), code.as_str()),
            ("/dataset_id", "missing_target")
        );
        let (path, code) = problem(s.invoke(InvokeRequest::new(
            "catalog.acquisition.preview",
            json!({"dataset_id":"overture.places","area":"current_view"}),
        )));
        assert_eq!((path.as_str(), code.as_str()), ("/view_extent", "required"));
        // A view past the projection's edge (east of 180° in Web Mercator)
        // is refused there; one holding the whole world is the world.
        let (path, code) = problem(s.invoke(InvokeRequest::new(
            "catalog.acquisition.preview",
            json!({"dataset_id":"overture.places","area":"current_view",
                   "view_extent":{"min_x":1.9e7,"min_y":0.0,"max_x":2.2e7,"max_y":1e6}}),
        )));
        assert_eq!((path.as_str(), code.as_str()), ("/view_extent", "range"));
        let Outcome::Success { result, .. } = s.invoke(InvokeRequest::new(
            "catalog.acquisition.preview",
            json!({"dataset_id":"overture.places","area":"current_view",
                   "view_extent":{"min_x":-1e9,"min_y":-1e9,"max_x":1e9,"max_y":1e9}}),
        )) else {
            panic!("a view holding the world")
        };
        assert_eq!(
            result["area"]["bounds"],
            json!({"west":-180.0,"south":-90.0,"east":180.0,"north":90.0})
        );
    }

    #[test]
    fn catalog_rows_are_inspections_the_policy_allows_without_network() {
        let mut s = Session::new("Catalog");
        s.take_change_events();
        let before = s.revision();
        for id in IDS {
            let row = find(id).unwrap();
            assert_eq!(rule_for(row), Rule::Allow, "{id}");
            assert!(!row.prerequisites.contains(&Prerequisite::Network), "{id}");
            assert!(!row.undoable && !row.cancellable, "{id}");
        }
        let calls: [(&str, Value); 3] = [
            ("catalog.dataset.query", json!({"text":""})),
            (
                "catalog.dataset.describe",
                json!({"dataset_id":"overture.places"}),
            ),
            (
                "catalog.acquisition.preview",
                json!({"dataset_id":"natural-earth.ne_110m_admin_0_countries","area":"map_extent"}),
            ),
        ];
        for (id, args) in calls {
            let outcome = s.invoke(InvokeRequest::new(id, args));
            let Outcome::Success { revision, .. } = outcome else {
                panic!("{id}: {}", outcome.to_json());
            };
            assert_eq!(revision, before, "{id}");
        }
        assert_eq!(s.revision(), before);
        assert!(s.take_change_events().is_empty());
    }
}
